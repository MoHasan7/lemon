//! Local proxy bridge.
//!
//! The WebView2 engine can only be given a proxy once, when it starts. So the
//! engine always talks SOCKS5 to this small bridge on 127.0.0.1, and the
//! bridge decides per connection where to send it: straight out, to the
//! Windows system proxy, or to the user's SOCKS5 / HTTP proxy. Changing the
//! mode or the port takes effect at once: open connections are cut and the
//! engine reconnects through the new route.
//!
//! The bridge only listens on 127.0.0.1, so nothing outside this PC can use it.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ProxyConfig {
    /// direct | system | socks5 | http
    pub mode: String,
    pub host: String,
    pub port: u16,
    /// comma separated: hosts, *.domain, IPs, "192.168.8.0" (= whole /24)
    pub bypass: String,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            mode: "direct".into(),
            host: "127.0.0.1".into(),
            port: 2080,
            bypass: "localhost, 127.0.0.1, 192.168.8.0".into(),
        }
    }
}

#[derive(Default)]
pub struct Stats {
    pub up: AtomicU64,
    pub down: AtomicU64,
    pub conns: AtomicU64,
    pub failures: AtomicU64,
}

pub struct Bridge {
    pub port: u16,
    pub config: Arc<RwLock<ProxyConfig>>,
    pub stats: Arc<Stats>,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Bridge {
    pub fn start(config: ProxyConfig) -> io::Result<Bridge> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let config = Arc::new(RwLock::new(config));
        let stats = Arc::new(Stats::default());
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::new(Mutex::new(Vec::new()));
        let (c, s, o) = (config.clone(), stats.clone(), open.clone());
        std::thread::Builder::new()
            .name("proxy-bridge".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                for client in listener.incoming().flatten() {
                    let (c, s, o) = (c.clone(), s.clone(), o.clone());
                    let _ = std::thread::Builder::new()
                        .stack_size(128 * 1024)
                        .spawn(move || {
                            if handle(client, &c, &s, &o).is_err() {
                                s.failures.fetch_add(1, Ordering::Relaxed);
                            }
                        });
                }
            })?;
        Ok(Bridge { port, config, stats, open })
    }

    /// Apply a new route and cut every open connection so the engine
    /// reconnects through it.
    pub fn set(&self, cfg: ProxyConfig) {
        let changed = *self.config.read().unwrap() != cfg;
        *self.config.write().unwrap() = cfg;
        if changed {
            let mut open = self.open.lock().unwrap();
            for s in open.drain(..) {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
    }
}

// ------------------------------------------------------------------ SOCKS5

enum Target {
    Ip(SocketAddr),
    Name(String, u16),
}

impl Target {
    fn host(&self) -> String {
        match self {
            Target::Ip(a) => a.ip().to_string(),
            Target::Name(h, _) => h.clone(),
        }
    }
    fn port(&self) -> u16 {
        match self {
            Target::Ip(a) => a.port(),
            Target::Name(_, p) => *p,
        }
    }
    fn host_port(&self) -> String {
        match self {
            Target::Ip(SocketAddr::V6(a)) => format!("[{}]:{}", a.ip(), a.port()),
            Target::Ip(a) => a.to_string(),
            Target::Name(h, p) => format!("{h}:{p}"),
        }
    }
}

fn read_exact_n(s: &mut TcpStream, n: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Server side of SOCKS5 towards the engine (no auth, CONNECT only).
fn accept_socks5(c: &mut TcpStream) -> io::Result<Target> {
    let head = read_exact_n(c, 2)?;
    if head[0] != 5 {
        return Err(bad("not socks5"));
    }
    let _methods = read_exact_n(c, head[1] as usize)?;
    c.write_all(&[5, 0])?;
    let req = read_exact_n(c, 4)?;
    if req[1] != 1 {
        c.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0])?; // command not supported
        return Err(bad("only CONNECT"));
    }
    let target = match req[3] {
        1 => {
            let b = read_exact_n(c, 6)?;
            let ip = std::net::Ipv4Addr::new(b[0], b[1], b[2], b[3]);
            Target::Ip(SocketAddr::new(ip.into(), u16::from_be_bytes([b[4], b[5]])))
        }
        3 => {
            let len = read_exact_n(c, 1)?[0] as usize;
            let b = read_exact_n(c, len + 2)?;
            let host = String::from_utf8_lossy(&b[..len]).to_string();
            Target::Name(host, u16::from_be_bytes([b[len], b[len + 1]]))
        }
        4 => {
            let b = read_exact_n(c, 18)?;
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&b[..16]);
            Target::Ip(SocketAddr::new(
                std::net::Ipv6Addr::from(ip).into(),
                u16::from_be_bytes([b[16], b[17]]),
            ))
        }
        _ => return Err(bad("bad address type")),
    };
    Ok(target)
}

fn reply(c: &mut TcpStream, code: u8) -> io::Result<()> {
    c.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
}

// ------------------------------------------------------------- upstreams

fn connect_timeout(addr: &str) -> io::Result<TcpStream> {
    let mut last = bad("no address");
    for a in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(10)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Client side of SOCKS5 towards the user's proxy. The host name is sent
/// as is, so DNS is resolved by the proxy (no DNS leak).
fn via_socks5(proxy: &str, t: &Target) -> io::Result<TcpStream> {
    let mut s = connect_timeout(proxy)?;
    s.write_all(&[5, 1, 0])?;
    let r = read_exact_n(&mut s, 2)?;
    if r != [5, 0] {
        return Err(bad("upstream socks refused"));
    }
    let mut req = vec![5, 1, 0];
    match t {
        Target::Ip(SocketAddr::V4(a)) => {
            req.push(1);
            req.extend_from_slice(&a.ip().octets());
        }
        Target::Ip(SocketAddr::V6(a)) => {
            req.push(4);
            req.extend_from_slice(&a.ip().octets());
        }
        Target::Name(h, _) => {
            let hb = h.as_bytes();
            req.push(3);
            req.push(hb.len().min(255) as u8);
            req.extend_from_slice(&hb[..hb.len().min(255)]);
        }
    }
    req.extend_from_slice(&t.port().to_be_bytes());
    s.write_all(&req)?;
    let r = read_exact_n(&mut s, 4)?;
    if r[1] != 0 {
        return Err(bad("upstream socks connect failed"));
    }
    let skip = match r[3] {
        1 => 6,
        4 => 18,
        3 => read_exact_n(&mut s, 1)?[0] as usize + 2,
        _ => return Err(bad("bad upstream reply")),
    };
    read_exact_n(&mut s, skip)?;
    Ok(s)
}

fn via_http(proxy: &str, t: &Target) -> io::Result<TcpStream> {
    let mut s = connect_timeout(proxy)?;
    let hp = t.host_port();
    s.write_all(format!("CONNECT {hp} HTTP/1.1\r\nHost: {hp}\r\n\r\n").as_bytes())?;
    // read the response head byte by byte so no tunnel data is swallowed
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b)? == 0 || head.len() > 8192 {
            return Err(bad("http proxy closed"));
        }
        head.push(b[0]);
    }
    let line = String::from_utf8_lossy(&head);
    let ok = line
        .split_whitespace()
        .nth(1)
        .map(|c| c.starts_with('2'))
        .unwrap_or(false);
    if !ok {
        return Err(bad("http proxy refused CONNECT"));
    }
    Ok(s)
}

fn bypassed(host: &str, list: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if host == "localhost" || host.starts_with("127.") || host == "::1" {
        return true;
    }
    list.split([',', ';', ' '])
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .any(|e| {
            if let Some(rest) = e.strip_prefix("*.") {
                host == rest || host.ends_with(&format!(".{rest}"))
            } else if e.ends_with(".0") && e.split('.').count() == 4 {
                // "192.168.8.0" -> the whole 192.168.8.x network
                host.starts_with(&e[..e.len() - 1])
            } else {
                host == e || host.ends_with(&format!(".{e}"))
            }
        })
}

/// Windows "system proxy" (Settings > Network > Proxy), read on each
/// connection so a VPN app that changes it is followed at once.
fn system_upstream() -> Option<(String, String)> {
    #[cfg(windows)]
    {
        let (enabled, server) = win_reg::internet_settings()?;
        if !enabled || server.is_empty() {
            return None;
        }
        // "host:port" or "http=h:p;https=h:p;socks=h:p"
        if !server.contains('=') {
            return Some(("http".into(), server));
        }
        let mut http = None;
        for part in server.split(';') {
            if let Some((k, v)) = part.split_once('=') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "socks" => return Some(("socks5".into(), v.trim().to_string())),
                    "https" => http = Some(v.trim().to_string()),
                    "http" if http.is_none() => http = Some(v.trim().to_string()),
                    _ => {}
                }
            }
        }
        http.map(|h| ("http".into(), h))
    }
    #[cfg(not(windows))]
    None
}

fn handle(
    mut client: TcpStream,
    cfg: &RwLock<ProxyConfig>,
    stats: &Arc<Stats>,
    open: &Mutex<Vec<TcpStream>>,
) -> io::Result<()> {
    let _ = client.set_nodelay(true);
    client.set_read_timeout(Some(Duration::from_secs(15)))?;
    let target = accept_socks5(&mut client)?;
    let cfg = cfg.read().unwrap().clone();

    let route = if bypassed(&target.host(), &cfg.bypass) {
        ("direct".to_string(), String::new())
    } else {
        match cfg.mode.as_str() {
            "socks5" | "http" => (cfg.mode.clone(), format!("{}:{}", cfg.host.trim(), cfg.port)),
            "system" => system_upstream().unwrap_or(("direct".into(), String::new())),
            _ => ("direct".into(), String::new()),
        }
    };
    let upstream = match route.0.as_str() {
        "socks5" => via_socks5(&route.1, &target),
        "http" => via_http(&route.1, &target),
        _ => connect_timeout(&target.host_port()),
    };
    let upstream = match upstream {
        Ok(u) => u,
        Err(e) => {
            let _ = reply(&mut client, 5); // connection refused
            return Err(e);
        }
    };
    reply(&mut client, 0)?;
    client.set_read_timeout(None)?;
    stats.conns.fetch_add(1, Ordering::Relaxed);
    if let (Ok(a), Ok(b)) = (client.try_clone(), upstream.try_clone()) {
        let mut o = open.lock().unwrap();
        o.retain(|s| s.peer_addr().is_ok());
        o.push(a);
        o.push(b);
    }
    pipe(client, upstream, stats);
    Ok(())
}

fn pipe(a: TcpStream, b: TcpStream, stats: &Arc<Stats>) {
    let (Ok(mut a2), Ok(mut b2)) = (a.try_clone(), b.try_clone()) else { return };
    let st = stats.clone();
    let t = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        let mut a = a;
        let mut b = b;
        let n = io::copy(&mut a, &mut b).unwrap_or(0);
        st.up.fetch_add(n, Ordering::Relaxed);
        let _ = b.shutdown(Shutdown::Write);
    });
    let n = io::copy(&mut b2, &mut a2).unwrap_or(0);
    stats.down.fetch_add(n, Ordering::Relaxed);
    let _ = a2.shutdown(Shutdown::Write);
    if let Ok(t) = t {
        let _ = t.join();
    }
}

#[cfg(windows)]
mod win_reg {
    use windows::Win32::System::Registry::*;
    use windows::core::w;

    pub fn internet_settings() -> Option<(bool, String)> {
        unsafe {
            let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
            let mut enabled: u32 = 0;
            let mut size = 4u32;
            let r = RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                w!("ProxyEnable"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut enabled as *mut u32 as *mut _),
                Some(&mut size),
            );
            if r.is_err() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut size = (buf.len() * 2) as u32;
            let r = RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                w!("ProxyServer"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            );
            let server = if r.is_ok() {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
                String::from_utf16_lossy(&buf[..len])
            } else {
                String::new()
            };
            Some((enabled != 0, server))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bypassed;
    #[test]
    fn bypass_rules() {
        let l = "localhost, 127.0.0.1, 192.168.8.0, *.ir, example.com";
        assert!(bypassed("192.168.8.15", l));
        assert!(!bypassed("192.168.9.15", l));
        assert!(bypassed("digikala.ir", l));
        assert!(bypassed("www.example.com", l));
        assert!(!bypassed("google.com", l));
        assert!(bypassed("localhost", ""));
    }
}

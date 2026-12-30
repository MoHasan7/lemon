//! 0.4.12: "Sign in for SimpMusic" (protocol SMLH1, docs/simpmusic-handoff.md).
//!
//! SimpMusic Fix for Windows opens a one-time receiver on 127.0.0.1 and starts
//! `lemon.exe --simpmusic-signin <port> <code>` (or the user pastes
//! "SMLH1:<port>:<code>" here; `lemon://simpmusic-signin?port=..&code=..` works
//! too). This runs as its own small process: its own window, its own NEW and
//! TEMPORARY WebView2 user data folder (so nothing of the user's Lemon profile is
//! touched or sent), through Lemon's proxy bridge, with device-bound session
//! credentials switched off. The user signs in to Google / YouTube Music and
//! presses "Send to SimpMusic": the cookies are read with the WebView2
//! CookieManager (wry `cookies()`), only youtube.com / google.com ones are kept,
//! sealed with AES-256-GCM under a key derived from the one-time code (HKDF,
//! bound to the port) and posted once to 127.0.0.1:<port>. SimpMusic's HMAC ack
//! is checked, the window closes and the temporary profile is deleted.
//!
//! Standing rule for logs: hosts only. Never cookies, codes, ports or paths.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

pub const CODE_BYTES: usize = 20;
const ALPH: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const SALT: &[u8] = b"SMLH1 SimpMusic<-Lemon handoff";

/// Chromium features that bind Google's cookies to the browser's device key:
/// a bound cookie would stop working in SimpMusic within minutes. Same list as
/// SimpMusic's own private sign-in window.
const DBSC_OFF: &str = "--disable-features=EnableBoundSessionCredentials,DeviceBoundSessions,EnableChromeRefreshTokenBinding,EnableChromeRefreshTokenBindingUpgrade,EnableCookieBindingCookieUpgrade --enable-features=BoundSessionCredentialsKillSwitch";

const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";

// ---------------------------------------------------------------- protocol

#[allow(dead_code)] // used by the tests and kept for the protocol
pub fn encode_code(code: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in code {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(ALPH[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPH[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// "ABCD-EFGH-…"
#[allow(dead_code)] // used by the tests and kept for the protocol
pub fn display_code(code: &[u8]) -> String {
    encode_code(code).as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_string()).collect::<Vec<_>>().join("-")
}

/// 32 base32 letters, dashes / spaces / case ignored.
pub fn parse_code(text: &str) -> Option<[u8; CODE_BYTES]> {
    let s: Vec<u8> = text.bytes().filter(|c| *c != b'-' && !c.is_ascii_whitespace()).map(|c| c.to_ascii_uppercase()).collect();
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; CODE_BYTES];
    let (mut buf, mut bits, mut i) = (0u32, 0u32, 0usize);
    for c in s {
        let v = ALPH.iter().position(|a| *a == c)? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            out[i] = (buf >> (bits - 8)) as u8;
            i += 1;
            bits -= 8;
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// "SMLH1:<port>:<code>"
pub fn parse_pairing(text: &str) -> Option<(u16, [u8; CODE_BYTES])> {
    let t = text.trim();
    let rest = t.strip_prefix("SMLH1:").or_else(|| t.strip_prefix("smlh1:"))?;
    let (port, code) = rest.split_once(':')?;
    let port: u16 = port.trim().parse().ok().filter(|p| *p > 0)?;
    Some((port, parse_code(code)?))
}

pub struct Keys {
    pub aes: [u8; 32],
    pub mac: [u8; 32],
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.aes = [0; 32];
        self.mac = [0; 32];
    }
}

pub fn keys(code: &[u8; CODE_BYTES], port: u16) -> Keys {
    let hk = hkdf::Hkdf::<Sha256>::new(Some(SALT), code);
    let mut okm = [0u8; 64];
    hk.expand(format!("SMLH1 keys|127.0.0.1:{port}").as_bytes(), &mut okm).expect("64 bytes is a valid HKDF length");
    let mut k = Keys { aes: [0; 32], mac: [0; 32] };
    k.aes.copy_from_slice(&okm[..32]);
    k.mac.copy_from_slice(&okm[32..]);
    okm = [0; 64];
    let _ = okm;
    k
}

fn aad(port: u16) -> Vec<u8> {
    format!("SMLH1 handoff|127.0.0.1:{port}").into_bytes()
}

pub fn proof(k: &Keys, label: &str, n: &str) -> String {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&k.mac).expect("any key length");
    m.update(format!("SMLH1 {label}|{n}").as_bytes());
    b64u(&m.finalize().into_bytes())
}

/// Constant-time equality of two proofs.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn seal(k: &Keys, port: u16, nonce: &[u8; 12], plaintext: &[u8]) -> Vec<u8> {
    let c = Aes256Gcm::new_from_slice(&k.aes).expect("32-byte key");
    c.encrypt(Nonce::from_slice(nonce), Payload { msg: plaintext, aad: &aad(port) }).expect("AES-GCM encrypt")
}

#[allow(dead_code)] // used by the tests and kept for the protocol
pub fn open(k: &Keys, port: u16, nonce: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
    if nonce.len() != 12 {
        return None;
    }
    let c = Aes256Gcm::new_from_slice(&k.aes).ok()?;
    c.decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: &aad(port) }).ok()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url without padding.
pub fn b64u(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for ch in data.chunks(3) {
        let n = match ch.len() {
            3 => (ch[0] as u32) << 16 | (ch[1] as u32) << 8 | ch[2] as u32,
            2 => (ch[0] as u32) << 16 | (ch[1] as u32) << 8,
            _ => (ch[0] as u32) << 16,
        };
        let chars = ch.len() + 1;
        for i in 0..chars {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

#[allow(dead_code)] // used by the tests and kept for the protocol
pub fn unb64u(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = B64.iter().position(|b| *b == c)? as u32;
        buf = (buf << 6) | v;
        bits += 6;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("OS random numbers");
    b
}

// ------------------------------------------------------- talking to SimpMusic

/// One HTTP/1.1 request to 127.0.0.1:<port> over a plain socket (never through
/// any proxy). Returns (status, body).
fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String), String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| "SimpMusic is not listening (closed or expired)".to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(15)));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUser-Agent: Lemon/{}\r\nConnection: close\r\n", env!("CARGO_PKG_VERSION"));
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    s.write_all(req.as_bytes()).map_err(|_| "could not reach SimpMusic".to_string())?;
    let mut raw = Vec::new();
    let _ = s.take(1 << 20).read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let (head, rest) = text.split_once("\r\n\r\n").ok_or("SimpMusic gave no answer")?;
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("bad answer")?;
    // HttpServer may answer chunked: take the JSON object out of the body either way.
    let body = match (rest.find('{'), rest.rfind('}')) {
        (Some(a), Some(b)) if b >= a => rest[a..=b].to_string(),
        _ => String::new(),
    };
    Ok((status, body))
}

fn json_str(body: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body).ok()?.get(key)?.as_str().map(|s| s.to_string())
}

/// Checks SimpMusic is listening and has the same code (HMAC proof).
pub fn hello(port: u16, code: &[u8; CODE_BYTES]) -> Result<(), String> {
    let k = keys(code, port);
    let n = b64u(&random::<16>());
    let (st, body) = http(port, "GET", &format!("/smlh1/hello?n={n}"), None)?;
    if st != 200 {
        return Err(format!("SimpMusic refused ({st})"));
    }
    match json_str(&body, "proof") {
        Some(p) if same(&p, &proof(&k, "hello", &n)) => Ok(()),
        _ => Err("the code doesn't match SimpMusic's (copy it again)".into()),
    }
}

/// Seals the payload and posts it once; Ok when SimpMusic's ack is right.
pub fn send(port: u16, code: &[u8; CODE_BYTES], payload: &str) -> Result<(), String> {
    let k = keys(code, port);
    let nonce = random::<12>();
    let ct = seal(&k, port, &nonce, payload.as_bytes());
    let n = b64u(&nonce);
    let body = serde_json::json!({ "v": 1, "n": n, "ct": b64u(&ct) }).to_string();
    let (st, answer) = http(port, "POST", "/smlh1/handoff", Some(&body))?;
    if st != 200 {
        return Err(format!("SimpMusic refused the sign-in ({st})"));
    }
    match json_str(&answer, "ack") {
        Some(a) if same(&a, &proof(&k, "ack", &n)) => Ok(()),
        _ => Err("SimpMusic's answer could not be verified".into()),
    }
}

/// The JSON payload from (name, value, domain, path, secure, httpOnly, expires).
pub fn payload(cookies: &[(String, String, String, String, bool, bool, i64)], now: u64) -> String {
    let list: Vec<serde_json::Value> = cookies
        .iter()
        .map(|(n, v, d, p, s, h, e)| serde_json::json!({ "name": n, "value": v, "domain": d, "path": p, "secure": s, "httpOnly": h, "expires": e }))
        .collect();
    serde_json::json!({ "v": 1, "from": "Lemon", "ts": now, "cookies": list }).to_string()
}

pub fn allowed_domain(domain: &str) -> bool {
    let h = domain.trim_start_matches('.').to_ascii_lowercase();
    h == "youtube.com" || h.ends_with(".youtube.com") || h == "google.com" || h.ends_with(".google.com")
}

// ------------------------------------------------------------ invocation

/// `Some(pairing)` when this process was started for SimpMusic:
/// `--simpmusic-signin [<port> <code>]` or `lemon://simpmusic-signin?port=..&code=..`.
pub fn invocation(argv: &[String]) -> Option<Option<(u16, [u8; CODE_BYTES])>> {
    if let Some(i) = argv.iter().position(|a| a == "--simpmusic-signin") {
        let port = argv.get(i + 1).and_then(|p| p.parse::<u16>().ok()).filter(|p| *p > 0);
        let code = argv.get(i + 2).and_then(|c| parse_code(c));
        return Some(port.zip(code));
    }
    for a in argv.iter().skip(1) {
        let low = a.to_ascii_lowercase();
        if let Some(q) = low.strip_prefix("lemon://simpmusic-signin") {
            let q = q.trim_start_matches('/').trim_start_matches('?');
            let mut port = None;
            let mut code = None;
            for kv in q.split('&') {
                match kv.split_once('=') {
                    Some(("port", v)) => port = v.parse::<u16>().ok().filter(|p| *p > 0),
                    Some(("code", v)) => code = parse_code(&v.replace("%2d", "-")),
                    _ => {}
                }
            }
            return Some(port.zip(code));
        }
    }
    None
}

/// The Settings button / action: a separate process asks for the pairing text.
pub fn spawn_from_menu() {
    if let Ok(exe) = std::env::current_exe() {
        match std::process::Command::new(exe).arg("--simpmusic-signin").spawn() {
            Ok(_) => crate::log("[simpsign] sign-in window started from the menu"),
            Err(_) => crate::log("[simpsign] could not start the sign-in window"),
        }
    }
}

/// HKCU\Software\Classes\lemon → this lemon.exe, so SimpMusic (and the
/// lemon:// link) can find it. Only written when missing or pointing elsewhere.
#[cfg(windows)]
pub fn register_protocol() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let cmd = format!("\"{}\" \"%1\"", exe.display());
    let q = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Classes\lemon\shell\open\command", "/ve"])
        .creation_flags(0x0800_0000)
        .output();
    if let Ok(o) = q {
        if String::from_utf8_lossy(&o.stdout).contains(&cmd) {
            return;
        }
    }
    let add = |key: &str, name: Option<&str>, val: &str| {
        let mut a = vec!["add", key];
        match name {
            Some(n) => {
                a.push("/v");
                a.push(n);
            }
            None => a.push("/ve"),
        }
        a.extend(["/t", "REG_SZ", "/d", val, "/f"]);
        std::process::Command::new("reg").args(&a).creation_flags(0x0800_0000).status().map(|s| s.success()).unwrap_or(false)
    };
    let ok = add(r"HKCU\Software\Classes\lemon", None, "URL:Lemon")
        & add(r"HKCU\Software\Classes\lemon", Some("URL Protocol"), "")
        & add(r"HKCU\Software\Classes\lemon\shell\open\command", None, &cmd);
    crate::log(if ok { "[simpsign] lemon: protocol registered for this user" } else { "[simpsign] could not register the lemon: protocol" });
}

// ------------------------------------------------------------ the window

const BAR_H: f64 = 148.0;

fn bar_html(paired: bool) -> String {
    let pair_row = if paired {
        String::new()
    } else {
        r#"<div class="row" id="pairrow"><input id="pair" placeholder="SMLH1:…  (from SimpMusic › Log in › Sign in with Lemon)" spellcheck="false"><button id="connect">اتصال · Connect</button></div>"#.to_string()
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><style>
html,body{{margin:0;background:#141414;color:#eee;font:13px "Segoe UI",Tahoma,sans-serif;overflow:hidden}}
.wrap{{padding:10px 14px;display:flex;flex-direction:column;gap:6px;height:{h}px;box-sizing:border-box}}
.fa{{direction:rtl;font-family:Tahoma,"Segoe UI",sans-serif;line-height:1.6}}
.en{{color:#aaa;font-size:12px}}
.row{{display:flex;gap:8px;align-items:center}}
#status{{color:#f5c542;flex:1}}
button{{background:#f5c542;color:#111;border:0;border-radius:8px;padding:7px 14px;font-weight:600;cursor:pointer}}
button:disabled{{background:#555;color:#999;cursor:default}}
button.ghost{{background:#2a2a2a;color:#ddd}}
input{{flex:1;background:#222;color:#eee;border:1px solid #444;border-radius:8px;padding:7px 10px;font-family:Consolas,monospace}}
</style></head><body><div class="wrap">
<div class="fa">این پنجره فقط برای ورود SimpMusic به YouTube Music است: یک پروفایل خصوصی و موقت با پروکسی لیمو که بعد از ارسال پاک می‌شود. با «ارسال به SimpMusic» کوکی‌های ورود گوگل و یوتیوب (فقط youtube.com و google.com) با یک کد یک‌بارمصرف رمزگذاری و فقط روی همین کامپیوتر (127.0.0.1) به SimpMusic داده می‌شوند؛ چیزی به اینترنت یا گوشی نمی‌رود. هر وقت خواستید از «حساب گوگل › امنیت › دستگاه‌های شما» خارجش کنید.</div>
<div class="en">Private, temporary profile through Lemon's proxy, deleted after sending. "Send to SimpMusic" hands only the youtube.com / google.com sign-in cookies to SimpMusic on this computer (127.0.0.1), encrypted with a one-time code. Nothing goes to the internet or the phone.</div>
{pair_row}
<div class="row"><span id="status"></span><button id="send" disabled>ارسال به SimpMusic · Send to SimpMusic</button><button class="ghost" id="cancel">لغو · Cancel</button></div>
</div><script>
const $=id=>document.getElementById(id);
window.__status=t=>{{$("status").textContent=t}};
window.__ready=on=>{{$("send").disabled=!on}};
window.__paired=()=>{{const r=$("pairrow");if(r)r.remove()}};
$("send").onclick=()=>{{$("send").disabled=true;window.ipc.postMessage("send")}};
$("cancel").onclick=()=>window.ipc.postMessage("cancel");
const c=$("connect");if(c)c.onclick=()=>window.ipc.postMessage("pair:"+$("pair").value);
const p=$("pair");if(p)p.onkeydown=e=>{{if(e.key==="Enter")c.click()}};
</script></body></html>"#,
        h = BAR_H as i32
    )
}

enum Ev {
    Ui(String),
    Hello(Result<(), String>),
    Sent(Result<(), String>),
    Tick,
    Close,
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Runs the sign-in window; returns when it closed (the process then exits).
pub fn run(pairing: Option<(u16, [u8; CODE_BYTES])>, settings: crate::settings::Settings) {
    use tao::event::{Event, StartCause, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::{Rect, WebContext, WebViewBuilder};

    crate::log("[simpsign] sign-in window for SimpMusic");
    let temp_root = crate::settings::data_dir().join("temp");
    // A folder left by a crash still holds a signed-in Google session: remove it first.
    if let Ok(rd) = std::fs::read_dir(&temp_root) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with("simpsign-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let dir = temp_root.join(format!("simpsign-{}", crate::store::random_hex(8)));
    let _ = std::fs::create_dir_all(&dir);
    let bridge = match crate::proxy::Bridge::start(settings.proxy.clone()) {
        Ok(b) => b,
        Err(_) => {
            crate::log("[simpsign] proxy bridge did not start");
            return;
        }
    };
    let args = format!("--proxy-server=socks5://127.0.0.1:{} {DBSC_OFF}", bridge.port);

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = match WindowBuilder::new()
        .with_title("Lemon · Sign in for SimpMusic · ورود برای SimpMusic")
        .with_inner_size(tao::dpi::LogicalSize::new(1000.0, 780.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(520.0, 480.0))
        .build(&event_loop)
    {
        Ok(w) => w,
        Err(_) => return,
    };
    let rect = |x: f64, y: f64, w: f64, h: f64| Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(w.max(1.0), h.max(1.0)).into(),
    };
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let mut ctx = WebContext::new(Some(dir.clone()));

    let p_ui = proxy.clone();
    let bar_builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_html(bar_html(pairing.is_some()))
        .with_bounds(rect(0.0, 0.0, size.width, BAR_H))
        .with_ipc_handler(move |req| {
            let _ = p_ui.send_event(Ev::Ui(req.body().clone()));
        });
    #[cfg(windows)]
    let bar_builder = {
        use wry::WebViewBuilderExtWindows;
        bar_builder.with_additional_browser_args(args.clone())
    };
    let bar = match bar_builder.build_as_child(&window) {
        Ok(v) => v,
        Err(_) => {
            crate::log("[simpsign] engine did not start");
            return;
        }
    };
    let page_builder = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url("about:blank")
        .with_bounds(rect(0.0, BAR_H, size.width, size.height - BAR_H))
        .with_on_page_load_handler(|ev, url| {
            if matches!(ev, wry::PageLoadEvent::Finished) {
                let host = url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("");
                let host = host.rsplit('@').next().unwrap_or(host).split(':').next().unwrap_or(host);
                if !host.is_empty() {
                    crate::log(&format!("[simpsign] page {host}"));
                }
            }
        });
    #[cfg(windows)]
    let page_builder = {
        use wry::WebViewBuilderExtWindows;
        page_builder.with_additional_browser_args(args.clone())
    };
    let page = match page_builder.build_as_child(&window) {
        Ok(v) => v,
        Err(_) => {
            crate::log("[simpsign] page view did not start");
            return;
        }
    };

    let mut bar = Some(bar);
    let mut page = Some(page);
    let mut ctx = Some(ctx);
    let mut pairing = pairing;
    let mut verified = false;
    let mut ready = false;
    let mut sending = false;
    let set_status = |bar: &Option<wry::WebView>, t: &str| {
        if let Some(b) = bar {
            let _ = b.evaluate_script(&format!("window.__status({})", js_str(t)));
        }
    };
    let px_hello = proxy.clone();
    let start_hello = move |p: (u16, [u8; CODE_BYTES])| {
        let px = px_hello.clone();
        std::thread::spawn(move || {
            let _ = px.send_event(Ev::Hello(hello(p.0, &p.1)));
        });
    };
    if let Some(p) = pairing {
        start_hello(p);
        set_status(&bar, "در حال اتصال به SimpMusic… · Connecting to SimpMusic…");
    } else {
        set_status(&bar, "متن «SMLH1:…» را از SimpMusic بچسبانید · Paste the SMLH1:… text from SimpMusic");
    }
    {
        let px = proxy.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            if px.send_event(Ev::Tick).is_err() {
                break;
            }
        });
    }
    let _bridge = bridge;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let mut close = false;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => close = true,
            Event::WindowEvent { event: WindowEvent::Resized(s), .. } => {
                let s = s.to_logical::<f64>(window.scale_factor());
                if let Some(b) = &bar {
                    let _ = b.set_bounds(rect(0.0, 0.0, s.width, BAR_H));
                }
                if let Some(p) = &page {
                    let _ = p.set_bounds(rect(0.0, BAR_H, s.width, s.height - BAR_H));
                }
            }
            Event::UserEvent(Ev::Ui(msg)) => {
                if msg == "cancel" {
                    crate::log("[simpsign] cancelled");
                    close = true;
                } else if let Some(t) = msg.strip_prefix("pair:") {
                    match parse_pairing(t) {
                        Some(p) => {
                            pairing = Some(p);
                            start_hello(p);
                            set_status(&bar, "در حال اتصال به SimpMusic… · Connecting to SimpMusic…");
                        }
                        None => set_status(&bar, "این متن درست نیست؛ دوباره از SimpMusic کپی کنید · That text isn't right; copy it again from SimpMusic"),
                    }
                } else if msg == "send" && verified && ready && !sending {
                    if let (Some(p), Some(pg)) = (pairing, &page) {
                        match pg.cookies() {
                            Ok(all) => {
                                let mut list = Vec::new();
                                for c in all {
                                    let domain = c.domain().unwrap_or("").to_string();
                                    if !allowed_domain(&domain) {
                                        continue;
                                    }
                                    let expires = c.expires_datetime().map(|t| t.unix_timestamp()).unwrap_or(-1);
                                    list.push((
                                        c.name().to_string(),
                                        c.value().to_string(),
                                        domain,
                                        c.path().unwrap_or("/").to_string(),
                                        c.secure().unwrap_or(false),
                                        c.http_only().unwrap_or(false),
                                        expires,
                                    ));
                                }
                                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                                let body = payload(&list, now);
                                crate::log(&format!("[simpsign] sending the sign-in ({} cookies for youtube.com / google.com)", list.len()));
                                sending = true;
                                set_status(&bar, "در حال ارسال… · Sending…");
                                let px = proxy.clone();
                                std::thread::spawn(move || {
                                    let _ = px.send_event(Ev::Sent(send(p.0, &p.1, &body)));
                                });
                            }
                            Err(_) => set_status(&bar, "کوکی‌ها خوانده نشد · Could not read the cookies"),
                        }
                    }
                }
            }
            Event::UserEvent(Ev::Hello(r)) => match r {
                Ok(()) => {
                    verified = true;
                    crate::log("[simpsign] SimpMusic answered with the right code");
                    if let Some(b) = &bar {
                        let _ = b.evaluate_script("window.__paired()");
                    }
                    set_status(&bar, "وارد گوگل شوید، بعد «ارسال به SimpMusic» را بزنید · Sign in to Google, then press Send");
                    if let Some(pg) = &page {
                        let _ = pg.load_url(SIGN_IN_URL);
                    }
                }
                Err(e) => {
                    crate::log("[simpsign] SimpMusic did not answer the hello");
                    set_status(&bar, &format!("اتصال ممکن نشد · {e}"));
                }
            },
            Event::UserEvent(Ev::Tick) => {
                if verified && !sending {
                    if let Some(pg) = &page {
                        let signed = pg
                            .cookies()
                            .map(|all| all.iter().any(|c| (c.name() == "SAPISID" || c.name() == "__Secure-3PAPISID") && c.domain().map(|d| d.trim_start_matches('.').ends_with("youtube.com")).unwrap_or(false)))
                            .unwrap_or(false);
                        if signed != ready {
                            ready = signed;
                            if let Some(b) = &bar {
                                let _ = b.evaluate_script(&format!("window.__ready({signed})"));
                            }
                            if signed {
                                crate::log("[simpsign] YouTube sign-in present");
                                set_status(&bar, "وارد شدید. «ارسال به SimpMusic» را بزنید · Signed in. Press Send to SimpMusic");
                            }
                        }
                    }
                }
            }
            Event::UserEvent(Ev::Sent(r)) => match r {
                Ok(()) => {
                    crate::log("[simpsign] SimpMusic confirmed the sign-in");
                    set_status(&bar, "ارسال شد ✓ پنجره بسته می‌شود · Sent ✓ closing");
                    let px = proxy.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(1500));
                        let _ = px.send_event(Ev::Close);
                    });
                }
                Err(e) => {
                    sending = false;
                    crate::log("[simpsign] sending failed");
                    set_status(&bar, &format!("ارسال نشد · {e}"));
                    if let Some(b) = &bar {
                        let _ = b.evaluate_script(&format!("window.__ready({ready})"));
                    }
                }
            },
            Event::UserEvent(Ev::Close) => close = true,
            _ => {}
        }
        if close {
            window.set_visible(false);
            // Views first, then the engine environment; the browser process then
            // ends and the temporary profile can be deleted.
            page.take();
            bar.take();
            ctx.take();
            let mut gone = false;
            for _ in 0..40 {
                if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                    gone = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            crate::log(if gone { "[simpsign] temporary profile deleted" } else { "[simpsign] temporary profile still in use; deleted next time" });
            crate::log_flush(1500);
            *control_flow = ControlFlow::Exit;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> serde_json::Value {
        serde_json::from_str(include_str!("../docs/simpmusic-handoff-vectors.json")).unwrap()
    }
    fn s(k: &str) -> String {
        v()[k].as_str().unwrap().to_string()
    }
    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
    fn code() -> [u8; CODE_BYTES] {
        let h = s("code_bytes_hex");
        let mut c = [0u8; CODE_BYTES];
        for i in 0..CODE_BYTES {
            c[i] = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap();
        }
        c
    }
    fn port() -> u16 {
        v()["port"].as_u64().unwrap() as u16
    }

    #[test]
    fn simpsign_code_format() {
        assert_eq!(encode_code(&code()), s("code"));
        assert_eq!(display_code(&code()), s("code_display"));
        assert_eq!(parse_code(&s("code_display")), Some(code()));
        assert_eq!(parse_code(&s("code").to_lowercase()), Some(code()));
        assert_eq!(parse_code(&s("code")[1..]), None);
        assert_eq!(parse_pairing(&s("pairing")), Some((port(), code())));
        assert_eq!(parse_pairing("SMLH1:0:AAAA"), None);
        for _ in 0..50 {
            let c = random::<CODE_BYTES>();
            assert_eq!(parse_code(&display_code(&c)), Some(c));
        }
    }

    #[test]
    fn simpsign_keys_and_proofs() {
        let k = keys(&code(), port());
        assert_eq!(hex(&k.aes), s("aes_key_hex"));
        assert_eq!(hex(&k.mac), s("mac_key_hex"));
        assert_eq!(hex(&keys(&code(), port() + 1).aes), s("other_port_aes_key_hex"));
        assert_eq!(proof(&k, "hello", &s("hello_n")), s("hello_proof"));
        assert_eq!(proof(&k, "ack", &s("nonce")), s("ack"));
        assert!(same(&s("ack"), &s("ack")) && !same(&s("ack"), &s("hello_proof")));
    }

    #[test]
    fn simpsign_seal_matches_vector() {
        let k = keys(&code(), port());
        let n = unb64u(&s("nonce")).unwrap();
        let mut nonce = [0u8; 12];
        nonce.copy_from_slice(&n);
        let ct = seal(&k, port(), &nonce, s("plaintext").as_bytes());
        assert_eq!(b64u(&ct), s("ct"));
        assert_eq!(open(&k, port(), &n, &unb64u(&s("ct")).unwrap()).unwrap(), s("plaintext").into_bytes());
        assert!(open(&k, port(), &n, &unb64u(&s("tampered_ct")).unwrap()).is_none());
        assert!(open(&k, port() + 1, &n, &unb64u(&s("ct")).unwrap()).is_none());
        let mut wrong = code();
        wrong[0] ^= 1;
        assert!(open(&keys(&wrong, port()), port(), &n, &unb64u(&s("ct")).unwrap()).is_none());
    }

    #[test]
    fn simpsign_base64url() {
        for len in 0..40usize {
            let d: Vec<u8> = (0..len as u8).map(|x| x.wrapping_mul(37)).collect();
            assert_eq!(unb64u(&b64u(&d)).unwrap(), d);
        }
        assert_eq!(b64u(b"\xfb\xff"), "-_8");
        assert!(unb64u("a+b").is_none());
    }

    #[test]
    fn simpsign_invocation_and_payload() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(invocation(&a(&["lemon.exe", "--simpmusic-signin", "52345", &s("code_display")])), Some(Some((52345, code()))));
        assert_eq!(invocation(&a(&["lemon.exe", "--simpmusic-signin"])), Some(None));
        assert_eq!(invocation(&a(&["lemon.exe", &format!("lemon://simpmusic-signin?port=52345&code={}", s("code"))])), Some(Some((52345, code()))));
        assert_eq!(invocation(&a(&["lemon.exe", "https://example.com"])), None);
        assert!(allowed_domain(".youtube.com") && allowed_domain("accounts.google.com") && !allowed_domain("youtube.com.evil.net"));
        let p = payload(&[("SAPISID".into(), "x".into(), ".youtube.com".into(), "/".into(), true, false, -1)], 5);
        let j: serde_json::Value = serde_json::from_str(&p).unwrap();
        assert_eq!(j["v"], 1);
        assert_eq!(j["ts"], 5);
        assert_eq!(j["cookies"][0]["name"], "SAPISID");
        assert_eq!(j["cookies"][0]["httpOnly"], false);
    }
}

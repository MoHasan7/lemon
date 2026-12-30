//! 0.4.2: privacy scrubbing for everything Lemon writes about itself
//! (lemon.log, the performance report, the diagnostics export), the engine
//! event history (process failures, downloads), the hang watchdog and a few
//! facts about the machine's graphics.
//!
//! Scrubbing rules (the user asked for them after the 0.4.1 report showed
//! full addresses, a run.app id and his Windows user name):
//! - an address keeps only its scheme and host: "https://aistudio.google.com";
//!   host labels that look like ids (long, with digits) become "*";
//!   data: and blob: addresses become "data:" / "blob:"; loopback hosts
//!   (the proxy bridge) become "localhost" without the port
//! - %LOCALAPPDATA%, %TEMP% and %USERPROFILE% replace those folders, the
//!   Lemon folder becomes "<lemon>", any other drive path keeps only its
//!   last part ("<path>\file.zip")
//! - long hex runs (tokens, hashes, ids) become "<id>"

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

const SCHEMES: &[&str] = &[
    "https://", "http://", "wss://", "ws://", "ftp://", "file:", "data:", "blob:", "socks5://", "socks4://",
    "socks://", "chrome-extension://", "extension://", "edge://", "chrome://", "about:", "javascript:",
];

fn looks_like_id(label: &str) -> bool {
    let digits = label.chars().filter(|c| c.is_ascii_digit()).count();
    (label.len() >= 12 && digits >= 3) || label.len() >= 24
}

/// "https://a.b.example.com/path?x" -> "https://a.b.example.com"
pub fn origin(url: &str) -> String {
    let u = url.trim();
    let lower = u.get(..u.len().min(24)).unwrap_or("").to_ascii_lowercase();
    for s in ["data:", "blob:", "javascript:", "file:"] {
        if lower.starts_with(s) {
            return s.to_string();
        }
    }
    if lower.starts_with("about:") {
        let end = u.find(['?', '#']).unwrap_or(u.len());
        return u[..end].to_string();
    }
    if lower.starts_with("chrome-extension://") || lower.starts_with("extension://") {
        return "extension:".into();
    }
    let Some(i) = u.find("://") else { return String::new() };
    let scheme = u[..i].to_ascii_lowercase();
    let rest = &u[i + 3..];
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let mut host = &rest[..end];
    if let Some(at) = host.rfind('@') {
        host = &host[at + 1..];
    }
    // drop the port ([v6]:port and host:port)
    let host = if host.starts_with('[') {
        host.split(']').next().map(|h| format!("{h}]")).unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    };
    let host = host.to_ascii_lowercase();
    if host == "127.0.0.1" || host == "localhost" || host == "[::1]" {
        return format!("{scheme}://localhost");
    }
    let labels: Vec<String> = host
        .split('.')
        .map(|l| if looks_like_id(l) { "*".to_string() } else { l.to_string() })
        .collect();
    format!("{scheme}://{}", labels.join("."))
}

/// Host only ("aistudio.google.com"), scrubbed like `origin`.
pub fn host(url: &str) -> String {
    let o = origin(url);
    match o.find("://") {
        Some(i) => o[i + 3..].to_string(),
        None => o,
    }
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'
}

fn url_end(s: &str) -> usize {
    s.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`' | ')' | ']' | '}' | '|'))
        .unwrap_or(s.len())
}

fn replace_ci(text: &str, needle: &str, with: &str) -> String {
    if needle.len() < 4 {
        return text.to_string();
    }
    let lt = text.to_ascii_lowercase();
    let ln = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while let Some(p) = lt[i..].find(&ln) {
        out.push_str(&text[i..i + p]);
        out.push_str(with);
        i += p + ln.len();
    }
    out.push_str(&text[i..]);
    out
}

fn known_dirs() -> Vec<(String, &'static str)> {
    let mut v = vec![];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.display().to_string())) {
        v.push((d, "<lemon>"));
    }
    // 0.4.4: the data folder (it can be anywhere the user picked) and
    // Windows' own %TEMP% (Lemon's TEMP now points into the data folder)
    for (p, name) in [(crate::storage::root(), "<data>"), (crate::storage::sys_temp(), "%TEMP%")] {
        let p = p.display().to_string().trim_end_matches('\\').to_string();
        if p.len() > 3 {
            v.push((p, name));
        }
    }
    for (var, name) in [("LOCALAPPDATA", "%LOCALAPPDATA%"), ("APPDATA", "%APPDATA%"), ("USERPROFILE", "%USERPROFILE%")] {
        if let Ok(p) = std::env::var(var) {
            let p = p.trim_end_matches('\\').to_string();
            if p.len() > 3 {
                v.push((p, name));
            }
        }
    }
    // longest first so %LOCALAPPDATA% wins over %USERPROFILE%
    v.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    v
}

/// Scrub one piece of text (a log line, a whole report).
pub fn scrub(text: &str) -> String {
    // 1. addresses
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < text.len() {
        let rest = &text[i..];
        let boundary = i == 0 || !is_word(text[..i].chars().next_back().unwrap_or(' '));
        let mut hit = None;
        if boundary && bytes[i].is_ascii_alphabetic() {
            let head = rest.get(..rest.len().min(20)).unwrap_or(rest).to_ascii_lowercase();
            if let Some(s) = SCHEMES.iter().find(|s| head.starts_with(**s)) {
                hit = Some(s.len());
            }
        }
        match hit {
            Some(_) => {
                let end = url_end(rest);
                let tok = &rest[..end];
                let o = origin(tok);
                out.push_str(if o.is_empty() { "<address>" } else { &o });
                i += end.max(1);
            }
            None => {
                let c = rest.chars().next().unwrap_or(' ');
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    // 2. folders: known ones by name (plain and JSON-escaped backslashes)
    for (dir, name) in known_dirs() {
        out = replace_ci(&out, &dir.replace('\\', "\\\\"), name);
        out = replace_ci(&out, &dir, name);
    }
    // any other C:\Users\<name>
    for sep in ["\\\\", "\\"] {
        let pat = format!("{sep}users{sep}");
        let mut guard = 0;
        while let Some(p) = out.to_ascii_lowercase().find(&pat) {
            guard += 1;
            if guard > 50 {
                break;
            }
            let start = p + pat.len();
            let end = out[start..].find(['\\', '"', ' ', '/']).map(|e| start + e).unwrap_or(out.len());
            let drive = if p >= 2 && out.as_bytes()[p - 1] == b':' { p - 2 } else { p };
            out.replace_range(drive..end, "%USERPROFILE%");
        }
    }
    // 3. other drive paths: keep the last part only
    let mut res = String::with_capacity(out.len());
    let ob = out.as_bytes();
    let mut j = 0;
    while j < out.len() {
        let at_drive = ob[j].is_ascii_alphabetic()
            && ob.get(j + 1) == Some(&b':')
            && ob.get(j + 2) == Some(&b'\\')
            && (j == 0 || !ob[j - 1].is_ascii_alphanumeric());
        if at_drive {
            let rest = &out[j..];
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '|' | ')' | ',')).unwrap_or(rest.len());
            let p = &rest[..end];
            let last = p.trim_end_matches('\\').rsplit('\\').next().unwrap_or("");
            res.push_str("<path>/");
            res.push_str(last);
            j += end.max(1);
        } else {
            let c = out[j..].chars().next().unwrap_or(' ');
            res.push(c);
            j += c.len_utf8();
        }
    }
    // 4. long hex runs
    let mut fin = String::with_capacity(res.len());
    let mut run = String::new();
    let flush = |run: &mut String, fin: &mut String| {
        if run.len() >= 24 && run.chars().all(|c| c.is_ascii_hexdigit()) {
            fin.push_str("<id>");
        } else {
            fin.push_str(run);
        }
        run.clear();
    };
    for c in res.chars() {
        if c.is_ascii_hexdigit() {
            run.push(c);
        } else {
            flush(&mut run, &mut fin);
            fin.push(c);
        }
    }
    flush(&mut run, &mut fin);
    fin
}

// ------------------------------------------------------------ event history

static EVENTS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// An engine event worth keeping for the report (process failures,
/// downloads, hangs). Also written to lemon.log.
pub fn event(kind: &str, text: &str) {
    let line = format!("[{kind}] {text}");
    crate::log(&line);
    if let Ok(mut e) = EVENTS.lock() {
        if e.len() >= 120 {
            e.pop_front();
        }
        e.push_back(format!("{} +{}s {}", crate::telemetry::now(), crate::since_start() / 1000, scrub(&line)));
    }
}

pub fn events() -> Vec<String> {
    EVENTS.lock().map(|e| e.iter().cloned().collect()).unwrap_or_default()
}

/// COREWEBVIEW2_PROCESS_FAILED_KIND
pub fn failed_kind(k: i32) -> &'static str {
    match k {
        0 => "BROWSER_PROCESS_EXITED",
        1 => "RENDER_PROCESS_EXITED",
        2 => "RENDER_PROCESS_UNRESPONSIVE",
        3 => "FRAME_RENDER_PROCESS_EXITED",
        4 => "UTILITY_PROCESS_EXITED",
        5 => "SANDBOX_HELPER_PROCESS_EXITED",
        6 => "GPU_PROCESS_EXITED",
        7 => "PPAPI_PLUGIN_PROCESS_EXITED",
        8 => "PPAPI_BROKER_PROCESS_EXITED",
        _ => "UNKNOWN_PROCESS_EXITED",
    }
}

/// COREWEBVIEW2_PROCESS_FAILED_REASON
pub fn failed_reason(r: i32) -> &'static str {
    match r {
        0 => "UNEXPECTED",
        1 => "UNRESPONSIVE",
        2 => "TERMINATED",
        3 => "CRASHED",
        4 => "LAUNCH_FAILED",
        5 => "OUT_OF_MEMORY",
        6 => "PROFILE_DELETED",
        _ => "OTHER",
    }
}

/// COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON
pub fn interrupt_reason(r: i32) -> &'static str {
    match r {
        0 => "NONE",
        1 => "FILE_FAILED",
        2 => "FILE_ACCESS_DENIED",
        3 => "FILE_NO_SPACE",
        4 => "FILE_NAME_TOO_LONG",
        5 => "FILE_TOO_LARGE",
        6 => "FILE_MALICIOUS",
        7 => "FILE_TRANSIENT_ERROR",
        8 => "FILE_BLOCKED_BY_POLICY",
        9 => "FILE_SECURITY_CHECK_FAILED",
        10 => "FILE_TOO_SHORT",
        11 => "FILE_HASH_MISMATCH",
        12 => "NETWORK_FAILED",
        13 => "NETWORK_TIMEOUT",
        14 => "NETWORK_DISCONNECTED",
        15 => "NETWORK_SERVER_DOWN",
        16 => "NETWORK_INVALID_REQUEST",
        17 => "SERVER_FAILED",
        18 => "SERVER_NO_RANGE",
        19 => "SERVER_BAD_CONTENT",
        20 => "SERVER_UNAUTHORIZED",
        21 => "SERVER_CERTIFICATE_PROBLEM",
        22 => "SERVER_FORBIDDEN",
        23 => "SERVER_UNEXPECTED_RESPONSE",
        24 => "SERVER_CONTENT_LENGTH_MISMATCH",
        25 => "SERVER_CROSS_ORIGIN_REDIRECT",
        26 => "USER_CANCELED",
        27 => "USER_SHUTDOWN",
        28 => "USER_PAUSED",
        29 => "DOWNLOAD_PROCESS_CRASHED",
        _ => "OTHER",
    }
}

/// The file type of a download, never its name.
pub fn file_kind(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or("");
    match name.rsplit_once('.') {
        Some((_, ext)) if ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => format!(".{}", ext.to_ascii_lowercase()),
        _ => "(no extension)".into(),
    }
}

// ------------------------------------------------------------ hang watchdog

/// ms since start when the window's thread last answered a ping
pub static LAST_PONG: AtomicU64 = AtomicU64::new(0);
/// what the window's thread was doing (updated each tick and per event)
pub static SNAPSHOT: Mutex<String> = Mutex::new(String::new());
pub static CURRENT: Mutex<&'static str> = Mutex::new("");

/// "1.9 GB" free commit, for log lines.
pub fn commit_short() -> String {
    let (f, _) = crate::lean::commit_now();
    if f == u64::MAX {
        return "?".into();
    }
    format!("{:.1} GB", f as f64 / 1_073_741_824.0)
}

pub static DETAIL: Mutex<String> = Mutex::new(String::new());

pub fn set_current(what: &'static str) {
    if let Ok(mut c) = CURRENT.try_lock() {
        *c = what;
    }
    if let Ok(mut d) = DETAIL.try_lock() {
        d.clear();
    }
}

/// 0.4.9: what exactly the window's thread is doing within the current
/// event (a chrome command name, "closing a page view", ...), for hang
/// reports. Only fixed words and command names, never addresses.
pub fn set_detail(what: &str) {
    if let Ok(mut d) = DETAIL.try_lock() {
        d.clear();
        d.extend(what.chars().filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '_').take(48));
    }
}

pub fn set_snapshot(s: String) {
    if let Ok(mut x) = SNAPSHOT.try_lock() {
        *x = s;
    }
}

/// A thread that pings the window's thread every 2 s. When it has not
/// answered for 8 s a mini report goes to lemon.log (what it was handling,
/// the tabs, memory of this process), and another line when it comes back.
pub fn start_watchdog(proxy: tao::event_loop::EventLoopProxy<crate::UserEvent>) {
    let _ = std::thread::Builder::new().name("lemon-watchdog".into()).spawn(move || {
        let mut reported = false;
        let mut worst = 0u64;
        let mut prev_loop = crate::since_start();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if proxy.send_event(crate::UserEvent::Ping).is_err() {
                return;
            }
            let now = crate::since_start();
            // 0.4.9: a 2 s sleep that took far longer means Windows was
            // asleep (the clock keeps counting through sleep): not a hang
            // (his log had "not answered for 18464 s" after a night)
            let slept = now.saturating_sub(prev_loop) > 15_000;
            prev_loop = now;
            if slept {
                LAST_PONG.store(now.max(1), Ordering::Relaxed);
                if reported {
                    reported = false;
                    worst = 0;
                }
                continue;
            }
            let last = LAST_PONG.load(Ordering::Relaxed);
            if last == 0 {
                continue;
            }
            let gap = now.saturating_sub(last);
            if gap >= 8000 {
                worst = worst.max(gap);
                if !reported {
                    reported = true;
                    let cur0 = CURRENT.lock().map(|c| *c).unwrap_or("");
                    let det = DETAIL.try_lock().map(|d| d.clone()).unwrap_or_default();
                    let cur = if det.is_empty() { cur0.to_string() } else { format!("{cur0}: {det}") };
                    let snap = SNAPSHOT.lock().map(|s| s.clone()).unwrap_or_default();
                    event(
                        "hang",
                        &format!(
                            "window thread has not answered for {} s; handling '{cur}'; {snap}; lemon.exe {:.0} MB; {}",
                            gap / 1000,
                            own_memory_mb(),
                            system_memory()
                        ),
                    );
                }
            } else if reported {
                reported = false;
                event("hang", &format!("window thread answered again (stuck about {} s)", worst / 1000));
                worst = 0;
            }
        }
    });
}

fn own_memory_mb() -> f64 {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut c = PROCESS_MEMORY_COUNTERS::default();
        if GetProcessMemoryInfo(GetCurrentProcess(), &mut c, std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32).is_ok() {
            return c.WorkingSetSize as f64 / 1_048_576.0;
        }
    }
    0.0
}

/// "system memory 81% used (12.9 of 15.9 GB)"
pub fn system_memory() -> String {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            let gb = |b: u64| b as f64 / 1_073_741_824.0;
            return format!(
                "system memory {}% used ({:.1} of {:.1} GB)",
                m.dwMemoryLoad,
                gb(m.ullTotalPhys - m.ullAvailPhys),
                gb(m.ullTotalPhys)
            );
        }
    }
    "system memory unknown".into()
}

// ------------------------------------------------------------ machine facts

/// Windows build number (10 = below 22000, 11 = 22000 and up).
pub fn windows_build() -> u32 {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
        let mut buf = [0u16; 32];
        let mut len = (buf.len() * 2) as u32;
        let ok = RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows_core::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            windows_core::w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        );
        if ok.is_ok() {
            let n = (len as usize / 2).saturating_sub(1).min(buf.len());
            return String::from_utf16_lossy(&buf[..n]).trim_matches('\0').parse().unwrap_or(0);
        }
    }
    0
}

/// (on battery, battery saver on)
pub fn power() -> (bool, bool) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut s = SYSTEM_POWER_STATUS::default();
        if GetSystemPowerStatus(&mut s).is_ok() {
            // ACLineStatus 0 = offline; SystemStatusFlag 1 = battery saver on
            return (s.ACLineStatus == 0, s.SystemStatusFlag == 1);
        }
    }
    (false, false)
}

/// Graphics adapters and desktop composition, for the report.
pub fn gpu_info() -> serde_json::Value {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_DESC1};
        let mut adapters = vec![];
        if let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut i = 0;
            while let Ok(a) = f.EnumAdapters1(i) {
                i += 1;
                if let Ok(d) = a.GetDesc1() {
                    let d: DXGI_ADAPTER_DESC1 = d;
                    let n = d.Description.iter().position(|c| *c == 0).unwrap_or(d.Description.len());
                    let name = String::from_utf16_lossy(&d.Description[..n]);
                    adapters.push(serde_json::json!({
                        "name": name,
                        "dedicated_mb": d.DedicatedVideoMemory / 1_048_576,
                        "shared_mb": d.SharedSystemMemory / 1_048_576,
                        "software": d.Flags & 2 != 0,
                    }));
                }
                if i > 6 {
                    break;
                }
            }
        }
        let comp = {
            use windows::Win32::Graphics::Dwm::DwmIsCompositionEnabled;
            DwmIsCompositionEnabled().map(|b| b.as_bool()).unwrap_or(true)
        };
        let (battery, saver) = power();
        return serde_json::json!({
            "adapters": adapters,
            "dwm_composition": comp,
            "windows_build": windows_build(),
            "on_battery": battery,
            "battery_saver": saver,
        });
    }
    #[cfg(not(windows))]
    serde_json::json!({})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_addresses() {
        assert_eq!(origin("https://aistudio.google.com/apps/218e?x=1"), "https://aistudio.google.com");
        assert_eq!(
            origin("https://ais-dev-alhgvb4ggaxxzmwq56rukx-40640716706.europe-west2.run.app/?__aistudio_auth_token=abc"),
            "https://*.europe-west2.run.app"
        );
        assert_eq!(origin("data:text/html;base64,AAAA"), "data:");
        assert_eq!(origin("blob:https://x.com/123"), "blob:");
        assert_eq!(origin("socks5://127.0.0.1:10247"), "socks5://localhost");
        let s = scrub("open https://www.google.com/search?q=secret now --proxy-server=socks5://127.0.0.1:10247 x");
        assert_eq!(s, "open https://www.google.com now --proxy-server=socks5://localhost x");
        let s = scrub(r#"{"url":"https://a.com/p?t=1","p":"E:\\lemon\\x_14\\webview2\\Runtime.159"}"#);
        assert!(s.contains(r#""url":"https://a.com""#), "{s}");
        assert!(!s.contains("x_14"), "{s}");
        let s = scrub(r"downloaded C:\Users\admin\AppData\Local\Temp\lemon-update\a.zip (sha256 5877f41456524935851dcac8adc7b7ad1edd587d22f07cf54c5502fd4cbeb873)");
        assert!(!s.contains("admin"), "{s}");
        assert!(s.contains("<id>"), "{s}");
    }
}

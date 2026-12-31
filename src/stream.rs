//! 0.4.6 (experimental): big zip exports a page builds (AI Studio's
//! "Download app") streamed to disk piece by piece instead of being built
//! whole in the page's memory. See stream.js for the page side.
//!
//! Page -> Lemon (window.ipc, JSON, t = "zs"):
//!   begin {sid, est}            may Lemon take it? (est = bytes of the files)
//!   data  {sid, seq, d}         1 MB of zip bytes, base64
//!   end   {sid, seq, n}         all sent, n bytes in total
//!   abort {sid}                 the page gave up (its zip failed)
//! Lemon -> page: window.__lemonZs(sid, kind, seq, info) with kind
//!   ok | no | ack (seq written) | done (file closed) | err | cancel
//! The page keeps at most 3 pieces Lemon has not written yet. After "done"
//! the page "downloads" a 76-byte marker Blob (application/x-lemon-stream);
//! Lemon cancels that download and moves the part file to the name and
//! folder chosen for it (Save As dialog or download folder, like any
//! download). A marker that never comes (the page used the Blob some other
//! way) still gets the file saved after 60 s, named after the site.
//! Everything in the log is the site's host and sizes only.

use crate::{App, UserEvent};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use tao::event_loop::EventLoopProxy;

pub const JS: &str = include_str!("stream.js");
/// type of the marker Blob the page downloads after a streamed export
pub const MARK: &str = "application/x-lemon-stream";
/// bytes of the marker Blob (PLACE in stream.js)
pub const PLACE_LEN: i64 = 76;
/// download ids of streamed exports start here (engine ids are small)
pub const ID_BASE: u64 = 1 << 50;
/// a streamed export with no data for this long is dropped
const IDLE_MS: u64 = 120_000;
/// a finished export whose marker download never came is saved anyway
const CLAIM_MS: u64 = 60_000;

/// The page script for a view, or None when the feature is off.
pub fn script(s: &crate::settings::Settings) -> Option<String> {
    if !s.stream_exports || (!s.stream_all && s.stream_sites.is_empty()) {
        return None;
    }
    let sites: Vec<String> = s.stream_sites.iter().map(|x| site_of(x)).filter(|x| !x.is_empty()).collect();
    let sites = serde_json::to_string(&sites).unwrap_or_else(|_| "[]".into());
    let min = (s.stream_min_mb.max(1) as u64) * 1_048_576;
    Some(
        JS.replace("__SITES__", &sites)
            .replace("__ALL__", if s.stream_all { "true" } else { "false" })
            .replace("__MIN__", &min.to_string()),
    )
}

/// "https://AIStudio.google.com/apps/x" or "aistudio.google.com" -> "aistudio.google.com"
pub fn site_of(x: &str) -> String {
    let x = x.trim().to_ascii_lowercase();
    let x = x.split("://").nth(1).unwrap_or(&x).to_string();
    let host = x.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    host.trim_start_matches("*.").trim_start_matches('.').to_string()
}

fn host_of(url: &str) -> String {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return String::new();
    }
    site_of(u)
}

/// Is streaming allowed for this page address right now (settings as they
/// are now, the address Lemon tracks, never one the page claims)?
pub fn allowed(s: &crate::settings::Settings, url: &str) -> bool {
    if !s.stream_exports {
        return false;
    }
    let h = host_of(url);
    if h.is_empty() {
        return false;
    }
    s.stream_all || s.stream_sites.iter().map(|x| site_of(x)).any(|x| !x.is_empty() && (h == x || h.ends_with(&format!(".{x}"))))
}

/// The marker download a page makes after a streamed export.
pub fn is_marker(mime: &str, url: &str, total: i64) -> (bool, bool) {
    let by_type = mime.to_ascii_lowercase().starts_with(MARK);
    let by_size = url.starts_with("blob:") && total == PLACE_LEN;
    (by_type, by_size)
}

/// Standard base64 (with or without padding) -> bytes.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 4 * 3 + 3);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for &c in b {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// What the writer thread tells the window.
#[derive(Debug, Clone)]
pub struct Ev {
    pub sid: String,
    /// ack | done | err | moved | movefail
    pub kind: &'static str,
    pub seq: u64,
    pub bytes: u64,
    pub text: String,
}

enum W {
    /// 0.4.9: the page's base64 text; decoded here, not on the window's thread
    Data(u64, String),
    /// 0.4.13: raw bytes copied out of the shared buffer
    Bytes(u64, Vec<u8>),
    End(u64, u64),
    Abort,
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum St {
    Streaming,
    /// file complete, waiting for the page's marker download
    Done,
    /// being moved to its final place
    Moving,
}

pub struct Stream {
    tab: u64,
    sid: String,
    host: String,
    part: PathBuf,
    tx: Option<Sender<W>>,
    state: St,
    bytes: u64,
    est: u64,
    last: u64,
    dl: u64,
    pushed: u64,
    /// 0.4.13: memory shared with the page (two slots of SLOT bytes)
    #[cfg(windows)]
    sb: Option<crate::win::SharedBuf>,
    /// 0.4.13: browser process commit when the export started (bytes)
    browser0: u64,
    browser_peak: u64,
}

/// 0.4.13: bytes per slot of the shared buffer (two slots)
pub const SLOT: usize = 512 * 1024;

fn writer(path: PathBuf, rx: Receiver<W>, sid: String, proxy: EventLoopProxy<UserEvent>) {
    let send = |kind: &'static str, seq: u64, bytes: u64, text: String| {
        let _ = proxy.send_event(UserEvent::Zs(Ev { sid: sid.clone(), kind, seq, bytes, text }));
    };
    let f = match std::fs::File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            send("err", 0, 0, format!("create: {e}"));
            return;
        }
    };
    let mut w = std::io::BufWriter::with_capacity(4 << 20, f);
    let mut n = 0u64;
    let browser0 = crate::memguard::browser_commit();
    while let Ok(m) = rx.recv() {
        match m {
            W::Data(_, _) | W::Bytes(_, _) => {
                let (seq, b) = match m {
                    W::Bytes(seq, b) => (seq, b),
                    W::Data(seq, text) => match b64_decode(&text) {
                        Some(b) => (seq, b),
                        None => {
                            send("err", seq, n, "bad data".into());
                            drop(w);
                            let _ = std::fs::remove_file(&path);
                            return;
                        }
                    },
                    _ => unreachable!(),
                };
                if let Err(e) = w.write_all(&b) {
                    send("err", seq, n, format!("write: {e}"));
                    drop(w);
                    let _ = std::fs::remove_file(&path);
                    return;
                }
                n += b.len() as u64;
                // 0.4.9: while Windows' commit is short the page waits a
                // little longer for each acknowledgement, so it builds the
                // zip more slowly instead of in a burst
                let free = crate::memguard::FREE.load(std::sync::atomic::Ordering::Relaxed);
                let warn = crate::memguard::cfg().warn;
                if free < warn / 2 {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                } else if free < warn {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                // 0.4.13: the engine's browser process grew by more than
                // 256 MB since the export started: give it time to let go
                let bc = crate::memguard::browser_commit();
                if browser0 > 0 && bc > browser0 + 256 * 1_048_576 {
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                send("ack", seq, n, String::new());
            }
            W::End(seq, total) => {
                let r = w.flush().and_then(|_| w.get_ref().sync_all());
                drop(w);
                match r {
                    Err(e) => {
                        let _ = std::fs::remove_file(&path);
                        send("err", seq, n, format!("flush: {e}"));
                    }
                    Ok(_) if total != n => {
                        let _ = std::fs::remove_file(&path);
                        send("err", seq, n, format!("size {n} != {total}"));
                    }
                    Ok(_) => send("done", seq, n, String::new()),
                }
                return;
            }
            W::Abort => break,
        }
    }
    drop(w);
    let _ = std::fs::remove_file(&path);
}

fn mover(from: PathBuf, to: String, sid: String, bytes: u64, proxy: EventLoopProxy<UserEvent>) {
    let r = std::fs::rename(&from, &to).or_else(|_| {
        // another drive: copy, then delete the part file
        std::fs::copy(&from, &to).map(|_| {
            let _ = std::fs::remove_file(&from);
        })
    });
    let (kind, text) = match r {
        Ok(_) => ("moved", to),
        Err(e) => {
            let _ = std::fs::remove_file(&to);
            ("movefail", e.to_string())
        }
    };
    let _ = proxy.send_event(UserEvent::Zs(Ev { sid, kind, seq: 0, bytes, text }));
}

fn mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1_048_576.0)
}

/// Old part files from a Lemon that closed mid-export.
fn tidy_parts(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("lemon-export-") && name.ends_with(".part") {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|d| d.as_secs() > 3600).unwrap_or(false);
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn file_name(p: &str) -> String {
    Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

impl App {
    /// 0.4.9: a tab streaming an export keeps its page whatever happens.
    pub(crate) fn zs_tab_busy(&self, tab: u64) -> bool {
        self.streams.iter().any(|s| s.tab == tab && s.state == St::Streaming)
    }

    /// 0.4.9: what starting the export did to Windows' commit (3 s later).
    pub(crate) fn zs_probe(&mut self) {
        let (free, _) = crate::lean::commit_now();
        let before = self.zs_free_at_start;
        if before == 0 || before == u64::MAX || free == u64::MAX {
            return;
        }
        let d = before as i64 - free as i64;
        crate::log(&format!("[stream] 3 s after the start: commit free {} ({}{} since the start)", mb(free), if d >= 0 { "-" } else { "+" }, mb(d.unsigned_abs())));
    }

    fn zs_reply(&self, tab: u64, sid: &str, kind: &str, seq: u64, info: &str) {
        let Some(i) = self.index_of(tab) else { return };
        if let Some(v) = &self.tabs[i].view {
            let args = serde_json::json!([sid, kind, seq, info]);
            let _ = v.evaluate_script(&format!("window.__lemonZs&&window.__lemonZs(...{args})"));
        }
    }

    fn zs_dl_update(&mut self, dl: u64, f: impl FnOnce(&mut crate::browse::Dl)) {
        if let Some(d) = self.downloads.iter_mut().find(|d| d.id == dl) {
            f(d);
        }
    }

    fn zs_fail(&mut self, idx: usize, why: &str, toast: bool) {
        let s = self.streams.remove(idx);
        if let Some(tx) = &s.tx {
            let _ = tx.send(W::Abort);
        } else if s.state != St::Moving {
            let _ = std::fs::remove_file(&s.part);
        }
        crate::forensics::event("stream", &format!("{} export {} after {}: {why}", s.host, if why == "cancelled" { "cancelled" } else { "failed" }, mb(s.bytes)));
        let now = crate::now_ms();
        let cancelled = why == "cancelled";
        self.zs_dl_update(s.dl, |d| {
            d.state = if cancelled { "cancelled".into() } else { "failed".into() };
            d.ended = now;
            d.speed = 0.0;
        });
        if toast && !cancelled {
            let msg = if self.ui_fa() {
                "ذخیرهٔ مستقیم خروجی روی دیسک انجام نشد؛ صفحه آن را به روش معمول می‌سازد".to_string()
            } else {
                "Streaming the export to disk failed; the page builds it the usual way".to_string()
            };
            self.toast(&msg);
        }
        self.dl_save();
        self.push_downloads();
    }

    /// A "zs" message from a page.
    pub(crate) fn on_zs(&mut self, tab: u64, v: &serde_json::Value) {
        let Some(i) = self.index_of(tab) else { return };
        let sid = v["sid"].as_str().unwrap_or("").to_string();
        if sid.is_empty() || sid.len() > 40 || !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return;
        }
        let url = self.tabs[i].page_url.borrow().clone();
        let host = host_of(&url);
        let pos = self.streams.iter().position(|s| s.tab == tab && s.sid == sid);
        match v["op"].as_str().unwrap_or("") {
            "begin" => {
                let est = v["est"].as_u64().unwrap_or(0);
                if !allowed(&self.settings, &url) {
                    crate::forensics::event("stream", &format!("{host}: export of ~{} not streamed (site not on the list)", mb(est)));
                    self.zs_reply(tab, &sid, "no", 0, "site");
                    return;
                }
                // finished exports nobody downloaded yet: at most 3
                if self.streams.iter().filter(|s| s.state != St::Streaming).count() >= 3 {
                    crate::forensics::event("stream", &format!("{host}: export not streamed: 3 finished exports still wait to be saved"));
                    self.zs_reply(tab, &sid, "no", 0, "busy");
                    return;
                }
                // one export per tab: an older one that never finished is dropped
                if let Some(j) = self.streams.iter().position(|s| s.tab == tab && s.state == St::Streaming) {
                    self.zs_fail(j, "a new export started", false);
                }
                let dir = std::env::temp_dir();
                let _ = std::fs::create_dir_all(&dir);
                if self.streams.is_empty() {
                    tidy_parts(&dir);
                }
                let free = crate::browse::free_at(&dir.to_string_lossy());
                if free != u64::MAX && free < est.saturating_add(512 * 1_048_576) {
                    crate::forensics::event("stream", &format!("{host}: export of ~{} not streamed: only {} free on the data drive", mb(est), mb(free)));
                    self.zs_reply(tab, &sid, "no", 0, "disk");
                    return;
                }
                let part = dir.join(format!("lemon-export-{sid}.part"));
                let (tx, rx) = channel();
                let p = self.proxy.clone();
                let (pp, ss) = (part.clone(), sid.clone());
                if std::thread::Builder::new().name("lemon-stream".into()).spawn(move || writer(pp, rx, ss, p)).is_err() {
                    self.zs_reply(tab, &sid, "no", 0, "thread");
                    return;
                }
                let now = crate::now_ms();
                let mut dl = ID_BASE + now;
                while self.downloads.iter().any(|d| d.id == dl) {
                    dl += 1;
                }
                self.downloads.push(crate::browse::Dl {
                    id: dl,
                    name: format!("{host}.zip"),
                    path: String::new(),
                    url: "blob:".into(),
                    mime: "application/zip".into(),
                    total: 0,
                    state: "progress".into(),
                    started: now,
                    tab,
                    last: (0, now),
                    ..Default::default()
                });
                // 0.4.13: the zip bytes go through memory shared between
                // the page and lemon.exe (WebView2 CreateSharedBuffer +
                // PostSharedBufferToScript): the page writes 512 KB into a
                // slot and sends only {seq, n}; lemon.exe copies the slot to
                // the file. Before, every piece travelled as ~700 KB of
                // base64 text inside a web message, page -> engine (browser
                // process) -> lemon.exe; his 0.4.12 log has the browser
                // process at 1.3 then 1.9 GB of commit 1-2 s into every
                // export (76 MB before), which is what ran Windows' commit
                // out and ended the whole engine twice. Older runtimes (no
                // shared buffers) keep the text path.
                #[cfg(windows)]
                let sb = self.tabs[i].view.as_ref().and_then(|v| crate::win::shared_buffer(v, (2 * SLOT) as u64, &serde_json::json!({ "lemonZs": sid }).to_string()));
                #[cfg(windows)]
                let mode = if sb.is_some() { "sb" } else { "" };
                #[cfg(not(windows))]
                let mode = "";
                let browser0 = crate::memguard::browser_commit();
                self.streams.push(Stream {
                    tab, sid: sid.clone(), host: host.clone(), part, tx: Some(tx), state: St::Streaming, bytes: 0, est, last: now, dl, pushed: 0,
                    #[cfg(windows)]
                    sb,
                    browser0,
                    browser_peak: browser0,
                });
                let (free, _) = crate::lean::commit_now();
                crate::forensics::event("stream", &format!("{host}: streaming a page-built zip (~{} of files) to the data folder ({}); commit free {}, engine browser process {}", mb(est), if mode == "sb" { "shared memory" } else { "text messages" }, mb(free), mb(browser0)));
                self.zs_free_at_start = free;
                self.later("zs_probe", 3000);
                self.zs_reply(tab, &sid, "ok", 0, mode);
                self.push_downloads();
                self.later("zs_sweep", 30_000);
            }
            "data" => {
                let Some(j) = pos else {
                    self.zs_reply(tab, &sid, "err", 0, "unknown");
                    return;
                };
                let seq = v["seq"].as_u64().unwrap_or(0);
                let Some(bytes) = v["d"].as_str().filter(|d| !d.is_empty()).map(|d| d.to_string()) else {
                    self.zs_fail(j, "bad data", true);
                    self.zs_reply(tab, &sid, "err", seq, "data");
                    return;
                };
                self.streams[j].last = crate::now_ms();
                let bc = crate::memguard::browser_commit();
                if bc > self.streams[j].browser_peak {
                    self.streams[j].browser_peak = bc;
                }
                let ok = self.streams[j].tx.as_ref().map(|tx| tx.send(W::Data(seq, bytes)).is_ok()).unwrap_or(false);
                if !ok {
                    self.zs_fail(j, "writer gone", true);
                    self.zs_reply(tab, &sid, "err", seq, "writer");
                }
            }
            // 0.4.13: a slot of the shared buffer is full
            "sbdata" => {
                let Some(j) = pos else {
                    self.zs_reply(tab, &sid, "err", 0, "unknown");
                    return;
                };
                let seq = v["seq"].as_u64().unwrap_or(0);
                let n = v["n"].as_u64().unwrap_or(0) as usize;
                #[cfg(windows)]
                let bytes = match &self.streams[j].sb {
                    Some(b) if seq >= 1 && n > 0 && n <= SLOT => Some(b.copy_slot(((seq - 1) % 2) as usize * SLOT, n)),
                    _ => None,
                };
                #[cfg(not(windows))]
                let bytes: Option<Vec<u8>> = { let _ = n; None };
                let Some(bytes) = bytes else {
                    self.zs_fail(j, "bad data", true);
                    self.zs_reply(tab, &sid, "err", seq, "data");
                    return;
                };
                self.streams[j].last = crate::now_ms();
                let bc = crate::memguard::browser_commit();
                if bc > self.streams[j].browser_peak {
                    self.streams[j].browser_peak = bc;
                }
                let ok = self.streams[j].tx.as_ref().map(|tx| tx.send(W::Bytes(seq, bytes)).is_ok()).unwrap_or(false);
                if !ok {
                    self.zs_fail(j, "writer gone", true);
                    self.zs_reply(tab, &sid, "err", seq, "writer");
                }
            }
            "end" => {
                let Some(j) = pos else { return };
                let (seq, n) = (v["seq"].as_u64().unwrap_or(0), v["n"].as_u64().unwrap_or(0));
                if let Some(tx) = self.streams[j].tx.take() {
                    let _ = tx.send(W::End(seq, n));
                }
            }
            "abort" => {
                if let Some(j) = pos {
                    self.zs_fail(j, "the page's zip failed", false);
                }
            }
            _ => {}
        }
    }

    /// The writer or mover thread reports.
    pub(crate) fn on_zs_ev(&mut self, e: Ev) {
        let Some(j) = self.streams.iter().position(|s| s.sid == e.sid) else { return };
        let (tab, sid, dl) = (self.streams[j].tab, self.streams[j].sid.clone(), self.streams[j].dl);
        let now = crate::now_ms();
        match e.kind {
            "ack" => {
                self.streams[j].bytes = e.bytes;
                self.zs_reply(tab, &sid, "ack", e.seq, "");
                let s = &mut self.streams[j];
                let push = now.saturating_sub(s.pushed) >= 300;
                if push {
                    s.pushed = now;
                }
                self.zs_dl_update(dl, |d| {
                    let dt = now.saturating_sub(d.last.1);
                    if dt >= 500 {
                        let inst = (e.bytes as i64 - d.last.0).max(0) as f64 * 1000.0 / dt as f64;
                        d.speed = if d.speed == 0.0 { inst } else { d.speed * 0.6 + inst * 0.4 };
                        d.last = (e.bytes as i64, now);
                    }
                    d.got = e.bytes as i64;
                });
                if push {
                    self.push_downloads();
                }
            }
            "done" => {
                let s = &mut self.streams[j];
                s.bytes = e.bytes;
                s.state = St::Done;
                s.last = now;
                #[cfg(windows)]
                let shared = s.sb.take().is_some();
                #[cfg(not(windows))]
                let shared = false;
                let grew = s.browser_peak.saturating_sub(s.browser0);
                crate::forensics::event("stream", &format!("{}: export written, {} from ~{} of files (the page held ~1 MB at a time; {}; engine browser process peak +{})", s.host, mb(e.bytes), mb(s.est), if shared { "shared memory" } else { "text messages" }, mb(grew)));
                self.zs_dl_update(dl, |d| {
                    d.got = e.bytes as i64;
                    d.total = e.bytes as i64;
                });
                self.zs_reply(tab, &sid, "done", e.seq, "");
                self.push_downloads();
                self.later("zs_sweep", CLAIM_MS + 1_000);
            }
            "err" => {
                crate::forensics::event("stream", &format!("{}: writing the export failed: {}", self.streams[j].host, crate::forensics::scrub(&e.text)));
                self.streams[j].tx = None;
                self.zs_fail(j, "disk error", true);
                self.zs_reply(tab, &sid, "err", e.seq, "disk");
            }
            "moved" => {
                let s = self.streams.remove(j);
                crate::forensics::event("stream", &format!("{}: export saved as {} file, {}", s.host, crate::forensics::file_kind(&e.text), mb(e.bytes)));
                let name = file_name(&e.text);
                self.zs_dl_update(dl, |d| {
                    d.path = e.text.clone();
                    d.name = name.clone();
                    d.state = "done".into();
                    d.ended = now;
                    d.speed = 0.0;
                    d.got = e.bytes as i64;
                    d.total = e.bytes as i64;
                });
                let msg = if self.ui_fa() { format!("دانلود شد: {name}") } else { format!("Downloaded {name}") };
                self.toast(&msg);
                self.dl_save();
                self.push_downloads();
            }
            "movefail" => {
                crate::forensics::event("stream", &format!("{}: moving the export failed: {}", self.streams[j].host, crate::forensics::scrub(&e.text)));
                self.streams[j].state = St::Done;
                self.zs_fail(j, "move failed", false);
                let msg = if self.ui_fa() { "ذخیرهٔ فایل خروجی در پوشهٔ انتخابی انجام نشد".to_string() } else { "Could not save the export in that folder".to_string() };
                self.toast(&msg);
            }
            _ => {}
        }
    }

    fn zs_place(&mut self, j: usize, path: String) {
        let s = &mut self.streams[j];
        s.state = St::Moving;
        let (from, sid, bytes, dl) = (s.part.clone(), s.sid.clone(), s.bytes, s.dl);
        let name = file_name(&path);
        let p2 = path.clone();
        self.zs_dl_update(dl, |d| {
            d.name = name;
            d.path = p2;
        });
        self.push_downloads();
        let p = self.proxy.clone();
        let _ = std::thread::Builder::new().name("lemon-stream-move".into()).spawn(move || mover(from, path, sid, bytes, p));
    }

    /// The page "downloads" the marker after its export was streamed:
    /// cancel that and save the streamed file in its place. True = handled.
    #[cfg(windows)]
    pub(crate) fn zs_claim(&mut self, m: &crate::winx::DlMsg) -> bool {
        let (by_type, by_size) = is_marker(&m.mime, &m.url, m.total);
        if !by_type && !by_size {
            return false;
        }
        let j = self
            .streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.tab == m.tab && s.state == St::Done)
            .max_by_key(|(_, s)| s.last)
            .map(|(j, _)| j)
            .or_else(|| self.streams.iter().position(|s| s.state == St::Done));
        let Some(j) = j else {
            if by_type {
                // a marker with nothing behind it is never saved as a file
                crate::winx::finish_download(m.id, None);
                crate::forensics::event("stream", "marker download without a finished export: dropped");
                return true;
            }
            return false;
        };
        crate::winx::finish_download(m.id, None);
        let mut name = file_name(&m.path);
        if name.is_empty() || name.to_ascii_lowercase().ends_with(".crdownload") {
            name = format!("{}.zip", self.streams[j].host);
        }
        let bytes = self.streams[j].bytes;
        match self.dl_pick_path(&name, bytes as i64) {
            Some(path) => self.zs_place(j, path),
            None => self.zs_fail(j, "cancelled", false),
        }
        true
    }

    /// Downloads page buttons on a streamed export. True = handled.
    pub(crate) fn zs_act(&mut self, dl: u64, act: &str) -> bool {
        let Some(j) = self.streams.iter().position(|s| s.dl == dl) else { return false };
        match act {
            "cancel" | "remove" if self.streams[j].state != St::Moving => {
                let (tab, sid) = (self.streams[j].tab, self.streams[j].sid.clone());
                self.zs_reply(tab, &sid, "cancel", 0, "");
                self.zs_fail(j, "cancelled", false);
                act == "cancel"
            }
            "pause" | "resume" => {
                let msg = if self.ui_fa() { "این خروجی مکث نمی‌شود؛ می‌توانید لغوش کنید" } else { "This export can't be paused; you can cancel it" };
                self.toast(msg);
                true
            }
            _ => false,
        }
    }

    /// Every 30 s while exports exist: drop stalled ones, save unclaimed ones.
    pub(crate) fn zs_sweep(&mut self) {
        let now = crate::now_ms();
        let mut j = 0;
        while j < self.streams.len() {
            let s = &self.streams[j];
            let gone = self.index_of(s.tab).is_none();
            match s.state {
                St::Streaming if gone || now.saturating_sub(s.last) > IDLE_MS => {
                    self.zs_fail(j, if gone { "tab closed" } else { "the page stopped sending" }, false);
                    continue;
                }
                St::Done if now.saturating_sub(s.last) >= CLAIM_MS => {
                    // the page never downloaded the marker: save it anyway,
                    // in the download folder, never with a dialog
                    let host = s.host.clone();
                    crate::forensics::event("stream", &format!("{host}: no download followed the export; saving it in the download folder"));
                    let name = format!("{host}-export-{}.zip", crate::perf::utc(crate::telemetry::now()).1);
                    let dir = self.dl_folder();
                    let path = crate::browse::unique_path(&dir, &name, &[]);
                    self.zs_place(j, path);
                }
                _ => {}
            }
            j += 1;
        }
        if !self.streams.is_empty() {
            self.later("zs_sweep", 30_000);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn b64() {
        assert_eq!(b64_decode("TGVtb24=").unwrap(), b"Lemon");
        assert_eq!(b64_decode("TGVtb24").unwrap(), b"Lemon");
        assert_eq!(b64_decode("").unwrap(), b"");
        assert!(b64_decode("a*b").is_none());
    }
    #[test]
    fn sites() {
        assert_eq!(site_of("https://AIStudio.google.com/apps/x?y"), "aistudio.google.com");
        assert_eq!(site_of("*.google.com"), "google.com");
        assert_eq!(site_of("aistudio.google.com"), "aistudio.google.com");
    }
}

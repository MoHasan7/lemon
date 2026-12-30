//! 0.4.3: everyday browser basics. Downloads (folder, ask / remember, a
//! downloads page with pause / resume / cancel / open / show in folder and
//! a persisted list), zoom remembered per site, find / print / save as /
//! developer tools / view source from the chrome, site permissions,
//! clearing browsing data, links from other apps (default browser) and
//! reopening a chosen recently closed tab.

use crate::{blocker, settings, store, App, UserEvent};
#[cfg(windows)]
use crate::winx;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Dl {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub url: String,
    pub mime: String,
    pub total: i64,
    pub got: i64,
    /// asking | progress | paused | done | failed | cancelled
    pub state: String,
    pub reason: i32,
    pub can_resume: bool,
    /// unix ms
    pub started: u64,
    pub ended: u64,
    #[serde(skip)]
    pub tab: u64,
    /// bytes per second (live only)
    #[serde(skip)]
    pub speed: f64,
    #[serde(skip)]
    pub last: (i64, u64),
    /// the file was removed from disk (checked when the list is shown)
    #[serde(skip)]
    pub gone: bool,
}

#[derive(Serialize, Deserialize, Default)]
pub struct DlList {
    pub items: Vec<Dl>,
}

fn dl_file() -> PathBuf {
    settings::data_dir().join("downloads.json")
}

pub fn load_downloads() -> Vec<Dl> {
    let mut l: DlList = std::fs::read(dl_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    for d in &mut l.items {
        // Lemon closed while these ran: the engine dropped them
        if matches!(d.state.as_str(), "progress" | "paused" | "asking") {
            d.state = "failed".into();
            d.reason = 27; // USER_SHUTDOWN
            d.can_resume = false;
        }
    }
    l.items
}

/// The Windows Downloads folder (known folder), or the profile folder.
pub fn windows_downloads() -> String {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 0.4.5: free bytes on the drive of `dir` (u64::MAX when unknown).
pub fn free_at(dir: &str) -> u64 {
    crate::storage::free_space(Path::new(dir)).map(|(f, _)| f).unwrap_or(u64::MAX)
}

/// 0.4.5: Chrome's or Edge's own download folder (download.default_directory
/// in their Default profile's Preferences), when one is set and exists. His
/// Chrome saves to another drive while Windows' Downloads sits on a full C:.
pub fn other_browser_download_dir() -> Option<String> {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let la = std::env::var_os("LOCALAPPDATA")?;
        for rel in ["Google\\Chrome\\User Data\\Default\\Preferences", "Microsoft\\Edge\\User Data\\Default\\Preferences"] {
            let Ok(b) = std::fs::read(Path::new(&la).join(rel)) else { continue };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b) else { continue };
            if let Some(d) = v["download"]["default_directory"].as_str() {
                if !d.is_empty() && Path::new(d).is_dir() {
                    return Some(d.to_string());
                }
            }
        }
        None
    })
    .clone()
}

const GB: u64 = 1_073_741_824;

/// 0.4.5: the folder for downloads when the user picked none: Windows'
/// Downloads, unless its drive lacks room (`need` bytes + 1 GB); then
/// Chrome's / Edge's download folder, then `<data>\Downloads` (Lemon's data
/// drive), whichever has the most room. 0.4.3/0.4.4 always used Windows'
/// Downloads, so on a full C: the engine's temporary download file and the
/// zip itself had nowhere to go, while Chrome saved to his other drive.
pub fn roomy_default(need: u64) -> String {
    let win = windows_downloads();
    let want = need.saturating_add(GB);
    let wf = free_at(&win);
    if wf >= want {
        return win;
    }
    let mut best = (win.clone(), wf);
    let data_dl = crate::storage::root().join("Downloads").to_string_lossy().to_string();
    for c in [other_browser_download_dir(), Some(data_dl.clone())].into_iter().flatten() {
        let f = free_at(&c);
        if f > best.1 && f != u64::MAX {
            best = (c, f);
        }
    }
    if best.0 == data_dl {
        let _ = std::fs::create_dir_all(&data_dl);
    }
    if best.0 != win {
        static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::log(&format!(
                "[download] Windows Downloads has {:.1} GB free; downloads go to drive {} ({:.1} GB free) until a folder is chosen",
                wf as f64 / GB as f64,
                crate::storage::drive_of(Path::new(&best.0)),
                best.1 as f64 / GB as f64
            ));
        }
    }
    best.0
}

/// `dir/name`, or `dir/name (1).ext`, `(2)`… when taken (on disk or by a
/// running download).
pub fn unique_path(dir: &str, name: &str, taken: &[String]) -> String {
    let p = Path::new(dir).join(name);
    let free = |p: &Path| {
        let s = p.to_string_lossy().to_string();
        !p.exists() && !Path::new(&format!("{s}.crdownload")).exists() && !taken.iter().any(|t| t.eq_ignore_ascii_case(&s))
    };
    if free(&p) {
        return p.to_string_lossy().to_string();
    }
    let path = Path::new(name);
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| name.to_string());
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    // "archive.tar.gz" keeps ".tar" with the stem; fine for a file name
    for n in 1..1000 {
        let c = Path::new(dir).join(format!("{stem} ({n}){ext}"));
        if free(&c) {
            return c.to_string_lossy().to_string();
        }
    }
    p.to_string_lossy().to_string()
}

/// 0.4.8: what "Show in folder" opens for a download's path.
#[derive(Debug, PartialEq, Eq)]
pub enum ShowTarget {
    /// the file (or folder) exists: open its folder with it selected
    Select(String),
    /// it is gone: open the nearest folder above it that still exists
    Folder(String),
    Missing,
}

/// A path as Windows expects it: no surrounding quotes or spaces, no
/// `\\?\` prefix, backslashes only (Explorer misreads forward slashes).
pub fn clean_path(p: &str) -> String {
    let s = p.trim().trim_matches('"').trim();
    let s = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(s).to_string()
    };
    let mut s = s.replace('/', "\\");
    // "E:\dir\" -> "E:\dir" (but keep "E:\")
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

fn parent_of(p: &str) -> Option<String> {
    let i = p.rfind('\\')?;
    if i == 0 {
        return None;
    }
    // "E:\a.zip" -> "E:\"
    let par = if i == 2 && p.as_bytes().get(1) == Some(&b':') { &p[..3] } else { &p[..i] };
    if par == p || par.is_empty() || par == r"\\" { None } else { Some(par.to_string()) }
}

/// Decide what to open; `exists` / `is_dir` are the file system (tests pass fakes).
pub fn show_target(path: &str, exists: impl Fn(&str) -> bool, is_dir: impl Fn(&str) -> bool) -> ShowTarget {
    let p = clean_path(path);
    if p.is_empty() {
        return ShowTarget::Missing;
    }
    if exists(&p) {
        return ShowTarget::Select(p);
    }
    let mut cur = parent_of(&p);
    while let Some(d) = cur {
        if is_dir(&d) {
            return ShowTarget::Folder(d);
        }
        cur = parent_of(&d);
    }
    ShowTarget::Missing
}

/// Explorer's own syntax for the fallback: the switch outside the quotes,
/// the path inside (`/select,"E:\My files\a b.zip"`). Passed with raw_arg,
/// never through Command::arg, which would quote the whole thing.
pub fn explorer_select_arg(path: &str) -> String {
    format!("/select,\"{}\"", clean_path(path))
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "download".into())
}

pub const ZOOM_STEPS: &[f64] = &[0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0];

pub fn zoom_step(z: f64, up: bool) -> f64 {
    if up {
        ZOOM_STEPS.iter().copied().find(|s| *s > z + 0.001).unwrap_or(5.0)
    } else {
        ZOOM_STEPS.iter().rev().copied().find(|s| *s < z - 0.001).unwrap_or(0.25)
    }
}

impl App {
    // ------------------------------------------------------------ downloads

    /// Folder for a download that is not asked about.
    pub(crate) fn dl_folder(&self) -> String {
        let s = &self.settings;
        if s.download_remember && !s.download_last_dir.is_empty() && Path::new(&s.download_last_dir).is_dir() {
            return s.download_last_dir.clone();
        }
        self.dl_default_dir()
    }

    /// 0.4.8: "Open downloads folder": where the newest finished download
    /// that still exists was saved, else the folder new downloads go to.
    pub(crate) fn dl_folder_to_open(&self) -> String {
        for d in self.downloads.iter().rev() {
            if d.state != "done" {
                continue;
            }
            let p = clean_path(&d.path);
            if Path::new(&p).is_file() {
                if let Some(par) = Path::new(&p).parent() {
                    return par.to_string_lossy().to_string();
                }
            }
        }
        self.dl_folder()
    }

    pub(crate) fn dl_default_dir(&self) -> String {
        let d = &self.settings.download_dir;
        if !d.is_empty() && Path::new(d).is_dir() { d.clone() } else { roomy_default(0) }
    }

    /// The engine's own default folder follows Lemon's choice (used by the
    /// engine for anything Lemon does not place itself).
    pub(crate) fn dl_apply_folder(&self) {
        #[cfg(windows)]
        winx::set_download_folder(&self.ui, &self.dl_folder());
    }

    fn dl_taken(&self) -> Vec<String> {
        self.downloads.iter().filter(|d| matches!(d.state.as_str(), "progress" | "paused" | "asking")).map(|d| d.path.clone()).collect()
    }

    pub(crate) fn dl_save(&mut self) {
        // newest 300 are kept
        let n = self.downloads.len();
        if n > 300 {
            self.downloads.drain(0..n - 300);
        }
        let l = DlList { items: self.downloads.clone() };
        if let Ok(b) = serde_json::to_vec(&l) {
            let p = dl_file();
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    pub(crate) fn tabs_downloading(&self) -> Vec<u64> {
        self.downloads.iter().filter(|d| d.state == "progress" || d.state == "asking").map(|d| d.tab).collect()
    }

    /// 0.4.6: where a download goes (Save As dialog, default or last folder,
    /// or a roomier folder when the chosen one is short of space); None =
    /// the dialog was cancelled. Shared by engine downloads and streamed exports.
    #[cfg(windows)]
    pub(crate) fn dl_pick_path(&mut self, name: &str, total: i64) -> Option<String> {
        let taken = self.dl_taken();
        if self.settings.download_ask {
            self.push_downloads();
            let start = if self.settings.download_remember && Path::new(&self.settings.download_last_dir).is_dir() {
                self.settings.download_last_dir.clone()
            } else {
                self.dl_default_dir()
            };
            let suggest = file_name(&unique_path(&start, name, &taken));
            let picked = winx::save_dialog(&self.window, &start, &suggest);
            if let Some(p) = &picked {
                let dir = Path::new(p).parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                if !dir.is_empty() && dir != self.settings.download_last_dir {
                    self.patch_settings(&serde_json::json!({ "download_last_dir": dir }));
                }
            }
            picked
        } else {
            // 0.4.5: a folder without room for a file of known size
            // (plus 256 MB) gives way to the roomiest default, with a toast
            let mut dir = self.dl_folder();
            let need = if total > 0 { total as u64 } else { 0 };
            if free_at(&dir) < need.saturating_add(256 * 1_048_576) {
                let alt = roomy_default(need);
                if alt != dir && free_at(&alt) > free_at(&dir) {
                    let msg = if self.ui_fa() {
                        format!("جای کافی در {} نبود؛ فایل در {} ذخیره می‌شود", crate::storage::drive_of(Path::new(&dir)), alt)
                    } else {
                        format!("Not enough room on {}; saving to {}", crate::storage::drive_of(Path::new(&dir)), alt)
                    };
                    self.toast(&msg);
                    dir = alt;
                }
            }
            Some(unique_path(&dir, name, &taken))
        }
    }

    #[cfg(windows)]
    pub(crate) fn on_dl(&mut self, m: winx::DlMsg) {
        let now = crate::now_ms();
        // 0.4.6: the marker file a page "downloads" after Lemon streamed its export
        if m.kind == "start" && self.zs_claim(&m) {
            return;
        }
        match m.kind {
            "start" => {
                let name = file_name(&m.path);
                let mut d = Dl {
                    id: m.id,
                    name: name.clone(),
                    path: m.path.clone(),
                    url: if m.url.starts_with("data:") { "data:".into() } else { m.url.chars().take(2000).collect() },
                    mime: m.mime,
                    total: m.total,
                    state: "asking".into(),
                    started: now,
                    tab: m.tab,
                    last: (0, now),
                    ..Default::default()
                };
                self.downloads.push(d.clone());
                let path = self.dl_pick_path(&name, m.total);
                winx::finish_download(m.id, path.as_deref());
                match path {
                    Some(p) => {
                        d.name = file_name(&p);
                        d.path = p;
                        d.state = "progress".into();
                        crate::forensics::event("download", &format!("#{} saving as {} file", m.id, crate::forensics::file_kind(&d.name)));
                        self.toast(&format!("Downloading {}", d.name));
                    }
                    None => {
                        d.state = "cancelled".into();
                        d.ended = now;
                        crate::forensics::event("download", &format!("#{} cancelled in the Save As dialog", m.id));
                    }
                }
                if let Some(x) = self.downloads.iter_mut().find(|x| x.id == m.id) {
                    *x = d;
                }
                self.dl_save();
                self.push_downloads();
            }
            _ => {
                let Some(d) = self.downloads.iter_mut().find(|x| x.id == m.id) else { return };
                if d.state == "asking" {
                    // bytes arrive while the dialog is open; the state comes after the choice
                    d.got = m.got;
                    return;
                }
                let dt = now.saturating_sub(d.last.1);
                if dt >= 500 {
                    let inst = (m.got - d.last.0).max(0) as f64 * 1000.0 / dt as f64;
                    d.speed = if d.speed == 0.0 { inst } else { d.speed * 0.6 + inst * 0.4 };
                    d.last = (m.got, now);
                }
                d.got = m.got;
                if m.total > 0 {
                    d.total = m.total;
                }
                d.can_resume = m.can_resume;
                d.reason = m.reason;
                if !m.path.is_empty() {
                    d.path = m.path.clone();
                    d.name = file_name(&m.path);
                }
                let was = d.state.clone();
                d.state = m.state.to_string();
                let changed = was != d.state;
                if changed && matches!(m.state, "done" | "failed" | "cancelled") {
                    d.ended = now;
                    d.speed = 0.0;
                    let (name, mb, reason) = (d.name.clone(), d.got as f64 / 1_048_576.0, m.reason);
                    let kind = crate::forensics::file_kind(&name);
                    match m.state {
                        "done" => {
                            crate::forensics::event("download", &format!("#{} done {kind} {mb:.1} MB", m.id));
                            self.toast(&format!("Downloaded {name}"));
                        }
                        "failed" => {
                            let r = crate::forensics::interrupt_reason(reason);
                            crate::forensics::event("download", &format!("#{} interrupted {kind} after {mb:.1} MB: {r} ({reason})", m.id));
                            self.toast(&format!("Download failed: {}", r.to_lowercase().replace('_', " ")));
                        }
                        _ => crate::forensics::event("download", &format!("#{} cancelled after {mb:.1} MB", m.id)),
                    }
                }
                if changed {
                    self.dl_save();
                }
                self.push_downloads();
            }
        }
    }

    pub(crate) fn push_downloads(&self) {
        let list: Vec<serde_json::Value> = self
            .downloads
            .iter()
            .rev()
            .take(200)
            .map(|d| {
                serde_json::json!({
                    "id": d.id, "name": d.name, "path": d.path, "url": d.url, "total": d.total, "got": d.got,
                    "state": d.state, "reason": crate::forensics::interrupt_reason(d.reason), "can_resume": d.can_resume,
                    "started": d.started, "ended": d.ended, "speed": d.speed.round(),
                    "gone": d.state == "done" && !Path::new(&d.path).exists(),
                })
            })
            .collect();
        let v = serde_json::json!({ "items": list, "folder": self.dl_default_dir() });
        let _ = self.ui.evaluate_script(&format!("window.__downloads&&window.__downloads({v})"));
    }

    fn dl_act(&mut self, id: u64, act: &str) {
        if id >= crate::stream::ID_BASE && self.zs_act(id, act) {
            return;
        }
        let Some(i) = self.downloads.iter().position(|d| d.id == id) else { return };
        let d = self.downloads[i].clone();
        match act {
            "pause" | "resume" | "cancel" => {
                #[cfg(windows)]
                {
                    if !winx::download_live(id) {
                        self.toast("This download is no longer running");
                        return;
                    }
                    if winx::download_action(id, act) && act == "resume" {
                        self.downloads[i].state = "progress".into();
                        self.downloads[i].last = (d.got, crate::now_ms());
                    }
                }
            }
            "open" => {
                // 0.4.8: the real saved path; a missing file opens the
                // folder it was in, with a message
                #[cfg(windows)]
                {
                    let p = clean_path(&d.path);
                    if !Path::new(&p).is_file() || !winx::open_path(&p) {
                        let fa = self.ui_fa();
                        let shown = winx::show_in_folder(&p);
                        self.toast(match (fa, shown) {
                            (true, true) => "فایل جابه‌جا یا حذف شده؛ پوشه‌اش باز شد",
                            (true, false) => "فایل جابه‌جا یا حذف شده",
                            (false, true) => "The file was moved or deleted; opened its folder",
                            (false, false) => "The file was moved or deleted",
                        });
                    }
                }
            }
            "show" => {
                #[cfg(windows)]
                {
                    let p = clean_path(&d.path);
                    let gone = !Path::new(&p).exists();
                    let shown = winx::show_in_folder(&p);
                    crate::log(&format!("[download] show in folder: {}", if !shown { "no folder left" } else if gone { "file gone, opened its folder" } else { "selected the file" }));
                    if gone || !shown {
                        let fa = self.ui_fa();
                        self.toast(match (fa, shown) {
                            (true, true) => "فایل دیگر آنجا نیست؛ پوشه‌اش باز شد",
                            (true, false) => "پوشهٔ این فایل دیگر وجود ندارد",
                            (false, true) => "The file is no longer there; opened its folder",
                            (false, false) => "This file's folder no longer exists",
                        });
                    }
                }
            }
            "retry" => {
                if d.url.starts_with("http") {
                    let url = d.url.clone();
                    self.open_tab(url, false);
                } else {
                    self.toast("This download can't be started again; download it from its page");
                }
            }
            "copy" => {
                #[cfg(windows)]
                {
                    let ok = d.url.starts_with("http") && crate::win::set_clipboard(&d.url);
                    self.toast(if ok { "Link copied" } else { "No link to copy" });
                }
            }
            "remove" => {
                #[cfg(windows)]
                if matches!(d.state.as_str(), "progress" | "paused") {
                    winx::download_action(id, "cancel");
                }
                self.downloads.remove(i);
                self.dl_save();
            }
            _ => {}
        }
        self.push_downloads();
    }

    // ------------------------------------------------------------ zoom

    pub(crate) fn zoom_for(&self, url: &str) -> f64 {
        let site = blocker::site_key(url);
        self.settings.zoom_sites.get(&site).copied().unwrap_or(1.0)
    }

    /// A tab committed a page: give it its site's zoom.
    pub(crate) fn apply_site_zoom(&mut self, idx: usize) {
        let Some(t) = self.tabs.get(idx) else { return };
        if !t.url.starts_with("http") {
            return;
        }
        let site = blocker::site_key(&t.url);
        if self.zoom_site.get(&t.id) == Some(&site) {
            return;
        }
        self.zoom_site.insert(t.id, site);
        let z = self.zoom_for(&t.url);
        #[cfg(windows)]
        if let Some(v) = &t.view {
            if (crate::winx::zoom(v) - z).abs() > 0.001 {
                self.zoom_expect.insert(t.id, z);
                crate::winx::set_zoom(v, z);
            }
        }
    }

    /// The engine says a tab's zoom changed (Ctrl +/-, Ctrl+wheel, pinch or Lemon).
    pub(crate) fn on_zoom(&mut self, id: u64, z: f64) {
        if let Some(e) = self.zoom_expect.remove(&id) {
            if (e - z).abs() < 0.001 {
                return;
            }
        }
        let Some(i) = self.index_of(id) else { return };
        let url = self.tabs[i].url.clone();
        let site = blocker::site_key(&url);
        if site.is_empty() || !url.starts_with("http") {
            return;
        }
        let mut map = self.settings.zoom_sites.clone();
        if (z - 1.0).abs() < 0.001 {
            map.remove(&site);
        } else {
            map.insert(site.clone(), (z * 100.0).round() / 100.0);
        }
        if map != self.settings.zoom_sites {
            self.patch_settings(&serde_json::json!({ "zoom_sites": map }));
        }
        // other open tabs of the same site follow, like Chrome
        #[cfg(windows)]
        for t in &self.tabs {
            if t.id != id && blocker::site_key(&t.url) == site {
                if let Some(v) = &t.view {
                    self.zoom_expect.insert(t.id, z);
                    crate::winx::set_zoom(v, z);
                }
            }
        }
        self.push_state();
    }

    fn zoom_active(&mut self, how: &str) {
        let Some(t) = self.tabs.get(self.active) else { return };
        #[cfg(windows)]
        if let Some(v) = &t.view {
            let z = crate::winx::zoom(v);
            let n = match how {
                "in" => zoom_step(z, true),
                "out" => zoom_step(z, false),
                _ => 1.0,
            };
            crate::winx::set_zoom(v, n);
        }
        let _ = t;
    }

    // ------------------------------------------------------------ actions

    pub(crate) fn run_action_v43(&mut self, name: &str) {
        let active = self.tabs.get(self.active).and_then(|t| t.view.as_ref());
        match name {
            "downloads" => {
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script("window.__open('downloads')");
            }
            "clear_data" => {
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script("window.__open('settings','clear')");
            }
            "zoom_in" => self.zoom_active("in"),
            "zoom_out" => self.zoom_active("out"),
            "zoom_reset" => self.zoom_active("reset"),
            #[cfg(windows)]
            "find" => {
                if let Some(v) = active {
                    let _ = v.focus();
                    if !winx::find(v) {
                        self.toast("Click the page, then press Ctrl+F");
                    }
                }
            }
            #[cfg(windows)]
            "print" => {
                if let Some(v) = active {
                    if !winx::print(v) {
                        self.toast("Printing needs a newer WebView2 runtime");
                    }
                }
            }
            #[cfg(windows)]
            "save_page" => {
                if let Some(v) = active {
                    if !winx::save_as(v) {
                        self.toast("Save page needs a newer WebView2 runtime");
                    }
                }
            }
            #[cfg(windows)]
            "devtools" => {
                if !self.settings.devtools {
                    self.toast("Developer tools are off in Settings");
                } else if let Some(v) = active {
                    winx::open_devtools(v);
                }
            }
            "view_source" => {
                if let Some(t) = self.tabs.get(self.active) {
                    if t.url.starts_with("http") {
                        let u = format!("view-source:{}", t.url);
                        let at = self.active + 1;
                        self.open_at(u, at, true);
                    }
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ chrome commands

    pub(crate) fn on_ui_v43(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match cmd {
            "downloads" => self.push_downloads(),
            "dlAct" => {
                let a = s("act");
                self.dl_act(v["id"].as_u64().unwrap_or(0), &a);
            }
            "dlClear" => {
                self.downloads.retain(|d| matches!(d.state.as_str(), "progress" | "paused" | "asking"));
                self.dl_save();
                self.push_downloads();
            }
            "dlOpenFolder" => {
                // 0.4.8: the folder the newest finished download is really in
                // (a Save As folder, the last folder, a roomier drive), else
                // the folder new downloads go to. 0.4.7 always opened the
                // default folder, which for a profile with no folder set is
                // Windows' Downloads on C:, and passed it through Command::arg.
                let dir = self.dl_folder_to_open();
                #[cfg(windows)]
                if !winx::open_folder(&dir) {
                    self.toast(if self.ui_fa() { "پوشهٔ دانلود پیدا نشد" } else { "The download folder was not found" });
                }
                #[cfg(not(windows))]
                let _ = dir;
            }
            #[cfg(windows)]
            "dlEngine" => winx::open_engine_downloads(&self.ui),
            #[cfg(windows)]
            "dlPickDir" => {
                let start = self.dl_default_dir();
                let title = if self.ui_fa() { "پوشهٔ دانلود" } else { "Download folder" };
                if let Some(dir) = winx::pick_folder(&self.window, &start, title) {
                    self.patch_settings(&serde_json::json!({ "download_dir": dir }));
                    self.dl_apply_folder();
                    self.push_state();
                    self.push_downloads();
                }
            }
            "dlResetDir" => {
                self.patch_settings(&serde_json::json!({ "download_dir": "", "download_last_dir": "" }));
                self.dl_apply_folder();
                self.push_state();
                self.push_downloads();
            }
            "zoom" => {
                let a = s("how");
                self.zoom_active(&a);
            }
            "moveTab" => {
                let (Some(from), Some(to)) = (v["id"].as_u64().and_then(|id| self.index_of(id)), v["to"].as_u64()) else { return true };
                let pinned_n = self.tabs.iter().filter(|t| t.pinned).count();
                let to = to as usize;
                let to = if self.tabs[from].pinned { to.min(pinned_n.saturating_sub(1)) } else { to.max(pinned_n).min(self.tabs.len() - 1) };
                self.move_tab(from, to);
            }
            "reopenClosed" => {
                let i = v["i"].as_u64().unwrap_or(u64::MAX) as usize;
                if i < self.closed.len() {
                    let e = self.closed.remove(i);
                    self.closed.push(e);
                    self.reopen_closed();
                }
            }
            #[cfg(windows)]
            "perms" => winx::list_permissions(&self.ui, self.proxy.clone()),
            #[cfg(windows)]
            "permSet" => {
                let origin = s("origin");
                winx::set_permission(&self.ui, &origin, v["kind"].as_i64().unwrap_or(0) as i32, v["state"].as_i64().unwrap_or(0) as i32, self.proxy.clone());
            }
            "clearData" => {
                let what: Vec<String> = v["what"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                let secs = v["range"].as_u64().unwrap_or(0);
                let now = store::now();
                let from = if secs == 0 { 0 } else { now.saturating_sub(secs) };
                if what.iter().any(|w| w == "history") {
                    self.history.clear_since(from);
                    self.history.save();
                    self.closed.clear();
                }
                if what.iter().any(|w| w == "downloads") {
                    let from_ms = from * 1000;
                    self.downloads.retain(|d| matches!(d.state.as_str(), "progress" | "paused" | "asking") || d.started < from_ms);
                    self.dl_save();
                    self.push_downloads();
                }
                #[cfg(windows)]
                {
                    let ok = winx::clear_data(&self.ui, &what, from as f64, (now + 60) as f64, self.proxy.clone());
                    if !ok {
                        self.toast("Lemon's history was cleared; this WebView2 runtime can't clear site data");
                    }
                }
                crate::forensics::event("privacy", &format!("cleared {} for {}", what.join("+"), if secs == 0 { "all time".to_string() } else { format!("the last {} h", secs / 3600) }));
                self.push_state();
            }
            #[cfg(windows)]
            "defaultBrowser" => {
                let ok = winx::register_browser();
                winx::open_default_apps();
                self.toast(if ok {
                    "Lemon is registered. In Default apps pick Lemon as the web browser"
                } else {
                    "Could not register Lemon; try the installer version"
                });
            }
            _ => return false,
        }
        true
    }

    /// Settings that act on the engine at once.
    pub(crate) fn after_settings_v43(&mut self, prev: &settings::Settings) {
        let n = self.settings.clone();
        #[cfg(windows)]
        {
            if n.devtools != prev.devtools {
                for t in &self.tabs {
                    if let Some(v) = &t.view {
                        winx::set_devtools(v, n.devtools);
                    }
                }
            }
            if n.password_autosave != prev.password_autosave || n.autofill != prev.autofill {
                winx::set_autofill(&self.ui, n.password_autosave, n.autofill);
            }
            if n.lang != prev.lang {
                winx::set_fa(self.ui_fa());
            }
        }
        if n.download_dir != prev.download_dir || n.download_remember != prev.download_remember || n.download_last_dir != prev.download_last_dir {
            self.dl_apply_folder();
        }
    }

    pub(crate) fn ui_fa(&self) -> bool {
        match self.settings.lang.as_str() {
            "fa" => true,
            "en" => false,
            #[cfg(windows)]
            _ => winx::system_lang_fa(),
            #[cfg(not(windows))]
            _ => false,
        }
    }

    /// A link or file from another app (Lemon as the default browser).
    pub(crate) fn open_external(&mut self, url: String) {
        if self.locked {
            if let Some(p) = self.pending.as_mut() {
                p.tabs.push(settings::SavedTab { url, ..Default::default() });
                p.active = p.tabs.len() - 1;
            }
        } else {
            self.open_tab(url, true);
        }
        self.window.set_minimized(false);
        self.window.set_visible(true);
        self.window.set_focus();
    }
}

/// argv entries that are a page to open: an address or a file
pub fn external_arg(argv: &[String]) -> Option<String> {
    let mut skip = false;
    for a in argv.iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        if a.starts_with("--") {
            skip = matches!(a.as_str(), "--profile" | "--new-window" | "--unlock");
            continue;
        }
        let low = a.to_ascii_lowercase();
        if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("file:") {
            return Some(a.clone());
        }
        let p = Path::new(a);
        if p.is_file() {
            let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let s = abs.to_string_lossy().replace('\\', "/");
            let s = s.trim_start_matches("//?/");
            return Some(format!("file:///{}", s.replace(' ', "%20").replace('#', "%23")));
        }
    }
    None
}

fn inbox() -> PathBuf {
    let d = settings::data_dir().join("inbox");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Another Lemon was started with a link: hand it to the running one.
pub fn send_to_running(url: &str) -> bool {
    let p = inbox().join(format!("{}.url", store::random_hex(6)));
    std::fs::write(&p, url).is_ok()
}

/// The running Lemon looks for handed-over links (a file check every 400 ms).
pub fn watch_inbox(proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    let dir = inbox();
    // links left from a crash are dropped
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::thread::Builder::new().name("lemon-inbox".into()).spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(400));
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "url") {
                let url = std::fs::read_to_string(&p).unwrap_or_default();
                let _ = std::fs::remove_file(&p);
                let url = url.trim().to_string();
                if !url.is_empty() && proxy.send_event(UserEvent::OpenExternal(url)).is_err() {
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zoom_steps() {
        assert_eq!(zoom_step(1.0, true), 1.1);
        assert_eq!(zoom_step(1.0, false), 0.9);
        assert_eq!(zoom_step(5.0, true), 5.0);
    }
    #[test]
    fn unique() {
        let d = std::env::temp_dir().join("lemon-uq");
        let _ = std::fs::create_dir_all(&d);
        let ds = d.to_string_lossy().to_string();
        std::fs::write(d.join("a.zip"), b"x").unwrap();
        let p = unique_path(&ds, "a.zip", &[]);
        assert!(p.ends_with("a (1).zip"), "{p}");
        let p2 = unique_path(&ds, "a.zip", &[p.clone()]);
        assert!(p2.ends_with("a (2).zip"), "{p2}");
    }
    #[test]
    fn show_in_folder_target() {
        // 0.4.8: the folder bug: real final paths of every kind, missing files
        let files = ["E:\\My Downloads\\copy of app (1).zip", "D:\\دانلود\\خروجی, نهایی.zip", "\\\\nas\\share\\a.zip"];
        let dirs = ["E:\\My Downloads", "E:\\", "D:\\دانلود", "\\\\nas\\share", "F:\\keep"];
        let ex = |p: &str| files.contains(&p) || dirs.contains(&p);
        let isd = |p: &str| dirs.contains(&p);
        // spaces, a renamed duplicate, Persian + comma, UNC: selected as they are
        assert_eq!(show_target("E:\\My Downloads\\copy of app (1).zip", ex, isd), ShowTarget::Select(files[0].into()));
        assert_eq!(show_target("D:\\دانلود\\خروجی, نهایی.zip", ex, isd), ShowTarget::Select(files[1].into()));
        // forward slashes, quotes and the \\?\ prefix are cleaned first
        assert_eq!(show_target("\"E:/My Downloads/copy of app (1).zip\"", ex, isd), ShowTarget::Select(files[0].into()));
        assert_eq!(show_target("\\\\?\\E:\\My Downloads\\copy of app (1).zip", ex, isd), ShowTarget::Select(files[0].into()));
        assert_eq!(show_target("\\\\?\\UNC\\nas\\share\\a.zip", ex, isd), ShowTarget::Select(files[2].into()));
        // moved or deleted: the folder it was in, or the nearest one left
        assert_eq!(show_target("E:\\My Downloads\\gone.zip", ex, isd), ShowTarget::Folder("E:\\My Downloads".into()));
        assert_eq!(show_target("F:\\keep\\sub\\deeper\\x.zip", ex, isd), ShowTarget::Folder("F:\\keep".into()));
        assert_eq!(show_target("E:\\Old folder\\x.zip", ex, isd), ShowTarget::Folder("E:\\".into()));
        assert_eq!(show_target("Z:\\nothing\\x.zip", ex, isd), ShowTarget::Missing);
        assert_eq!(show_target("", ex, isd), ShowTarget::Missing);
        // never the whole "/select,<path>" in quotes (what Command::arg made
        // of a path with a space, which Explorer answered with Documents)
        assert_eq!(explorer_select_arg("E:/My Downloads/a b.zip"), "/select,\"E:\\My Downloads\\a b.zip\"");
        assert_eq!(clean_path("E:\\dir\\"), "E:\\dir");
        assert_eq!(clean_path("E:\\"), "E:\\");
    }
    #[test]
    fn args() {
        let a = vec!["lemon".to_string(), "--profile".into(), "x".into(), "https://a.com/".into()];
        assert_eq!(external_arg(&a).as_deref(), Some("https://a.com/"));
        let b = vec!["lemon".to_string(), "--new-window".into(), "https://b.com".into()];
        assert_eq!(external_arg(&b), None);
    }
}

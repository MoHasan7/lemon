//! 0.4.8: tab search across this profile's windows. Each window (its own
//! process) keeps a small list of its tabs (title, address, last time in
//! front, #tags; no icons) in `<profile>\windows\<pid>.json`, rewritten at
//! most every 1.5 s and only when it changed. Tab search reads the other
//! windows' lists only when "All windows" is picked. Choosing a tab of
//! another window writes `<pid>.focus` and brings that window to the front;
//! it selects the tab when it gets the focus. Nothing runs while no other
//! window exists, and nothing polls.

use crate::{store, App};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct WinTab {
    pub id: u64,
    pub title: String,
    pub url: String,
    pub seen: u64,
    pub tags: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct WinTabs {
    pub pid: u32,
    pub profile: String,
    pub tabs: Vec<WinTab>,
}

fn sig_of(tabs: &[WinTab]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for t in tabs {
        t.id.hash(&mut h);
        t.title.hash(&mut h);
        t.url.hash(&mut h);
        (t.seen / 10_000).hash(&mut h);
        t.tags.hash(&mut h);
    }
    h.finish().max(1)
}

/// The other open windows' lists (dead windows' files are removed).
pub fn read_others() -> Vec<WinTabs> {
    let me = std::process::id();
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(store::windows_dir()) else { return out };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(pid) = name.strip_suffix(".json").and_then(|p| p.parse::<u32>().ok()) else { continue };
        if pid == me {
            continue;
        }
        if !store::pid_alive(pid) {
            let _ = std::fs::remove_file(e.path());
            continue;
        }
        if let Some(w) = std::fs::read(e.path()).ok().and_then(|b| serde_json::from_slice::<WinTabs>(&b).ok()) {
            out.push(WinTabs { pid, ..w });
        }
    }
    out
}

impl App {
    /// Called (debounced) after the tab list changed.
    pub(crate) fn wintabs_write(&mut self) {
        self.wintabs_due.set(false);
        if self.closing || self.locked || self.picking {
            return;
        }
        let now = crate::now_ms();
        let tabs: Vec<WinTab> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.url.is_empty())
            .map(|(i, t)| WinTab {
                id: t.id,
                title: t.title.chars().take(200).collect(),
                url: t.url.chars().take(2000).collect(),
                seen: if i == self.active { now } else { t.seen },
                tags: t.tags.clone(),
            })
            .collect();
        let sig = sig_of(&tabs);
        if sig == self.wintabs_sig {
            return;
        }
        self.wintabs_sig = sig;
        let w = WinTabs { pid: std::process::id(), profile: self.profile.id.clone(), tabs };
        if let Ok(b) = serde_json::to_vec(&w) {
            let p = store::windows_dir().join(format!("{}.json", std::process::id()));
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    /// push_state calls this: a write 1.5 s later, at most one waiting.
    pub(crate) fn wintabs_soon(&self) {
        if !self.wintabs_due.replace(true) {
            self.later("wintabs", 1500);
        }
    }

    /// The window got the focus: another window may have asked for one of its tabs.
    pub(crate) fn wintabs_focus_check(&mut self) {
        let f = store::windows_dir().join(format!("{}.focus", std::process::id()));
        let Ok(text) = std::fs::read_to_string(&f) else { return };
        let _ = std::fs::remove_file(&f);
        if let Some(i) = text.trim().parse::<u64>().ok().and_then(|id| self.index_of(id)) {
            self.select(i);
            self.push_state();
        }
    }

    pub(crate) fn on_ui_wintabs(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        match cmd {
            "tsOthers" => {
                let list = read_others();
                let v = serde_json::to_value(&list).unwrap_or_default();
                let _ = self.ui.evaluate_script(&format!("window.__tsOthers&&window.__tsOthers({v})"));
            }
            "tsFocusOther" => {
                let (Some(pid), Some(id)) = (v["pid"].as_u64(), v["id"].as_u64()) else { return true };
                let pid = pid as u32;
                if pid == std::process::id() || !store::pid_alive(pid) {
                    return true;
                }
                let _ = std::fs::write(store::windows_dir().join(format!("{pid}.focus")), id.to_string());
                #[cfg(windows)]
                bring_to_front(pid);
            }
            _ => return false,
        }
        true
    }
}

/// Show and focus the visible top-level window of another Lemon process.
#[cfg(windows)]
fn bring_to_front(pid: u32) {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    struct Find {
        pid: u32,
        hwnd: HWND,
    }
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> windows_core::BOOL {
        unsafe {
            let f = &mut *(l.0 as *mut Find);
            let mut p = 0u32;
            GetWindowThreadProcessId(h, Some(&mut p));
            let owner = GetWindow(h, GW_OWNER).unwrap_or_default();
            if p == f.pid && IsWindowVisible(h).as_bool() && owner.0.is_null() {
                f.hwnd = h;
                return false.into();
            }
            true.into()
        }
    }
    unsafe {
        let mut f = Find { pid, hwnd: HWND::default() };
        let _ = EnumWindows(Some(cb), LPARAM(&mut f as *mut Find as isize));
        if f.hwnd.0.is_null() {
            return;
        }
        let _ = AllowSetForegroundWindow(pid);
        if IsIconic(f.hwnd).as_bool() {
            let _ = ShowWindow(f.hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(f.hwnd);
    }
}

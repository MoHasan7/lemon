//! 0.4.7: Settings as a tab (lemon://settings), like modern Chrome and Edge.
//!
//! A Settings tab is an ordinary entry in the tab strip with no engine view
//! of its own: while it is the active tab the chrome page (already loaded,
//! already holding the settings panel) draws the panel in the page area
//! below the toolbar. So opening it creates no WebView and no renderer,
//! nothing exists for it at start, a closed one frees nothing because it
//! never held anything, and tab sleeping / discarding never sees it (it has
//! no view to freeze). One per window: opening it again focuses it.
//!
//! Deep links: lemon://settings/<section> (downloads, storage, permissions,
//! clear, language, shortcuts, profiles…), also typed in the address bar.

use crate::{log, App};

pub const SCHEME: &str = "lemon://";

pub fn is_internal(url: &str) -> bool {
    url.len() >= SCHEME.len() && url[..SCHEME.len()].eq_ignore_ascii_case(SCHEME)
}

/// Sections a deep link may name (the UI maps them to its cards).
pub const SECTIONS: &[&str] = &[
    "look", "language", "tabs", "shortcuts", "proxy", "sleeping", "downloads", "storage", "privacy", "search",
    "permissions", "clear", "default-browser", "engine", "diagnostics", "about", "profiles",
];

/// Older section names used inside the UI before 0.4.7.
fn alias(s: &str) -> &str {
    match s {
        "dl" => "downloads",
        "perm" | "content" | "site-permissions" | "sitesettings" => "permissions",
        "lang" | "languages" => "language",
        "keys" | "hotkeys" | "keyboard" => "shortcuts",
        "clearbrowserdata" | "clear-data" | "privacy-clear" => "clear",
        "defaultbrowser" | "default" => "default-browser",
        "system" | "performance" => "engine",
        "help" => "about",
        "people" | "profile" => "profiles",
        "appearance" => "look",
        other => other,
    }
}

/// lemon://settings[/section]; anything unknown opens the top of Settings.
/// chrome://settings and edge://settings habits work too.
pub fn canonical(input: &str) -> String {
    let low = input.trim().to_ascii_lowercase();
    let rest = low
        .strip_prefix("lemon://")
        .or_else(|| low.strip_prefix("chrome://"))
        .or_else(|| low.strip_prefix("edge://"))
        .unwrap_or("");
    let mut parts = rest.split(|c| c == '/' || c == '?' || c == '#').filter(|p| !p.is_empty());
    let _page = parts.next(); // only "settings" exists
    match parts.next().map(alias) {
        Some(sec) if SECTIONS.contains(&sec) => format!("lemon://settings/{sec}"),
        _ => "lemon://settings".into(),
    }
}

impl App {
    pub fn settings_tab_index(&self) -> Option<usize> {
        self.tabs.iter().position(|t| is_internal(&t.url))
    }

    /// Open Settings as a tab, or focus the open one (at `section`).
    pub fn open_settings_tab(&mut self, section: &str) {
        let t0 = std::time::Instant::now();
        let url = canonical(&format!("lemon://settings/{section}"));
        let existed = self.settings_tab_index().is_some();
        self.open_tab(url, true);
        // the UI reports how long the panel took to draw ("settingsOpened")
        self.settab_t0 = Some((t0, existed));
    }

    /// The address bar asked for lemon://…: focus the Settings tab, or turn
    /// the current tab into it (its page view is closed, like Chrome
    /// navigating a tab to chrome://settings).
    pub fn navigate_internal(&mut self, url: &str) {
        let url = canonical(url);
        if let Some(i) = self.settings_tab_index() {
            self.tabs[i].url = url.clone();
            *self.tabs[i].page_url.borrow_mut() = url;
            self.select(i);
            return;
        }
        let idx = self.active;
        let Some(t) = self.tabs.get_mut(idx) else { return };
        t.url = url.clone();
        *t.page_url.borrow_mut() = url;
        t.title.clear();
        t.favicon.clear();
        t.loading = false;
        t.frozen = false;
        t.low = false;
        t.view = None; // frees that page's renderer
        if self.split.is_some() {
            self.split = None;
        }
        self.settab_t0 = Some((std::time::Instant::now(), false));
        self.layout();
        self.dirty = true;
        self.push_state();
    }

    pub fn on_ui_settab(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        match cmd {
            "settingsTab" => {
                let sec = v["sec"].as_str().unwrap_or("").to_string();
                self.open_settings_tab(&sec);
            }
            // the settings panel drew: one log line, section name only
            "settingsOpened" => {
                let mode = if v["mode"].as_str() == Some("tab") { "tab" } else { "full window" };
                let ui_ms = v["ms"].as_f64().unwrap_or(0.0);
                let sec = alias(v["sec"].as_str().unwrap_or(""));
                let sec = if SECTIONS.contains(&sec) { sec } else { "" };
                let host = match self.settab_t0.take() {
                    Some((t, existed)) => format!(
                        ", host {} ms{}",
                        t.elapsed().as_millis(),
                        if existed { ", focused the open tab" } else { "" }
                    ),
                    None => String::new(),
                };
                log(&format!(
                    "[settings] opened as {mode} in {ui_ms:.0} ms{host}{}{}",
                    if sec.is_empty() { "" } else { ", section " },
                    sec
                ));
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_links() {
        assert_eq!(canonical("lemon://settings"), "lemon://settings");
        assert_eq!(canonical("LEMON://Settings/Downloads"), "lemon://settings/downloads");
        assert_eq!(canonical("lemon://settings/dl"), "lemon://settings/downloads");
        assert_eq!(canonical("chrome://settings/content"), "lemon://settings/permissions");
        assert_eq!(canonical("edge://settings/clearBrowserData"), "lemon://settings/clear");
        assert_eq!(canonical("lemon://settings/../../x"), "lemon://settings");
        assert_eq!(canonical("lemon://whatever"), "lemon://settings");
        assert!(is_internal("Lemon://settings"));
        assert!(!is_internal("https://lemon.example"));
    }
}

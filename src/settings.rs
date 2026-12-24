//! Settings and session, saved as JSON in %LOCALAPPDATA%\Lemon.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const UNBREAK: &str =
    "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/unbreak.txt";
const QUICK_FIXES: &str =
    "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    // ---- look (applied live) ----
    /// mojito | mojito-light | noir | glass-dark | glass-light | royal | custom
    pub theme: String,
    /// accent colour, e.g. "#C7F24E"
    pub accent: String,
    /// corner radius in px
    pub radius: u32,
    /// 0..100, how much the window material shows through the toolbar
    pub glass: u32,
    pub compact: bool,
    /// horizontal | vertical
    pub tab_layout: String,

    // ---- tab sleeping (applied live) ----
    /// hidden tab -> frozen (timers stop, memory trimmed) after this many seconds
    pub sleep_after_secs: u64,
    /// hidden tab -> discarded (renderer destroyed, only URL kept) after this many seconds
    pub discard_after_secs: u64,
    /// at most this many hidden tabs keep a live renderer; older ones are discarded first
    pub max_live_background: usize,
    /// never discard pinned tabs (they are still frozen)
    pub keep_pinned_alive: bool,

    // ---- engine (needs restart) ----
    /// tabs of the same site share one renderer process
    pub process_per_site: bool,
    /// V8 lite mode: less memory for JavaScript, slower heavy pages
    pub lite_js: bool,
    pub disable_gpu: bool,
    /// Chromium's low-end-device mode and fewer renderer processes
    pub low_memory: bool,

    // ---- content ----
    pub adblock: bool,
    pub cosmetic_filtering: bool,
    /// sites where the ad blocker is off ("as.com")
    pub adblock_allow: Vec<String>,
    pub search_url: String,
    pub home_url: String,
    pub filter_lists: Vec<String>,

    // ---- network ----
    pub proxy: crate::proxy::ProxyConfig,

    // ---- downloads ----
    /// hand downloads to Internet Download Manager when it is installed
    pub idm: bool,

    // ---- monitor ----
    pub telemetry: bool,
    /// seconds between samples
    pub telemetry_every: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "mojito".into(),
            accent: "#C7F24E".into(),
            radius: 14,
            glass: 70,
            compact: false,
            tab_layout: "horizontal".into(),
            sleep_after_secs: 30,
            discard_after_secs: 300,
            max_live_background: 3,
            keep_pinned_alive: true,
            process_per_site: true,
            lite_js: false,
            disable_gpu: false,
            low_memory: true,
            adblock: true,
            cosmetic_filtering: true,
            search_url: "https://duckduckgo.com/?q=%s".into(),
            home_url: "https://duckduckgo.com/".into(),
            adblock_allow: vec![],
            filter_lists: vec![
                "https://easylist.to/easylist/easylist.txt".into(),
                "https://easylist.to/easylist/easyprivacy.txt".into(),
                "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt"
                    .into(),
                "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt"
                    .into(),
                UNBREAK.into(),
                QUICK_FIXES.into(),
            ],
            proxy: crate::proxy::ProxyConfig::default(),
            idm: true,
            telemetry: true,
            telemetry_every: 30,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}

pub fn data_dir() -> PathBuf {
    let dir = dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Lemon");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn load<T: for<'de> Deserialize<'de> + Default>(name: &str) -> T {
    std::fs::read(data_dir().join(name))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save<T: Serialize>(name: &str, value: &T) {
    if let Ok(bytes) = serde_json::to_vec_pretty(value) {
        // write to a temp file first so a crash never leaves a half-written file
        let path = data_dir().join(name);
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// (search url prefix, start page) for the engines offered in Settings
pub const ENGINE_HOMES: &[(&str, &str)] = &[
    ("https://duckduckgo.com/", "https://duckduckgo.com/"),
    ("https://www.google.com/", "https://www.google.com/"),
    ("https://search.brave.com/", "https://search.brave.com/"),
    ("https://www.bing.com/", "https://www.bing.com/"),
];

pub fn engine_home(search_url: &str) -> Option<&'static str> {
    ENGINE_HOMES.iter().find(|(p, _)| search_url.starts_with(p)).map(|(_, h)| *h)
}

pub fn engine_name(search_url: &str) -> &'static str {
    if search_url.contains("google.") {
        "Google"
    } else if search_url.contains("bing.") {
        "Bing"
    } else if search_url.contains("brave.") {
        "Brave Search"
    } else if search_url.contains("duckduckgo.") {
        "DuckDuckGo"
    } else {
        "Custom"
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Self = load("settings.json");
        // 0.2.4 and older kept DuckDuckGo as the start page whatever the engine
        if s.home_url == "https://duckduckgo.com/" {
            if let Some(h) = engine_home(&s.search_url) {
                s.home_url = h.into();
            }
        }
        // lists that fix sites broken by blocking (added in 0.2.4)
        for l in [UNBREAK, QUICK_FIXES] {
            if !s.filter_lists.iter().any(|x| x == l) {
                s.filter_lists.push(l.into());
            }
        }
        s
    }
    pub fn save(&self) {
        save("settings.json", self)
    }
    /// Extra Chromium switches for the shared WebView2 environment.
    pub fn browser_args(&self, bridge_port: u16) -> String {
        // wry's default list also disables SmartScreen; we keep SmartScreen ON
        // (phishing / malware protection), so only the two UI features are off.
        let mut args = vec!["--disable-features=msWebOOUI,msPdfOOUI".to_string()];
        // every connection goes through Lemon's local bridge (see proxy.rs),
        // which applies the user's proxy and bypass list and can switch
        // them without restarting the engine
        args.push(format!("--proxy-server=socks5://127.0.0.1:{bridge_port}"));
        if self.process_per_site {
            args.push("--process-per-site".into());
        }
        if self.lite_js {
            args.push("--js-flags=--lite-mode".into());
        }
        if self.disable_gpu {
            args.push("--disable-gpu".into());
        }
        if self.low_memory {
            args.push("--enable-low-end-device-mode".into());
            args.push("--renderer-process-limit=4".into());
        }
        args.join(" ")
    }
}

impl Session {
    pub fn load() -> Self {
        load("session.json")
    }
    pub fn save(&self) {
        save("session.json", self)
    }
}

//! Settings and session, saved as JSON in Lemon's data folder (see storage.rs:
//! next to lemon.exe for the portable copy, %LOCALAPPDATA%\Lemon installed).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const UNBREAK: &str =
    "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/unbreak.txt";
const QUICK_FIXES: &str =
    "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt";

/// Lists added in 0.3.0. uBlock's "Ads" list is split over filters.txt and
/// one file per year; most pop-under fixes for video sites live in the yearly
/// files. AdGuard Popups covers fake "notification" ads.
const UBO: &str = "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/";
const LISTS_V3: &[&str] = &[
    "filters-2020.txt",
    "filters-2021.txt",
    "filters-2022.txt",
    "filters-2023.txt",
    "filters-2024.txt",
    "filters-2025.txt",
    "filters-2026.txt",
    "badware.txt",
    "resource-abuse.txt",
    "https://filters.adtidy.org/extension/ublock/filters/19.txt",
];
/// Added in 0.3.1: AdGuard Base in uBlock syntax. It carries the site rules
/// for many video hosts and their players (DoodStream mirrors and others)
/// that uBlock's own lists leave to it.
const LISTS_V4: &[&str] = &["https://filters.adtidy.org/extension/ublock/filters/2_without_easylist.txt"];
fn list_url(l: &str) -> String {
    if l.starts_with("https://") { l.to_string() } else { format!("{UBO}{l}") }
}
fn zero() -> u32 {
    0
}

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
    /// a video's full-screen button fills the whole screen (off: only the
    /// window, like Firefox's full-screen-api.ignore-widgets)
    #[serde(default = "yes")]
    pub video_full_screen: bool,
    /// horizontal | vertical
    pub tab_layout: String,

    // ---- tab sleeping (applied live) ----
    /// hidden tab -> frozen (timers stop, memory trimmed) after this many seconds
    pub sleep_after_secs: u64,
    /// hidden tab -> discarded (renderer destroyed, only URL kept) after this many seconds
    pub discard_after_secs: u64,
    /// at most this many hidden tabs keep a live renderer; older ones are discarded first
    pub max_live_background: usize,
    /// pinned tabs are never frozen or discarded (chat, music); 0.4.0 still froze them
    pub keep_pinned_alive: bool,
    /// hidden tab -> memory target Low after this many seconds (0.4.1). It
    /// comes before freezing, so the renderer is still running to trim.
    #[serde(default = "low_after")]
    pub low_after_secs: u64,

    // ---- engine (needs restart) ----
    /// tabs of the same site share one renderer process
    pub process_per_site: bool,
    /// V8 lite mode: less memory for JavaScript, slower heavy pages
    pub lite_js: bool,
    pub disable_gpu: bool,
    /// low memory: no back-forward cache, no spare renderer (0.4.3: no V8 flags)
    pub low_memory: bool,

    // ---- content ----
    pub adblock: bool,
    pub cosmetic_filtering: bool,
    /// sites where the ad blocker is off ("as.com")
    pub adblock_allow: Vec<String>,
    pub search_url: String,
    pub home_url: String,
    pub filter_lists: Vec<String>,
    /// which built-in list set this file has seen (3 = 0.3.0)
    #[serde(default = "zero")]
    pub lists_rev: u32,
    /// stop pop-ups, pop-unders and click-jacking links
    pub block_popups: bool,
    /// sites allowed to open pop-ups
    pub popup_allow: Vec<String>,
    /// hidden by the element picker: "site##css selector"
    pub custom_hide: Vec<String>,
    /// blocked from the picker: "site|domain" (site "*" = everywhere)
    pub custom_block: Vec<String>,
    /// ad sources Lemon learned from blocked pop-ups: "site|exact.host"
    pub auto_block: Vec<String>,

    // ---- tabs ----
    /// tabs opened from links (middle click, Ctrl+click, "Open link in new
    /// tab") come to the front instead of opening in the background
    pub switch_to_new_tabs: bool,
    pub show_bookmarks_bar: bool,

    // ---- network ----
    pub proxy: crate::proxy::ProxyConfig,

    // ---- downloads ----
    /// hand downloads to Internet Download Manager when it is installed
    pub idm: bool,

    // ---- monitor ----
    pub telemetry: bool,
    /// seconds between samples
    pub telemetry_every: u64,

    // ---- 0.4.0
    /// the user's own shortcuts: action id -> binding ("" = none); actions
    /// not listed use their default (see keys.rs)
    pub hotkeys: std::collections::BTreeMap<String, String>,
    /// look for a new Lemon on GitHub at start, at most once a day
    pub auto_update: bool,

    // ---- 0.4.2
    /// Windows 11: Mica off (solid chrome) while on battery or battery saver
    #[serde(default = "yes")]
    pub glass_auto: bool,
    /// put page titles in the performance report (off: hosts only)
    pub report_titles: bool,

    // ---- 0.4.3
    /// which defaults this file has seen (5 = 0.4.3: process_per_site off)
    #[serde(default = "zero")]
    pub defaults_rev: u32,
    /// downloads: default folder ("" = the Windows Downloads folder)
    pub download_dir: String,
    /// show a Save As dialog for every download
    pub download_ask: bool,
    /// start from (or, when not asking, save to) the last folder chosen
    pub download_remember: bool,
    /// the last folder a download was saved to
    pub download_last_dir: String,
    /// "auto" (Windows display language) | "en" | "fa"
    pub lang: String,
    /// "restore" (continue where you left off) | "home"
    pub startup: String,
    /// page zoom per site: site -> factor (1.0 is not stored)
    pub zoom_sites: std::collections::BTreeMap<String, f64>,
    /// F12 / Ctrl+Shift+I and "Inspect" in the page menu
    #[serde(default = "yes")]
    pub devtools: bool,
    /// offer to save passwords (the engine's own password manager)
    #[serde(default = "yes")]
    pub password_autosave: bool,
    /// fill addresses and forms the engine remembered
    #[serde(default = "yes")]
    pub autofill: bool,
    /// "auto" | "high": high asks Chromium for the discrete GPU
    /// (--force_high_performance_gpu); needs a restart
    pub gpu_pref: String,

    // ---- 0.4.4
    /// the engine's disk cache limit in MB (--disk-cache-size); 0 = engine default
    #[serde(default = "cache_default")]
    pub cache_mb: u32,

    // ---- 0.4.5
    /// lean mode when Windows' commit (RAM + page file) is short: background
    /// tabs discarded early (lean.rs) and, if short when the engine starts
    /// or after an out-of-memory engine exit, no spare renderer and no
    /// back-forward cache
    #[serde(default = "yes")]
    pub lean_auto: bool,
    /// blobs a page makes of at least this many MB are written by the page
    /// straight into the engine's blob_storage folder (inside Lemon's data
    /// folder) instead of being held in the engine's browser process memory
    /// (Chromium switch --blob-transport-by-file-trigger); 0 = engine default
    #[serde(default = "blob_disk_default")]
    pub blob_disk_mb: u32,

    // ---- 0.4.6
    /// experimental: a zip a page builds with JSZip (AI Studio's "Download
    /// app") goes to disk piece by piece instead of being built whole in the
    /// page's memory (stream.rs / stream.js), on the sites below
    #[serde(default = "yes")]
    pub stream_exports: bool,
    /// ... on every site (off: only stream_sites)
    pub stream_all: bool,
    /// sites (host, subdomains included) where exports are streamed
    #[serde(default = "stream_sites_default")]
    pub stream_sites: Vec<String>,
    /// only zips whose files add up to at least this many MB
    #[serde(default = "stream_min_default")]
    pub stream_min_mb: u32,
    // ---- 0.4.7
    /// where Settings opens: "tab" (a lemon://settings tab in the strip,
    /// drawn by the chrome itself, no extra engine view) or "window" (the
    /// full-window panel of earlier versions)
    #[serde(default = "settings_open_default")]
    pub settings_open: String,

    // ---- 0.4.9: memory guard (memguard.rs)
    /// per-tab memory limits and the fast commit watcher
    #[serde(default = "yes")]
    pub mem_guard: bool,
    /// below this much free commit (RAM + page file) every hidden tab's
    /// page is ended at once (after a 10 s grace for a tab just left)
    #[serde(default = "mem_discard_default")]
    pub mem_discard_mb: u32,
    /// below this: banner and the visible page is asked to trim
    #[serde(default = "mem_warn_default")]
    pub mem_warn_mb: u32,
    /// most memory (commit) one page process may hold; 0 = auto (a quarter
    /// of the commit limit, 2-4 GB). Also shrinks at run time so a page can
    /// never take the last `mem_reserve_mb` of Windows' commit
    pub tab_cap_mb: u32,
    /// commit kept free for the engine's browser process and lemon.exe
    #[serde(default = "mem_reserve_default")]
    pub mem_reserve_mb: u32,
    /// V8 heap limit per page in MB (--js-flags=--max-old-space-size);
    /// 0 = auto (2048 on PCs with less than 16 GB RAM), 1 = engine default
    pub js_heap_mb: u32,
    /// commit lemon.exe holds in reserve and gives back when memory runs out
    #[serde(default = "emergency_default")]
    pub emergency_mb: u32,

    // ---- 0.4.11
    /// where Downloads opens: "float" (a floating panel over the pages, you
    /// keep using the tabs) or "window" (full window, as before)
    #[serde(default = "float_default")]
    pub downloads_open: String,
    /// the extension install dialog floats instead of covering the window
    #[serde(default = "yes")]
    pub ext_dialog_float: bool,
    /// where each floating panel was left: name -> [x, y, w, h] (logical px)
    pub float_geo: std::collections::BTreeMap<String, [f64; 4]>,
    /// extensions not shown on the toolbar (Chrome's unpinned)
    pub ext_unpinned: Vec<String>,
    /// check the Chrome Web Store for extension updates once a day
    #[serde(default = "yes")]
    pub ext_auto_update: bool,
    /// unix ms of the last update check
    pub ext_update_at: u64,
}

fn float_default() -> String {
    "float".into()
}

fn mem_discard_default() -> u32 {
    3072
}

fn mem_warn_default() -> u32 {
    1536
}

fn mem_reserve_default() -> u32 {
    640
}

fn emergency_default() -> u32 {
    128
}

fn settings_open_default() -> String {
    "tab".into()
}

fn stream_sites_default() -> Vec<String> {
    vec!["aistudio.google.com".into()]
}

fn stream_min_default() -> u32 {
    16
}

fn blob_disk_default() -> u32 {
    32
}

fn cache_default() -> u32 {
    256
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "mojito".into(),
            accent: "#C7F24E".into(),
            radius: 14,
            glass: 70,
            compact: false,
            video_full_screen: true,
            tab_layout: "horizontal".into(),
            sleep_after_secs: 30,
            discard_after_secs: 300,
            max_live_background: 3,
            keep_pinned_alive: true,
            low_after_secs: 10,
            process_per_site: false,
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
            ]
            .into_iter()
            .chain(LISTS_V3.iter().chain(LISTS_V4).map(|l| list_url(l)))
            .collect(),
            lists_rev: 4,
            custom_hide: vec![],
            custom_block: vec![],
            auto_block: vec![],
            block_popups: true,
            popup_allow: vec![],
            switch_to_new_tabs: false,
            show_bookmarks_bar: true,
            proxy: crate::proxy::ProxyConfig::default(),
            idm: true,
            telemetry: true,
            telemetry_every: 30,
            hotkeys: Default::default(),
            auto_update: true,
            glass_auto: true,
            report_titles: false,
            defaults_rev: 5,
            download_dir: String::new(),
            download_ask: false,
            download_remember: false,
            download_last_dir: String::new(),
            lang: "auto".into(),
            startup: "restore".into(),
            zoom_sites: Default::default(),
            devtools: true,
            password_autosave: true,
            autofill: true,
            gpu_pref: "auto".into(),
            cache_mb: cache_default(),
            lean_auto: true,
            blob_disk_mb: blob_disk_default(),
            stream_exports: true,
            stream_all: false,
            stream_sites: stream_sites_default(),
            stream_min_mb: stream_min_default(),
            settings_open: settings_open_default(),
            mem_guard: true,
            mem_discard_mb: mem_discard_default(),
            mem_warn_mb: mem_warn_default(),
            tab_cap_mb: 0,
            mem_reserve_mb: mem_reserve_default(),
            js_heap_mb: 0,
            emergency_mb: emergency_default(),
            downloads_open: float_default(),
            ext_dialog_float: true,
            float_geo: Default::default(),
            ext_unpinned: vec![],
            ext_auto_update: true,
            ext_update_at: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    /// site icon, so sleeping tabs still show it after a restart
    #[serde(default)]
    pub icon: String,
    /// 0.4.8: when the tab was last in front (unix ms; 0 = unknown)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub seen: u64,
    /// 0.4.8: the user's #tags on this tab
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// 0.4.8: a recently closed tab (kept with the session, newest last).
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub icon: String,
    /// its place in the strip
    pub idx: usize,
    /// unix ms when it was closed
    pub at: u64,
    pub tags: Vec<String>,
    /// when it was last in front before closing (unix ms)
    pub seen: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// 0.4.8: recently closed tabs survive a restart
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<ClosedTab>,
    /// 0.4.13: when it was written (unix ms) and why ("close", "tick",
    /// "shutdown", …): the next start logs both, so a session that comes
    /// back older than expected can be told apart from one never written
    #[serde(default)]
    pub saved_ms: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saved_why: String,
}

static PROFILE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Which profile this window runs; set once at start.
pub fn set_profile(id: &str) {
    let _ = PROFILE.set(id.to_string());
}

pub fn profile_id() -> &'static str {
    PROFILE.get().map(|s| s.as_str()).unwrap_or("default")
}

/// Lemon's data folder: the log, the profile list and the ad-blocker cache.
/// 0.4.4: chosen by storage::init (portable: <lemon>\data; installed:
/// %LOCALAPPDATA%\Lemon; or the folder picked in Settings › Storage).
pub fn root_dir() -> PathBuf {
    let dir = crate::storage::root();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// The current profile's folder. The first profile keeps the old location,
/// so nothing moves for people upgrading.
pub fn data_dir() -> PathBuf {
    let id = profile_id();
    if id == "default" {
        return root_dir();
    }
    let dir = root_dir().join("profiles").join(id);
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
        if let Err(e) = write_atomic(&data_dir().join(name), &bytes) {
            // 0.4.13: never silent (a session that failed to save is how a
            // closed tab comes back after a restart)
            crate::log(&format!("[storage] could not save {name}: {e}"));
        }
    }
}

/// 0.4.13: write to `<file>.tmp`, flush it to disk, then replace the file.
/// The replace is retried (an antivirus scan or the search indexer can hold
/// the file for a moment on a busy disk); as a last resort the file is
/// written in place. Before, a failed rename was ignored and the old file
/// stayed.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        let _ = f.sync_all();
    }
    let mut last = None;
    for i in 0..4 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(15 * (i + 1)));
    }
    // could not replace: write the file itself
    let r = std::fs::write(path, bytes);
    let _ = std::fs::remove_file(&tmp);
    match r {
        Ok(()) => Ok(()),
        Err(e) => Err(last.unwrap_or(e)),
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
        if s.lists_rev < 4 {
            for l in LISTS_V3.iter().chain(LISTS_V4) {
                let u = list_url(l);
                if !s.filter_lists.contains(&u) {
                    s.filter_lists.push(u);
                }
            }
            s.lists_rev = 4;
        }
        // 0.4.3: one process per site off by default. With it on, every
        // google.com page (a hidden www.google.com tab and AI Studio) ran
        // in ONE renderer, and that renderer ran out of memory during AI
        // Studio's zip export (two RENDER_PROCESS_EXITED OUT_OF_MEMORY
        // 0xE0000008 events, one per tab, 2 s apart, in his 0.4.2 report).
        if s.defaults_rev < 5 {
            s.process_per_site = false;
            s.defaults_rev = 5;
        }
        if s.lang.is_empty() {
            s.lang = "auto".into();
        }
        if s.startup.is_empty() {
            s.startup = "restore".into();
        }
        if s.gpu_pref.is_empty() {
            s.gpu_pref = "auto".into();
        }
        // 0.3.4 could learn a shared player library (video.js on cdnjs) as an ad
        s.auto_block.retain(|l| !crate::blocker::shared_cdn(l.split('|').nth(1).unwrap_or("")));
        s
    }
    pub fn save(&self) {
        save("settings.json", self)
    }
    /// Extra Chromium switches for the shared WebView2 environment.
    pub fn browser_args(&self, bridge_port: u16) -> String {
        // wry's default list also disables SmartScreen; we keep SmartScreen ON
        // (phishing / malware protection), so only the two UI features are off.
        let mut off = vec!["msWebOOUI", "msPdfOOUI"];
        // 0.4.5: lean engine when commit (RAM + page file) is short at
        // start, or right after the engine ended out of memory (--lean)
        let lean = self.lean_auto && (std::env::args().any(|a| a == "--lean") || crate::lean::tight_at_start());
        // 0.4.13: also on PCs with less than 15 GB of RAM (his 11.9 GB
        // laptop): his Task Manager showed an idle "about:blank" engine
        // process (the spare renderer, ~26 MB) next to one AI Studio tab,
        // and the back-forward cache keeps a whole page alive after leaving
        // it. Both are memory for speed he does not have to spare. Pages
        // work the same; Back reloads the page instead of showing a kept copy.
        let small_ram = {
            let ram = crate::memguard::total_ram();
            ram > 0 && ram < 15 * 1024 * 1_048_576
        };
        if self.low_memory || lean || small_ram {
            // pages kept whole in memory for the Back button
            off.push("BackForwardCache");
            // 0.4.2: no pre-started spare renderer waiting for the next
            // navigation (WebView2 browser flags: SpareRendererForSitePerProcess,
            // learn.microsoft.com/microsoft-edge/webview2/concepts/webview-features-flags).
            // A new site starts its process on demand instead: a few ms slower.
            off.push("SpareRendererForSitePerProcess");
        }
        let mut args = vec![format!("--disable-features={}", off.join(","))];
        // every connection goes through Lemon's local bridge (see proxy.rs),
        // which applies the user's proxy and bypass list and can switch
        // them without restarting the engine
        args.push(format!("--proxy-server=socks5://127.0.0.1:{bridge_port}"));
        if self.process_per_site {
            args.push("--process-per-site".into());
        }
        // 0.4.3: --js-flags=--optimize-for-size (added to low memory in
        // 0.4.2) is gone. It brought no measured saving, and the renderer
        // that ran out of memory during AI Studio's zip export ran with it
        // (V8 grows its heap more reluctantly and collects more often while
        // a page builds a large zip in memory). The page's buffers are the
        // page's; Lemon does not tune V8 any more unless Lite JavaScript is on.
        let mut js: Vec<String> = vec![];
        if self.lite_js {
            js.push("--lite-mode".into());
        }
        // 0.4.9: a V8 heap limit per page, so a page whose JavaScript keeps
        // growing ends with an out-of-memory error in its own renderer (the
        // tab shows the out-of-memory page) instead of draining Windows'
        // commit until the engine's browser process or lemon.exe fails. Auto:
        // 2048 MB on PCs with less than 16 GB RAM (V8 would allow up to 4 GB).
        if let Some(mb) = self.js_heap_limit() {
            js.push(format!("--max-old-space-size={mb}"));
        }
        match js.len() {
            0 => {}
            1 => args.push(format!("--js-flags={}", js[0])),
            _ => args.push(format!("--js-flags=\"{}\"", js.join(" "))),
        }
        // 0.4.9: renderers are not killed by Windows' memory pressure on
        // their own; Lemon's guard does it (memguard.rs)
        // 0.4.4: a modest disk cache (Chromium switch kDiskCacheSize, bytes;
        // applies to the HTTP cache of the engine's profile). Lemon also
        // deletes the cache at start when it grew past twice this (storage.rs)
        if self.cache_mb > 0 {
            args.push(format!("--disk-cache-size={}", self.cache_mb as u64 * 1_048_576));
        }
        // 0.4.5: big blobs go to disk instead of the browser process's
        // memory. Chromium's BlobMemoryController keeps every blob in the
        // browser process up to 2 GB (64-bit desktop) and only pages to
        // disk past that or under memory pressure, and never when the
        // blob folder's drive has less than ~4 GB free
        // (storage/browser/blob/blob_memory_controller.cc,
        // CalculateBlobStorageLimitsImpl / AdjustDiskUsage). The switch is
        // read in release builds (BlobStorageLimits constructor,
        // storage/browser/blob/blob_storage_constants.cc) and makes
        // DetermineStrategy pick FILE transport: the renderer writes the
        // bytes into files under <user data>\EBWebView\<profile>\blob_storage,
        // which lives in Lemon's data folder (E: for his portable copy).
        // When that drive has too little room the engine silently keeps
        // using memory, as before.
        if self.blob_disk_mb > 0 {
            args.push(format!("--blob-transport-by-file-trigger={}", self.blob_disk_mb as u64 * 1_048_576));
        }
        if self.disable_gpu {
            args.push("--disable-gpu".into());
        } else if self.gpu_pref == "high" {
            // Chromium switch (gpu/config/gpu_switches.cc): ask for the
            // discrete GPU on dual-GPU laptops
            args.push("--force_high_performance_gpu".into());
        }
        // 0.2.x also passed --enable-low-end-device-mode here. It makes
        // Chromium draw pictures with 16-bit colour (RGBA4444 tiles), which
        // turned video thumbnails blotchy, like a cartoon. Removed in 0.3.0.
        // 0.4.1: low_memory no longer passes --renderer-process-limit=4. With
        // site isolation it does not merge different sites; it only made the
        // engine pack every frame of one site (from all tabs) into one
        // process, so that process could not be trimmed or suspended while
        // any tab using that site was visible.
        args.join(" ")
    }
}

impl Settings {
    /// The V8 heap limit passed to pages, in MB (None = engine default).
    pub fn js_heap_limit(&self) -> Option<u32> {
        match self.js_heap_mb {
            1 => None,
            0 => {
                let ram = crate::memguard::total_ram();
                // a "16 GB" PC reports ~15.8 GB, so the line is drawn at 15 GB
                (ram > 0 && ram < 15 * 1024 * 1_048_576).then_some(2048)
            }
            n => Some(n.clamp(256, 8192)),
        }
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

/// 0.4.13: the session a window writes: its tabs as they are now, the
/// active one clamped, at most 25 recently closed. Pure, for the tests.
pub fn session_of(tabs: Vec<SavedTab>, active: usize, closed: &[ClosedTab], why: &str, now_ms: u64) -> Session {
    let n = tabs.len();
    Session {
        tabs,
        active: active.min(n.saturating_sub(1)),
        closed: closed.iter().rev().take(25).rev().cloned().collect(),
        saved_ms: now_ms,
        saved_why: why.to_string(),
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    fn tab(u: &str) -> SavedTab {
        SavedTab { url: u.into(), ..Default::default() }
    }
    #[test]
    fn session_close_then_restart_keeps_it_closed() {
        let dir = std::env::temp_dir().join(format!("lemon-session-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("session.json");
        // three tabs saved, then one closed and saved again
        let s1 = session_of(vec![tab("https://a.example/"), tab("https://b.example/"), tab("https://c.example/")], 1, &[], "tick", 1);
        write_atomic(&path, &serde_json::to_vec_pretty(&s1).unwrap()).unwrap();
        let closed = vec![ClosedTab { url: "https://b.example/".into(), ..Default::default() }];
        let s2 = session_of(vec![tab("https://a.example/"), tab("https://c.example/")], 1, &closed, "close", 2);
        write_atomic(&path, &serde_json::to_vec_pretty(&s2).unwrap()).unwrap();
        // what the next start reads
        let back: Session = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let urls: Vec<&str> = back.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, vec!["https://a.example/", "https://c.example/"]);
        assert_eq!(back.active, 1);
        assert_eq!(back.saved_why, "close");
        assert_eq!(back.closed.len(), 1);
        assert!(!dir.join("session.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn session_active_is_clamped_and_closed_capped() {
        let closed: Vec<ClosedTab> = (0..40).map(|i| ClosedTab { url: format!("https://x{i}.example/"), ..Default::default() }).collect();
        let s = session_of(vec![tab("https://a.example/")], 5, &closed, "close", 3);
        assert_eq!(s.active, 0);
        assert_eq!(s.closed.len(), 25);
        assert_eq!(s.closed[24].url, "https://x39.example/");
        let empty = session_of(vec![], 3, &[], "close", 4);
        assert_eq!(empty.active, 0);
    }
    #[test]
    fn session_old_file_without_new_fields_still_loads() {
        let old = r#"{"tabs":[{"url":"https://a.example/","title":"A","pinned":false}],"active":0}"#;
        let s: Session = serde_json::from_str(old).unwrap();
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.saved_ms, 0);
    }
}

fn yes() -> bool {
    true
}

fn low_after() -> u64 {
    10
}

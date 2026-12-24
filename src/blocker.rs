//! Ad and tracker blocking with Brave's engine (adblock-rust, MPL-2.0).
//!
//! Lists are downloaded and compiled on a background thread, then cached as
//! one binary file, so later starts load in milliseconds and the UI thread
//! never waits on the network.

use adblock::lists::ParseOptions;
use adblock::request::Request;
use adblock::{Engine, FilterSet};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const CACHE_FILE: &str = "adblock.dat";
/// refresh lists once a week
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

fn cache_path() -> PathBuf {
    crate::settings::data_dir().join(CACHE_FILE)
}

/// Returns the cached compiled engine if it is fresh enough.
pub fn load_cached() -> Option<(Engine, bool)> {
    let path = cache_path();
    let bytes = std::fs::read(&path).ok()?;
    let mut engine = Engine::default();
    engine.deserialize(&bytes).ok()?;
    let stale = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|age| age > MAX_AGE)
        .unwrap_or(true);
    Some((engine, stale))
}

/// Download every list, compile, write the cache and return the serialized
/// engine. Runs on a worker thread. Lists that fail to download are skipped.
/// Downloads go through Lemon's proxy bridge, so they follow the user's
/// proxy like every page does, and use the Windows TLS stack.
pub fn build_serialized(lists: &[String], bridge_port: u16) -> Option<Vec<u8>> {
    use ureq::tls::{TlsConfig, TlsProvider};
    let proxy = ureq::Proxy::new(&format!("socks5://127.0.0.1:{bridge_port}")).ok();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
        .proxy(proxy)
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build()
        .into();
    let mut set = FilterSet::new(false);
    let mut any = false;
    for url in lists {
        let text = agent
            .get(url)
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_string().ok());
        if let Some(text) = text {
            set.add_filter_list(text, ParseOptions::default());
            any = true;
        }
    }
    if !any {
        return None;
    }
    let engine = Engine::new_with_filter_set(set);
    let bytes = engine.serialize();
    let _ = std::fs::write(cache_path(), &bytes);
    Some(bytes)
}

pub fn from_serialized(bytes: &[u8]) -> Option<Engine> {
    let mut engine = Engine::default();
    engine.deserialize(bytes).ok()?;
    Some(engine)
}

/// WebView2 resource context -> adblock request type
pub fn request_type(context: i32) -> &'static str {
    // values of COREWEBVIEW2_WEB_RESOURCE_CONTEXT
    match context {
        1 => "document",
        2 => "stylesheet",
        3 => "image",
        4 => "media",
        5 => "font",
        6 => "script",
        7 | 8 | 10 => "xmlhttprequest", // XHR, fetch, event source
        11 => "websocket",
        14 => "ping",
        _ => "other",
    }
}

pub fn should_block(engine: &Engine, url: &str, source: &str, kind: &str) -> bool {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("ws")) {
        return false;
    }
    match Request::new(url, source, kind, "GET") {
        Ok(req) => engine.check_network_request(&req).should_block(),
        Err(_) => false,
    }
}

/// CSS + scriptlets for one page (site-specific rules only, so the cost stays
/// small: generic cosmetic rules are what made other browsers' renderers fat).
pub fn cosmetic_script(engine: &Engine, url: &str) -> Option<String> {
    let res = engine.url_cosmetic_resources(url);
    let mut js = String::new();
    if !res.hide_selectors.is_empty() {
        let mut selectors: Vec<&String> = res.hide_selectors.iter().collect();
        selectors.truncate(4000);
        let css = format!(
            "{}{{display:none!important}}",
            selectors
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
        js.push_str(&format!(
            "(()=>{{const s=document.createElement('style');s.textContent={};(document.head||document.documentElement).appendChild(s);}})();",
            serde_json::to_string(&css).ok()?
        ));
    }
    if !res.injected_script.is_empty() {
        js.push_str(&res.injected_script);
    }
    if js.is_empty() { None } else { Some(js) }
}

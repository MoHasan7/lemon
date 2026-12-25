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

const CACHE_FILE: &str = "adblock-v3.dat";
/// the 0.2.x cache: used until the bigger 0.3.0 list set is compiled
const OLD_CACHE_FILE: &str = "adblock-v2.dat";

// uBlock Origin's redirect resources and scriptlets (GPLv3, gorhill/uBlock),
// converted for adblock-rust. Redirects replace blocked ad scripts with
// harmless stand-ins, so "disable your ad blocker" walls see nothing missing;
// scriptlets run the `##+js(...)` anti-adblock fixes from the lists.
const REDIRECTS: &[u8] = include_bytes!("../assets/adblock/redirects.json");
const SCRIPTLETS: &[u8] = include_bytes!("../assets/adblock/scriptlets.json");

fn with_resources(mut engine: Engine) -> Engine {
    let mut res: Vec<adblock::resources::Resource> =
        serde_json::from_slice(REDIRECTS).unwrap_or_default();
    res.extend(
        serde_json::from_slice::<Vec<adblock::resources::Resource>>(SCRIPTLETS).unwrap_or_default(),
    );
    engine.use_resources(res);
    engine
}

/// When blocking applies: switched on, not paused, and the page's site is
/// not on the allow list. Shared by every tab.
pub struct Gate {
    pub on: std::cell::Cell<bool>,
    /// unix seconds; u64::MAX = paused until Lemon restarts
    pub paused_until: std::cell::Cell<u64>,
    pub allow: std::cell::RefCell<std::collections::HashSet<String>>,
    pub popups: std::cell::Cell<bool>,
    /// sites allowed to open pop-ups
    pub popup_allow: std::cell::RefCell<std::collections::HashSet<String>>,
}

impl Gate {
    pub fn new(on: bool, allow: &[String], popups: bool, popup_allow: &[String]) -> Self {
        Gate {
            on: std::cell::Cell::new(on),
            paused_until: std::cell::Cell::new(0),
            allow: std::cell::RefCell::new(allow.iter().map(|h| site_key(h)).collect()),
            popups: std::cell::Cell::new(popups),
            popup_allow: std::cell::RefCell::new(popup_allow.iter().map(|h| site_key(h)).collect()),
        }
    }
    /// pop-up blocking applies on this page
    pub fn popups_for(&self, page_url: &str) -> bool {
        self.popups.get() && self.applies_to(page_url) && !self.popup_allow.borrow().contains(&site_key(page_url))
    }
    /// sites where the in-page pop-up guard stays out (JSON array)
    pub fn guard_off_json(&self) -> String {
        let mut v: Vec<String> = self.allow.borrow().iter().cloned().collect();
        v.extend(self.popup_allow.borrow().iter().cloned());
        serde_json::to_string(&v).unwrap_or_else(|_| "[]".into())
    }
    pub fn paused(&self) -> bool {
        let until = self.paused_until.get();
        until != 0 && (until == u64::MAX || crate::telemetry::now() < until)
    }
    pub fn applies_to(&self, page_url: &str) -> bool {
        self.on.get() && !self.paused() && !self.allow.borrow().contains(&site_key(page_url))
    }
}

/// "https://www.as.com/x" -> "as.com"
pub fn site_key(url_or_host: &str) -> String {
    let h = url_or_host.split("://").nth(1).unwrap_or(url_or_host);
    let h = h.split(['/', '?', '#', ':']).next().unwrap_or("").to_ascii_lowercase();
    h.strip_prefix("www.").unwrap_or(&h).to_string()
}

pub enum Verdict {
    Allow,
    Block,
    /// (mime type, body) of a harmless stand-in
    Redirect(String, Vec<u8>),
}
/// refresh lists once a week
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

fn cache_path() -> PathBuf {
    crate::settings::root_dir().join(CACHE_FILE)
}

/// Returns the cached compiled engine and whether it needs a rebuild.
pub fn load_cached() -> Option<(Engine, bool)> {
    let path = cache_path();
    let Ok(bytes) = std::fs::read(&path) else {
        // first start of 0.3.0: block with the old lists while the new set compiles
        let old = std::fs::read(crate::settings::root_dir().join(OLD_CACHE_FILE)).ok()?;
        let mut engine = Engine::default();
        engine.deserialize(&old).ok()?;
        return Some((with_resources(engine), true));
    };
    let mut engine = Engine::default();
    engine.deserialize(&bytes).ok()?;
    let engine = with_resources(engine);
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
    drop(engine);
    let _ = std::fs::write(cache_path(), &bytes);
    Some(bytes)
}

pub fn from_serialized(bytes: &[u8]) -> Option<Engine> {
    let mut engine = Engine::default();
    engine.deserialize(bytes).ok()?;
    Some(with_resources(engine))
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
    !matches!(verdict(engine, url, source, kind), Verdict::Allow)
}

pub fn verdict(engine: &Engine, url: &str, source: &str, kind: &str) -> Verdict {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("ws")) {
        return Verdict::Allow;
    }
    let Ok(req) = Request::new(url, source, kind, "GET") else { return Verdict::Allow };
    let r = engine.check_network_request(&req);
    if let Some(data) = r.redirect.as_deref() {
        if let Some((mime, body)) = decode_data_url(data) {
            return Verdict::Redirect(mime, body);
        }
    }
    if r.should_block() { Verdict::Block } else { Verdict::Allow }
}

/// "data:application/javascript;base64,AAAA" -> (mime, bytes)
fn decode_data_url(data: &str) -> Option<(String, Vec<u8>)> {
    let rest = data.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(',')?;
    let mime = meta.trim_end_matches(";base64").to_string();
    Some((mime, base64_decode(b64)?))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 { out.push((n >> 8) as u8); }
        if chunk.len() > 3 { out.push(n as u8); }
    }
    Some(out)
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
        // normally already run at document start (see early_scriptlets);
        // this late copy covers pages opened before the engine was ready
        js.push_str("if(!window.__lsl){(function(){const scriptletGlobals={};\n");
        js.push_str(&res.injected_script);
        js.push_str("\n})();}");
    }
    if js.is_empty() { None } else { Some(js) }
}

/// The page's `##+js(...)` scriptlets as a document-start script. Scriptlets
/// such as `nowoif` (no window.open) and `aopr` only work if they run before
/// the page's own scripts; 0.2.x ran them at DOMContentLoaded, which is why
/// pop-unders on video sites got through. The script only runs on documents
/// of the same site, because it stays registered for the tab's later pages.
pub fn early_scriptlets(engine: &Engine, url: &str) -> Option<String> {
    let res = engine.url_cosmetic_resources(url);
    if res.injected_script.is_empty() {
        return None;
    }
    let site = serde_json::to_string(&site_key(url)).ok()?;
    Some(format!(
        "(function(){{const h=location.hostname.replace(/^www\\./,'');const s={site};if(h!==s&&!h.endsWith('.'+s))return;\
try{{Object.defineProperty(window,'__lsl',{{value:1}})}}catch(e){{}}\
const scriptletGlobals={{}};\n{}\n}})();",
        res.injected_script
    ))
}

/// Generic cosmetic rules (`##.ad-banner`) for the classes and ids the page
/// actually uses, the way Brave applies them, instead of shipping all of
/// them to every page.
pub fn generic_css(engine: &Engine, url: &str, classes: &[String], ids: &[String]) -> Option<String> {
    let res = engine.url_cosmetic_resources(url);
    if res.generichide {
        return None;
    }
    let sel = engine.hidden_class_id_selectors(classes, ids, &res.exceptions);
    if sel.is_empty() {
        return None;
    }
    let css = format!("{}{{display:none!important}}", sel.join(","));
    Some(format!(
        "(()=>{{const s=document.createElement('style');s.textContent={};(document.head||document.documentElement).appendChild(s);}})();",
        serde_json::to_string(&css).ok()?
    ))
}

#[cfg(test)]
mod tests_v2 {
    use super::*;
    #[test]
    fn base64_roundtrip() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGk=").unwrap(), b"hi");
    }
    #[test]
    fn site_keys() {
        assert_eq!(site_key("https://www.as.com/futbol"), "as.com");
        assert_eq!(site_key("as.com"), "as.com");
        assert_eq!(site_key("http://Sub.Example.org:8080/x"), "sub.example.org");
    }
}

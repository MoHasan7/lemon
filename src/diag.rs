//! Diagnostics: what the ad blocker and the pop-up guard did, per tab, so a
//! report can show exactly which request, window or script got through.
//! Nothing is sent anywhere; the report is a JSON file the user saves.
//!
//! Event codes
//!   NET_BLOCK         request blocked by the filter lists
//!   NET_STANDIN       ad script answered with a harmless stand-in (uBO redirect)
//!   NET_USER          request blocked by a domain the user blocked with the picker
//!   POP_ALLOW         new window or tab allowed
//!   POP_NOGESTURE     window opened without a click (Chrome blocks these too)
//!   POP_BLANK         empty / non-web window (later filled by a pop-under script)
//!   POP_LIST          window address is an ad in the lists
//!   POP_3P_FRAME      a third-party frame (ad or player) opened another site
//!   POP_USER          window to a domain the user blocked
//!   POP_GUARD         stopped inside the page by the guard (info = reason)
//!   TAB_AD_CLOSED     a tab a page opened turned into an ad and was closed
//!   NAV_TABUNDER      page tried to turn itself into an ad right after a pop-up
//!   NAV_AD            navigation to an ad address stopped
//!   SCRIPTLET         uBO scriptlets registered for a site (info = top/frame, bytes)
//!   COSMETIC          hiding rules applied (info = kind and count)
//!   GUARD_FRAME       the in-page guard runs in this frame
//!   PICK              element hidden with the picker
//!   SRC_BLOCKED       an ad script or frame was not created (blocked source)
//!   LEARNED           a script caught opening pop-ups twice is now blocked on that site

use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Instant;

#[derive(Serialize, Clone)]
pub struct Event {
    /// milliseconds since Lemon started
    pub ms: u64,
    pub tab: u64,
    pub code: &'static str,
    pub url: String,
    pub info: String,
}

#[derive(Serialize, Default, Clone)]
pub struct Domain {
    pub requests: u64,
    pub kinds: BTreeMap<String, u64>,
}

#[derive(Serialize, Default, Clone)]
pub struct TabDiag {
    pub requests: u64,
    pub blocked: u64,
    pub standins: u64,
    pub popups_allowed: u64,
    pub popups_blocked: u64,
    /// third-party sites the page loaded from and that were NOT blocked:
    /// where an ad that still shows most likely comes from
    pub third_party_allowed: HashMap<String, Domain>,
    pub frames_with_guard: Vec<String>,
}

pub struct Diag {
    start: Instant,
    pub events: RefCell<VecDeque<Event>>,
    pub tabs: RefCell<HashMap<u64, TabDiag>>,
    /// how requests are intercepted (depends on the WebView2 runtime)
    pub interceptor: RefCell<String>,
    pub engine: RefCell<String>,
}

const MAX_EVENTS: usize = 3000;

fn cut(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.to_string();
    }
    let mut i = n;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    format!("{}…", &s[..i])
}

impl Diag {
    pub fn new() -> Self {
        Diag {
            start: Instant::now(),
            events: Default::default(),
            tabs: Default::default(),
            interceptor: RefCell::new("not attached yet".into()),
            engine: RefCell::new("none".into()),
        }
    }

    pub fn ev(&self, tab: u64, code: &'static str, url: &str, info: &str) {
        let mut e = self.events.borrow_mut();
        if e.len() >= MAX_EVENTS {
            e.pop_front();
        }
        e.push_back(Event {
            ms: self.start.elapsed().as_millis() as u64,
            tab,
            code,
            url: cut(url, 400),
            info: cut(info, 300),
        });
        drop(e);
        let mut t = self.tabs.borrow_mut();
        let d = t.entry(tab).or_default();
        match code {
            "NET_BLOCK" | "NET_USER" | "SRC_BLOCKED" => d.blocked += 1,
            "NET_STANDIN" => d.standins += 1,
            "POP_ALLOW" => d.popups_allowed += 1,
            c if c.starts_with("POP_") => d.popups_blocked += 1,
            "GUARD_FRAME" => {
                if d.frames_with_guard.len() < 60 && !d.frames_with_guard.iter().any(|h| h == url) {
                    d.frames_with_guard.push(url.to_string());
                }
            }
            _ => {}
        }
    }

    /// every request the blocker saw
    pub fn request(&self, tab: u64, third_party_site: Option<String>, kind: &str, allowed: bool) {
        let mut t = self.tabs.borrow_mut();
        let d = t.entry(tab).or_default();
        d.requests += 1;
        if let (true, Some(site)) = (allowed, third_party_site) {
            if d.third_party_allowed.len() < 300 || d.third_party_allowed.contains_key(&site) {
                let e = d.third_party_allowed.entry(site).or_default();
                e.requests += 1;
                *e.kinds.entry(kind.to_string()).or_default() += 1;
            }
        }
    }

    pub fn forget_tab(&self, tab: u64) {
        self.tabs.borrow_mut().remove(&tab);
    }

    pub fn clear(&self) {
        self.events.borrow_mut().clear();
        self.tabs.borrow_mut().clear();
    }

    /// what the Diagnostics panel shows for one tab
    pub fn live(&self, tab: u64) -> serde_json::Value {
        let t = self.tabs.borrow().get(&tab).cloned().unwrap_or_default();
        let mut tp: Vec<(&String, &Domain)> = t.third_party_allowed.iter().collect();
        tp.sort_by(|a, b| b.1.requests.cmp(&a.1.requests));
        let events: Vec<Event> = self.events.borrow().iter().rev().filter(|e| e.tab == tab).take(150).cloned().collect();
        serde_json::json!({
            "requests": t.requests, "blocked": t.blocked, "standins": t.standins,
            "popups_allowed": t.popups_allowed, "popups_blocked": t.popups_blocked,
            "frames_with_guard": t.frames_with_guard,
            "third_party": tp.iter().take(25).map(|(k, v)| serde_json::json!({"site": k, "n": v.requests, "kinds": v.kinds})).collect::<Vec<_>>(),
            "events": events,
            "interceptor": *self.interceptor.borrow(),
            "engine": *self.engine.borrow(),
        })
    }

    pub fn export(&self, extra: serde_json::Value, tabs: serde_json::Value) -> Option<std::path::PathBuf> {
        let report = serde_json::json!({
            "lemon": env!("CARGO_PKG_VERSION"),
            "kind": "lemon-diagnostics",
            "created_unix": crate::telemetry::now(),
            "uptime_ms": self.start.elapsed().as_millis() as u64,
            "interceptor": *self.interceptor.borrow(),
            "engine": *self.engine.borrow(),
            "env": extra,
            "tabs": tabs,
            "per_tab": *self.tabs.borrow(),
            "events": *self.events.borrow(),
            "codes": "see the top of src/diag.rs",
            "engine_events": crate::forensics::events(),
        });
        // 0.4.2: hosts only, no full addresses, folders or tokens; no titles
        let mut report = report;
        if let Some(arr) = report.get_mut("tabs").and_then(|t| t.as_array_mut()) {
            for t in arr {
                if let Some(o) = t.as_object_mut() {
                    o.remove("title");
                }
            }
        }
        let text = crate::forensics::scrub(&serde_json::to_string_pretty(&report).ok()?);
        let dir = dirs::download_dir().unwrap_or_else(crate::settings::root_dir);
        let path = dir.join(format!("lemon-diagnostics-{}.json", crate::telemetry::now()));
        std::fs::write(&path, text.as_bytes()).ok()?;
        Some(path)
    }
}

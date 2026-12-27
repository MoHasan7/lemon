//! Lemon for Android's ad blocker: Brave's adblock-rust engine (MPL-2.0), the same crate, version
//! and features as Lemon for Windows (src/blocker.rs), behind a small JNI surface for
//! `com.mohasan.lemon.Native`.
//!
//! The engine is compiled from the filter lists in CI (`build_engine`), shipped in the APK and
//! memory-mapped from the app's files at run time: adblock-rust 0.14 keeps its rules in one
//! FlatBuffer and can use it in place, so the rule data is clean, file-backed memory the system
//! can drop and read back instead of private heap.
//!
//! Every exported function catches panics, so a bad rule or URL can never take the app down.

use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::resources::Resource;
use adblock::Engine;
use std::sync::{Arc, Mutex, RwLock};

// ------------------------------------------------------------------------------------- engine

static ENGINE: RwLock<Option<Arc<Engine>>> = RwLock::new(None);
static RESOURCES: Mutex<Vec<Resource>> = Mutex::new(Vec::new());

/// A read-only memory map of the engine file; the engine keeps it for as long as it lives.
struct Mapped {
    ptr: *mut libc::c_void,
    len: usize,
}
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}
impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, self.len) }
    }
}
impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr, self.len);
        }
    }
}

fn map_file(path: &str) -> Result<Mapped, String> {
    use std::os::unix::io::AsRawFd;
    let f = std::fs::File::open(path).map_err(|e| format!("open: {e}"))?;
    let len = f.metadata().map_err(|e| format!("stat: {e}"))?.len() as usize;
    if len < 64 {
        return Err("file too small".into());
    }
    let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0) };
    if ptr == libc::MAP_FAILED {
        return Err(format!("mmap: {}", std::io::Error::last_os_error()));
    }
    Ok(Mapped { ptr, len })
}

/// Parses the redirect resources and scriptlets (uBlock Origin's, converted for adblock-rust; the
/// same two JSON files as Windows, assets/adblock/*.json) and keeps them for every engine.
pub fn set_resources(jsons: &[&str]) -> usize {
    let mut all: Vec<Resource> = Vec::new();
    for j in jsons {
        if let Ok(v) = serde_json::from_str::<Vec<Resource>>(j) {
            all.extend(v);
        }
    }
    let n = all.len();
    *RESOURCES.lock().unwrap() = all;
    n
}

fn with_resources(mut e: Engine) -> Engine {
    let res = RESOURCES.lock().unwrap().clone();
    if !res.is_empty() {
        e.use_resources(res);
    }
    e
}

/// Maps a serialized engine file and makes it the active engine. Returns the rule data size.
pub fn load_file(path: &str) -> Result<usize, String> {
    let m = map_file(path)?;
    let len = m.len;
    let mut e = Engine::default();
    unsafe { e.deserialize_from_owner(m) }.map_err(|e| format!("deserialize: {e:?}"))?;
    let e = with_resources(e);
    *ENGINE.write().unwrap() = Some(Arc::new(e));
    Ok(len)
}

/// Loads a serialized engine from bytes (tests, and Windows-style use).
pub fn load_bytes(bytes: &[u8]) -> Result<usize, String> {
    let mut e = Engine::default();
    e.deserialize(bytes).map_err(|e| format!("deserialize: {e:?}"))?;
    let e = with_resources(e);
    *ENGINE.write().unwrap() = Some(Arc::new(e));
    Ok(bytes.len())
}

pub fn unload() {
    *ENGINE.write().unwrap() = None;
}

fn engine() -> Option<Arc<Engine>> {
    ENGINE.read().ok()?.clone()
}

/// (network, cosmetic) rule lines in a list, for the status line in Settings.
pub fn count_rules(text: &str) -> (usize, usize) {
    let (mut n, mut c) = (0, 0);
    for l in text.lines() {
        let l = l.trim();
        if l.is_empty() || l.starts_with('!') || l.starts_with('[') {
            continue;
        }
        if l.contains("##") || l.contains("#@#") || l.contains("#?#") || l.contains("#$#") || l.contains("#%#") {
            c += 1;
        } else {
            n += 1;
        }
    }
    (n, c)
}

/// Compiles lists into a serialized engine. Returns (bytes, network rules, cosmetic rules).
pub fn compile(texts: impl IntoIterator<Item = String>) -> (Vec<u8>, usize, usize) {
    let mut set = FilterSet::new(false);
    let (mut net, mut cos) = (0, 0);
    for t in texts {
        let (n, c) = count_rules(&t);
        net += n;
        cos += c;
        set.add_filter_list(t, ParseOptions::default());
    }
    let e = Engine::new_with_filter_set(set);
    (e.serialize(), net, cos)
}

/// Compiles list files into `out` (written through a temporary file, then renamed, so a mapped
/// engine is never changed under it) and loads it.
pub fn compile_files(paths: &[String], out: &str) -> Result<String, String> {
    let mut texts = Vec::new();
    for p in paths {
        if let Ok(t) = std::fs::read_to_string(p) {
            if t.len() > 200 {
                texts.push(t);
            }
        }
    }
    if texts.is_empty() {
        return Err("no lists".into());
    }
    let lists = texts.len();
    let (bytes, net, cos) = compile(texts);
    let tmp = format!("{out}.tmp");
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("write: {e}"))?;
        f.write_all(&bytes).map_err(|e| format!("write: {e}"))?;
        // written out before it is mapped, so its pages are clean and the system can drop them
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp, out).map_err(|e| format!("rename: {e}"))?;
    let size = bytes.len();
    drop(bytes);
    load_file(out)?;
    Ok(serde_json::json!({"bytes": size, "net": net, "cos": cos, "lists": lists}).to_string())
}

// ------------------------------------------------------------------------------------- queries

pub enum Verdict {
    Allow,
    Block,
    /// a data: URL with a harmless stand-in (uBO redirect resource)
    Redirect(String),
}

/// Network check for one request. `kind` is an adblock request type (script, image, sub_frame
/// as "subdocument", xmlhttprequest, popup, document, other, ...).
pub fn check(url: &str, source: &str, kind: &str) -> Verdict {
    let Some(e) = engine() else { return Verdict::Allow };
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("ws")) {
        return Verdict::Allow;
    }
    let Ok(req) = Request::new(url, source, kind, "GET") else { return Verdict::Allow };
    let r = e.check_network_request(&req);
    let block = r.should_block();
    match r.redirect {
        Some(d) if block || r.exception.is_none() => Verdict::Redirect(d),
        _ if block => Verdict::Block,
        _ => Verdict::Allow,
    }
}

/// Site-specific hiding selectors, scriptlets and the generichide flag for a frame's URL, as JSON
/// {"s":[selectors], "j":"scriptlet code", "g":generichide}, or None when there is nothing.
pub fn cosmetic(url: &str) -> Option<String> {
    let e = engine()?;
    let r = e.url_cosmetic_resources(url);
    if r.hide_selectors.is_empty() && r.injected_script.is_empty() && !r.generichide {
        return None;
    }
    let mut sel: Vec<&String> = r.hide_selectors.iter().collect();
    sel.sort();
    sel.truncate(4000);
    Some(serde_json::json!({"s": sel, "j": r.injected_script, "g": r.generichide}).to_string())
}

/// Generic hiding rules (`##.ad-banner`) for the classes and ids a page actually uses, the way
/// Brave and Lemon for Windows apply them. JSON array, or None.
pub fn generic(url: &str, classes: &[String], ids: &[String]) -> Option<String> {
    let e = engine()?;
    let r = e.url_cosmetic_resources(url);
    if r.generichide {
        return None;
    }
    let sel = e.hidden_class_id_selectors(classes, ids, &r.exceptions);
    if sel.is_empty() {
        return None;
    }
    serde_json::to_string(&sel).ok()
}

/// Memory the process uses (from /proc), for the log: rss, private dirty, file-backed.
pub fn mem_info() -> String {
    let mut rss = 0u64;
    let mut priv_dirty = 0u64;
    let mut rss_file = 0u64;
    let mut hwm = 0u64;
    if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
        for l in s.lines() {
            let kb = || l.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            if l.starts_with("VmRSS:") {
                rss = kb();
            } else if l.starts_with("RssFile:") {
                rss_file = kb();
            } else if l.starts_with("VmHWM:") {
                hwm = kb();
            }
        }
    }
    if let Ok(s) = std::fs::read_to_string("/proc/self/smaps_rollup") {
        for l in s.lines() {
            if l.starts_with("Private_Dirty:") {
                priv_dirty = l.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }
    }
    serde_json::json!({"rss_kb": rss, "private_dirty_kb": priv_dirty, "rss_file_kb": rss_file, "peak_kb": hwm}).to_string()
}

// ------------------------------------------------------------------------------------- JNI

mod jni_api {
    use super::*;
    use jni::objects::{JClass, JObject, JObjectArray, JString};
    use jni::sys::{jlong, jstring};
    use jni::JNIEnv;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn s(env: &mut JNIEnv, j: &JString) -> String {
        if j.is_null() {
            return String::new();
        }
        env.get_string(j).map(|v| v.into()).unwrap_or_default()
    }

    fn out(env: &mut JNIEnv, v: Option<String>) -> jstring {
        match v {
            Some(v) => env.new_string(v).map(|j| j.into_raw()).unwrap_or(std::ptr::null_mut()),
            None => JObject::null().into_raw(),
        }
    }

    fn strings(env: &mut JNIEnv, a: &JObjectArray) -> Vec<String> {
        let n = env.get_array_length(a).unwrap_or(0);
        let mut v = Vec::with_capacity(n as usize);
        for i in 0..n {
            if let Ok(o) = env.get_object_array_element(a, i) {
                let js = JString::from(o);
                v.push(s(env, &js));
            }
        }
        v
    }

    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_setResources<'l>(
        mut env: JNIEnv<'l>, _c: JClass<'l>, redirects: JString<'l>, scriptlets: JString<'l>,
    ) -> jlong {
        let (a, b) = (s(&mut env, &redirects), s(&mut env, &scriptlets));
        catch_unwind(|| set_resources(&[&a, &b]) as jlong).unwrap_or(-1)
    }

    /// Returns the size of the mapped engine, or a negative number when it could not be used.
    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_loadFile<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, path: JString<'l>) -> jstring {
        let p = s(&mut env, &path);
        let r = catch_unwind(|| load_file(&p)).unwrap_or_else(|_| Err("panic".into()));
        let v = match r {
            Ok(n) => format!("ok {n}"),
            Err(e) => format!("error {e}"),
        };
        out(&mut env, Some(v))
    }

    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_compileFiles<'l>(
        mut env: JNIEnv<'l>, _c: JClass<'l>, paths: JObjectArray<'l>, dest: JString<'l>,
    ) -> jstring {
        let ps = strings(&mut env, &paths);
        let d = s(&mut env, &dest);
        let r = catch_unwind(AssertUnwindSafe(|| compile_files(&ps, &d))).unwrap_or_else(|_| Err("panic".into()));
        let v = match r {
            Ok(j) => j,
            Err(e) => serde_json::json!({"error": e}).to_string(),
        };
        out(&mut env, Some(v))
    }

    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_unload<'l>(_env: JNIEnv<'l>, _c: JClass<'l>) {
        let _ = catch_unwind(unload);
    }

    /// null = allow, "B" = block, "R" + data URL = answer with a stand-in.
    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_check<'l>(
        mut env: JNIEnv<'l>, _c: JClass<'l>, url: JString<'l>, source: JString<'l>, kind: JString<'l>,
    ) -> jstring {
        let (u, so, k) = (s(&mut env, &url), s(&mut env, &source), s(&mut env, &kind));
        let v = catch_unwind(|| match check(&u, &so, &k) {
            Verdict::Allow => None,
            Verdict::Block => Some("B".to_string()),
            Verdict::Redirect(d) => Some(format!("R{d}")),
        })
        .unwrap_or(None);
        out(&mut env, v)
    }

    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_cosmetic<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, url: JString<'l>) -> jstring {
        let u = s(&mut env, &url);
        let v = catch_unwind(|| cosmetic(&u)).unwrap_or(None);
        out(&mut env, v)
    }

    /// classes and ids: newline-separated.
    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_generic<'l>(
        mut env: JNIEnv<'l>, _c: JClass<'l>, url: JString<'l>, classes: JString<'l>, ids: JString<'l>,
    ) -> jstring {
        let (u, c, i) = (s(&mut env, &url), s(&mut env, &classes), s(&mut env, &ids));
        let v = catch_unwind(|| {
            let split = |x: &str| x.split('\n').filter(|v| !v.is_empty()).take(4000).map(String::from).collect::<Vec<_>>();
            generic(&u, &split(&c), &split(&i))
        })
        .unwrap_or(None);
        out(&mut env, v)
    }

    #[no_mangle]
    pub extern "system" fn Java_com_mohasan_lemon_Native_memInfo<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
        let v = catch_unwind(mem_info).ok();
        out(&mut env, v)
    }
}

// ------------------------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"
! test list
||ads.example^
||tracker.net^$third-party
||cdn.site.org/ads/*$script,domain=news.com|~sport.news.com
/banner[0-9]+\.gif/$image
@@||ads.example/allowed.js
||adserver.io/lib.js$script,redirect=noopjs
||adserver.io/pixel.gif$image,redirect=1x1.gif
example.com##.sponsor
news.com##+js(set-constant, adsEnabled, false)
news.com##+js(nowoif)
##.ad-banner
##.adsbygoogle
example.com#@#.adsbygoogle
||popads.net^$popup
"#;

    fn setup() {
        let redirects = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/adblock/redirects.json")).unwrap();
        let scriptlets = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/adblock/scriptlets.json")).unwrap();
        assert!(set_resources(&[&redirects, &scriptlets]) > 100);
        let (bytes, net, cos) = compile([LIST.to_string()]);
        assert_eq!((net, cos), (8, 6));
        // through a real file and mmap, like the app
        let p = std::env::temp_dir().join(format!("lemon-test-{}.dat", std::process::id()));
        std::fs::write(&p, &bytes).unwrap();
        load_file(p.to_str().unwrap()).unwrap();
    }

    fn blocked(u: &str, src: &str, k: &str) -> bool {
        !matches!(check(u, src, k), Verdict::Allow)
    }

    #[test]
    fn all() {
        setup();
        // host rule
        assert!(blocked("https://ads.example/x.js", "https://foo.com/", "script"));
        // exception
        assert!(!blocked("https://ads.example/allowed.js", "https://foo.com/", "script"));
        // $third-party
        assert!(blocked("https://tracker.net/t.js", "https://foo.com/", "script"));
        assert!(!blocked("https://tracker.net/t.js", "https://tracker.net/", "script"));
        // domain= with negation, path wildcard, type
        assert!(blocked("https://cdn.site.org/ads/a.js", "https://news.com/", "script"));
        assert!(!blocked("https://cdn.site.org/ads/a.js", "https://sport.news.com/", "script"));
        assert!(!blocked("https://cdn.site.org/ads/a.js", "https://other.com/", "script"));
        assert!(!blocked("https://cdn.site.org/ads/a.png", "https://news.com/", "image"));
        // regex
        assert!(blocked("https://x.com/img/banner12.gif", "https://y.com/", "image"));
        assert!(!blocked("https://x.com/img/bannerx.gif", "https://y.com/", "image"));
        // redirect resources
        match check("https://adserver.io/lib.js", "https://foo.com/", "script") {
            Verdict::Redirect(d) => assert!(d.starts_with("data:application/javascript"), "{d}"),
            _ => panic!("no redirect"),
        }
        match check("https://adserver.io/pixel.gif", "https://foo.com/", "image") {
            Verdict::Redirect(d) => assert!(d.starts_with("data:image/gif"), "{d}"),
            _ => panic!("no redirect"),
        }
        // popup
        assert!(blocked("https://popads.net/x", "https://foo.com/", "popup"));
        assert!(!blocked("https://popads.net/x", "https://foo.com/", "image"));
        // non-http
        assert!(!blocked("data:text/plain,hi", "https://foo.com/", "image"));

        // cosmetic: site selectors and scriptlets
        let c: serde_json::Value = serde_json::from_str(&cosmetic("https://example.com/page").unwrap()).unwrap();
        assert!(c["s"].as_array().unwrap().iter().any(|v| v == ".sponsor"));
        let n: serde_json::Value = serde_json::from_str(&cosmetic("https://www.news.com/").unwrap()).unwrap();
        let js = n["j"].as_str().unwrap();
        assert!(js.contains("adsEnabled"), "set-constant missing");
        assert!(js.contains("window.open") || js.contains("nowoif") || js.contains("noWindowOpen"), "nowoif missing");
        assert!(cosmetic("https://nothing.org/").is_none());

        // generic class/id hiding with an exception on example.com
        let g = generic("https://foo.com/", &["ad-banner".into(), "adsbygoogle".into(), "content".into()], &[]).unwrap();
        assert!(g.contains(".ad-banner") && g.contains(".adsbygoogle") && !g.contains(".content"));
        let g2 = generic("https://example.com/", &["adsbygoogle".into()], &[]);
        assert!(g2.is_none() || !g2.unwrap().contains(".adsbygoogle"));

        // the weekly on-device refresh: list files -> engine file -> loaded
        let dir = std::env::temp_dir();
        let lp = dir.join(format!("lemon-list-{}.txt", std::process::id()));
        std::fs::write(&lp, format!("{LIST}\n||weekly.example^\n")).unwrap();
        let out = dir.join(format!("lemon-weekly-{}.dat", std::process::id()));
        let r: serde_json::Value = serde_json::from_str(&compile_files(&[lp.to_str().unwrap().to_string()], out.to_str().unwrap()).unwrap()).unwrap();
        assert_eq!(r["net"], 9);
        assert!(blocked("https://weekly.example/a.js", "https://foo.com/", "script"));
        assert!(compile_files(&["/nonexistent".into()], out.to_str().unwrap()).is_err());

        // a bad request never panics
        assert!(!blocked("https://", "", "script"));
        unload();
        assert!(!blocked("https://ads.example/x.js", "https://foo.com/", "script"));
    }
}

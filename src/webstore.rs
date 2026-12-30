//! 0.4.10: installing extensions straight from the Chrome Web Store.
//!
//! How Chromium-based browsers do it (Chrome, Vivaldi, Brave, Edge): the
//! store page (chromewebstore.google.com) gets two private APIs from the
//! browser, chrome.webstorePrivate and chrome.management. The store enables
//! "Add to Chrome" when both exist (its check is
//! `chrome.management && chrome.webstorePrivate.beginInstallWithManifest3`),
//! calls beginInstallWithManifest3({id, manifest, localizedName, iconUrl})
//! (the browser shows its permission prompt and answers "" or
//! "user_cancelled"), then completeInstall(id): the browser's
//! WebstoreInstaller downloads
//! https://clients2.google.com/service/update2/crx?response=redirect&prodversion=<ver>&acceptformat=crx2,crx3&x=id%3D<id>%26installsource%3Dondemand%26uc
//! through its download system, CrxInstaller checks the CRX3 signature and
//! unpacks it into the profile, and the store hears about it through
//! chrome.management.onInstalled. Vivaldi and Brave ship Chromium's own
//! code for all of this and a Chrome user agent, so the store treats them as
//! Chrome; Edge does the same with its own update server.
//!
//! In WebView2 (Lemon's engine) the same APIs exist once extensions are on,
//! but the download goes to https://permanently-removed.invalid (Edge's
//! build strips Google's update server address): his 0.4.9 log shows three
//! such ".crx" downloads, which Lemon then handed to IDM and cancelled,
//! hence the store's "Download error: Download canceled". Even without IDM
//! it could not have worked, and WebView2 has no API to install a .crx at
//! all: only Profile7.AddBrowserExtension(<unpacked folder>).
//!
//! So Lemon replaces both store APIs on that one site (webstore.js), shows
//! its own dialog, downloads the CRX from Google itself (through Lemon's
//! proxy bridge), parses the CRX3 header, keeps the real store id by
//! writing the CRX's public key into manifest.json, unpacks into the
//! profile's extensions folder and loads it with AddBrowserExtension.
//! Not done: the RSA/ECDSA signature check of the CRX (the file comes over
//! TLS from Google and its key must hash to the id the store asked for).

use crate::UserEvent;
use tao::event_loop::EventLoopProxy;

pub const JS: &str = include_str!("webstore.js");

/// The store's own page for an extension id.
pub fn detail_url(id: &str) -> String {
    format!("https://chromewebstore.google.com/detail/{id}")
}

pub fn script() -> String {
    JS.replace("__VER__", &runtime_version())
}

pub fn runtime_version() -> String {
    let v = wry::webview_version().unwrap_or_default();
    if v.split('.').count() == 4 && v.chars().all(|c| c.is_ascii_digit() || c == '.') { v } else { "159.0.0.0".into() }
}

pub fn is_store_host(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    host == "chromewebstore.google.com" || (host == "chrome.google.com" && rest.contains("/webstore"))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The extension id in a store address: /detail/<slug>/<id>, /detail/<id>,
/// with ?query (?browser=vivaldi, ?hl=fa) or #fragment.
pub fn id_from_url(url: &str) -> Option<String> {
    if !is_store_host(url) {
        return None;
    }
    let path = url.split("://").nth(1)?.split(['?', '#']).next()?;
    path.split('/').filter(|s| valid_id(s)).last().map(String::from)
}

/// What the dialog shows and what may not work.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Report {
    pub mv: u64,
    /// (English, Persian) lines of what it may do
    pub perms: Vec<(String, String)>,
    /// (English, Persian) what may not work in Lemon's engine
    pub warnings: Vec<(String, String)>,
    /// (English, Persian) why it cannot be installed at all
    pub blocked: Option<(String, String)>,
    pub popup: bool,
}

fn pair(en: &str, fa: &str) -> (String, String) {
    (en.to_string(), fa.to_string())
}

/// Read a manifest (store's text or the unpacked file) for the dialog.
/// The warnings are Lemon's best knowledge of WebView2's extension support
/// (Microsoft: extensions "can be loaded and used but will have missing UI
/// entry points"); they say "may", not "will".
pub fn analyze(m: &serde_json::Value) -> Report {
    let mut r = Report { mv: m["manifest_version"].as_u64().unwrap_or(0), ..Default::default() };
    let strs = |k: &str| -> Vec<String> { m[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
    let perms = strs("permissions");
    let optional = strs("optional_permissions");
    let hosts: Vec<String> = strs("host_permissions").into_iter().chain(perms.iter().filter(|p| p.contains("://") || *p == "<all_urls>").cloned()).collect();
    let has = |p: &str| perms.iter().any(|x| x == p);
    let has_opt = |p: &str| has(p) || optional.iter().any(|x| x == p);
    let cs_all = m["content_scripts"].as_array().is_some_and(|a| {
        a.iter().any(|c| c["matches"].as_array().is_some_and(|ms| ms.iter().any(|x| matches!(x.as_str(), Some("<all_urls>" | "*://*/*" | "https://*/*" | "http://*/*")))))
    });
    r.popup = ["action", "browser_action", "page_action"].iter().any(|k| m[*k]["default_popup"].as_str().is_some_and(|s| !s.is_empty()));

    if m.get("theme").is_some() {
        r.blocked = Some(pair("This is a Chrome theme. Lemon has its own themes (Settings › Look) and the engine cannot use Chrome themes.", "این یک پوستهٔ Chrome است. لیمو پوسته‌های خودش را دارد (تنظیمات › ظاهر) و موتور نمی‌تواند پوستهٔ Chrome را به کار ببرد."));
    } else if m.get("app").is_some() {
        r.blocked = Some(pair("This is a Chrome app, not an extension. Chrome apps are not supported.", "این یک «برنامهٔ Chrome» است، نه افزونه. برنامه‌های Chrome پشتیبانی نمی‌شوند."));
    } else if !(r.mv == 2 || r.mv == 3) {
        r.blocked = Some(pair("Its manifest is not a version this engine knows (manifest_version 2 or 3).", "نسخهٔ manifest این افزونه برای موتور شناخته‌شده نیست (فقط ۲ یا ۳)."));
    }

    // what it may do (Chrome's own prompt wording, shortened)
    let all_sites = hosts.iter().any(|h| matches!(h.as_str(), "<all_urls>" | "*://*/*" | "https://*/*" | "http://*/*" | "*://*/")) || cs_all;
    if all_sites {
        r.perms.push(pair("Read and change all your data on all websites", "خواندن و تغییر همهٔ داده‌های شما در همهٔ وب‌سایت‌ها"));
    } else if !hosts.is_empty() {
        r.perms.push(pair("Read and change your data on some websites", "خواندن و تغییر داده‌های شما در برخی وب‌سایت‌ها"));
    }
    let table: &[(&str, &str, &str)] = &[
        ("history", "Read and change your browsing history", "خواندن و تغییر تاریخچهٔ مرور"),
        ("tabs", "Read your browsing history", "خواندن تاریخچهٔ مرور شما"),
        ("bookmarks", "Read and change your bookmarks", "خواندن و تغییر نشانک‌ها"),
        ("clipboardRead", "Read data you copy and paste", "خواندن داده‌هایی که کپی و جای‌گذاری می‌کنید"),
        ("clipboardWrite", "Modify data you copy and paste", "تغییر داده‌هایی که کپی و جای‌گذاری می‌کنید"),
        ("downloads", "Manage your downloads", "مدیریت دانلودها"),
        ("notifications", "Display notifications", "نمایش اعلان"),
        ("nativeMessaging", "Communicate with cooperating native applications", "ارتباط با برنامه‌های دسکتاپ همکار"),
        ("privacy", "Change your privacy-related settings", "تغییر تنظیمات حریم خصوصی"),
        ("proxy", "Change your proxy settings", "تغییر تنظیمات پروکسی"),
        ("management", "Manage your apps, extensions, and themes", "مدیریت برنامه‌ها، افزونه‌ها و پوسته‌ها"),
        ("geolocation", "Detect your physical location", "تشخیص مکان شما"),
        ("debugger", "Access the page debugger backend", "دسترسی به اشکال‌زدای صفحه"),
        ("desktopCapture", "Capture content of your screen", "ضبط محتوای صفحه‌نمایش"),
        ("cookies", "Read and change cookies", "خواندن و تغییر کوکی‌ها"),
    ];
    for (p, en, fa) in table {
        if has(p) && !(*p == "tabs" && has("history")) {
            r.perms.push(pair(en, fa));
        }
    }

    // what may not work in WebView2
    let w = &mut r.warnings;
    if r.mv == 2 {
        w.push(pair("Manifest V2 extension: Chromium 139+ engines no longer run these, so the engine will most likely refuse it. Look for a newer (Manifest V3) version.", "افزونهٔ Manifest V2: موتورهای Chromium از نسخهٔ ۱۳۹ به بعد این نوع را اجرا نمی‌کنند و به احتمال زیاد موتور آن را رد می‌کند. دنبال نسخهٔ جدیدتر (Manifest V3) باشید."));
    }
    if let Some(min) = m["minimum_chrome_version"].as_str().and_then(|v| v.split('.').next()?.parse::<u32>().ok()) {
        let have: u32 = runtime_version().split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if have > 0 && min > have {
            w.push((format!("Needs Chrome {min} or newer; Lemon's engine is {have}."), format!("به Chrome نسخهٔ {min} یا جدیدتر نیاز دارد؛ موتور لیمو نسخهٔ {have} است.")));
        }
    }
    if m.get("side_panel").is_some() || has("sidePanel") {
        w.push(pair("Its side panel cannot be shown as a side panel: Lemon can open its page in a tab (right-click its toolbar button); its toolbar popup works.", "پنل کناری آن به‌صورت پنل کناری نمایش داده نمی‌شود: لیمو می‌تواند صفحه‌اش را در یک زبانه باز کند (راست‌کلیک روی دکمه‌اش)؛ پنجرهٔ کوچک دکمهٔ نوار ابزار کار می‌کند."));
    }
    if m["commands"].as_object().is_some_and(|c| c.keys().any(|k| k != "_execute_action" && k != "_execute_browser_action")) {
        w.push(pair("Only its \"open the popup\" shortcut works (Settings › Keyboard shortcuts); its other keyboard commands do not (the engine passes them to no one).", "فقط میان‌بر «باز کردن پنجرهٔ افزونه» کار می‌کند (تنظیمات › میان‌برها)؛ دیگر فرمان‌های صفحه‌کلید آن کار نمی‌کنند."));
    }
    if has("contextMenus") {
        w.push(pair("Its right-click menu entries come from the engine's own page menu (Lemon keeps it) and may not appear in every place.", "گزینه‌های منوی راست‌کلیک آن از منوی خود موتور می‌آیند (لیمو آن را نگه می‌دارد) و شاید همه‌جا دیده نشوند."));
    }
    if has_opt("nativeMessaging") {
        w.push(pair("Features that talk to a desktop program (for example unlocking with Windows Hello / biometrics) may not work.", "قابلیت‌هایی که با برنامهٔ دسکتاپ کار می‌کنند (مثل باز کردن قفل با Windows Hello / اثر انگشت) شاید کار نکنند."));
    }
    if has_opt("identity") {
        w.push(pair("Signing in with a Google account from inside the extension (chrome.identity) may fail.", "ورود با حساب Google از داخل خود افزونه (chrome.identity) شاید انجام نشود."));
    }
    if has("proxy") {
        w.push(pair("It can change the proxy: that would override Lemon's own proxy switcher while it is on.", "می‌تواند پروکسی را تغییر دهد: تا وقتی روشن است، سوئیچ پروکسی خود لیمو را کنار می‌زند."));
    }
    if m.get("chrome_url_overrides").is_some() {
        w.push(pair("Its replacement for the new-tab (or history/bookmarks) page is not used: Lemon keeps its own pages.", "جایگزینی صفحهٔ زبانهٔ جدید (یا تاریخچه/نشانک) توسط آن استفاده نمی‌شود: لیمو صفحه‌های خودش را دارد."));
    }
    if m.get("omnibox").is_some() {
        w.push(pair("Its address-bar keyword doesn't work.", "کلیدواژهٔ نوار آدرس آن کار نمی‌کند."));
    }
    if m.get("devtools_page").is_some() {
        w.push(pair("Its developer-tools panel is not available.", "پنل ابزار توسعه‌دهندهٔ آن در دسترس نیست."));
    }
    for (p, en, fa) in [
        ("tabGroups", "tab groups", "گروه زبانه‌ها"),
        ("sessions", "recently closed tabs", "زبانه‌های اخیراً بسته‌شده"),
        ("readingList", "reading list", "فهرست خواندن"),
        ("topSites", "most visited sites", "پربازدیدترین سایت‌ها"),
        ("bookmarks", "bookmarks", "نشانک‌ها"),
        ("history", "history", "تاریخچه"),
    ] {
        if has(p) {
            w.push((
                format!("It uses the engine's own {en}; Lemon keeps its own, so that part may show nothing."),
                format!("از {fa} خود موتور استفاده می‌کند؛ لیمو {fa} خودش را دارد، پس آن بخش شاید خالی بماند."),
            ));
        }
    }
    r
}

/// The store's manifest text (from beginInstallWithManifest3).
pub fn analyze_text(text: &str) -> Report {
    match serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) {
        Ok(v) => analyze(&v),
        Err(_) => Report { blocked: Some(pair("The store sent a manifest Lemon cannot read.", "فروشگاه manifestی فرستاد که لیمو نمی‌تواند بخواند.")), ..Default::default() },
    }
}

/// Worker thread → window thread.
#[derive(Debug)]
pub enum Ev {
    /// (id, bytes so far, total or 0)
    Progress(String, u64, u64),
    /// (id, unpacked or error)
    Unpacked(String, Result<crate::crx::Unpacked, String>),
    /// 0.4.11: Google's update service answered (manual check?, result)
    Updates(bool, Result<Vec<Avail>, String>),
}

/// 0.4.11: a newer version the update service offers
#[derive(Debug, Clone)]
pub struct Avail {
    pub id: String,
    pub version: String,
    pub codebase: String,
    pub sha256: String,
    pub size: u64,
}

/// "1.10.2" > "1.9.9": dotted numbers compared part by part
pub fn newer(a: &str, b: &str) -> bool {
    let p = |s: &str| s.split('.').map(|x| x.trim().parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (x, y) = (p(a), p(b));
    for i in 0..x.len().max(y.len()) {
        let (u, v) = (x.get(i).copied().unwrap_or(0), y.get(i).copied().unwrap_or(0));
        if u != v {
            return u > v;
        }
    }
    false
}

fn xml_attr(tag: &str, name: &str) -> String {
    let k = format!(" {name}=\"");
    tag.find(&k)
        .and_then(|i| tag[i + k.len()..].split('"').next())
        .map(|v| v.replace("&amp;", "&"))
        .unwrap_or_default()
}

/// The gupdate XML of the update service: one <app appid=..> with an
/// <updatecheck status="ok" codebase=.. version=.. hash_sha256=..> per
/// extension that has a newer version ("noupdate" otherwise).
pub fn parse_updates(xml: &str) -> Vec<Avail> {
    let mut out = vec![];
    for app in xml.split("<app ").skip(1) {
        let head = app.split('>').next().unwrap_or("");
        let id = xml_attr(&format!(" {head}"), "appid");
        let Some(i) = app.find("<updatecheck ") else { continue };
        let tag = app[i..].split('>').next().unwrap_or("");
        if xml_attr(tag, "status") != "ok" || !valid_id(&id) {
            continue;
        }
        let codebase = xml_attr(tag, "codebase");
        if !codebase.starts_with("https://") {
            continue;
        }
        out.push(Avail {
            id,
            version: xml_attr(tag, "version"),
            codebase,
            sha256: xml_attr(tag, "hash_sha256").to_ascii_lowercase(),
            size: xml_attr(tag, "size").parse().unwrap_or(0),
        });
    }
    out
}

/// 0.4.11: ask Google's update service (through the proxy bridge, like the
/// store download) whether these (id, installed version) have updates.
pub fn check_updates(list: Vec<(String, String)>, manual: bool, bridge_port: u16, proxy: EventLoopProxy<UserEvent>) {
    let _ = std::thread::Builder::new().name("lemon-extupd".into()).spawn(move || {
        let mut found = vec![];
        let mut err = None;
        for chunk in list.chunks(20) {
            let mut url = format!(
                "https://clients2.google.com/service/update2/crx?response=updatecheck&prodversion={}&acceptformat=crx3",
                runtime_version()
            );
            for (id, v) in chunk {
                url.push_str(&format!("&x=id%3D{id}%26v%3D{v}%26uc"));
            }
            match agent(bridge_port).get(&url).call() {
                Ok(mut r) => match r.body_mut().with_config().limit(1_048_576).read_to_string() {
                    Ok(t) => found.extend(parse_updates(&t).into_iter().filter(|a| chunk.iter().any(|(id, v)| *id == a.id && newer(&a.version, v)))),
                    Err(e) => err = Some(format!("update check failed: {e}")),
                },
                Err(e) => err = Some(format!("update check failed: {e}")),
            }
        }
        let res = match (err, found.is_empty()) {
            (Some(e), true) => Err(e),
            _ => Ok(found),
        };
        let _ = proxy.send_event(UserEvent::Ext(Ev::Updates(manual, res)));
    });
}

/// 0.4.11: download an update, check its SHA-256 against the update
/// service's answer and the CRX3 signatures (the store's included), unpack
/// it into a new folder; the window thread loads it (same id: the engine
/// keeps the newer one).
pub fn start_update(a: Avail, bridge_port: u16, proxy: EventLoopProxy<UserEvent>) {
    let _ = std::thread::Builder::new().name("lemon-extupd".into()).spawn(move || {
        use sha2::{Digest, Sha256};
        let t = std::time::Instant::now();
        let p = proxy.clone();
        let id2 = a.id.clone();
        if a.size > MAX_CRX {
            let _ = proxy.send_event(UserEvent::Ext(Ev::Unpacked(a.id, Err(format!("the package is too big ({} MB)", a.size / 1_048_576)))));
            return;
        }
        let res = fetch(&a.codebase, bridge_port, &|got, total| {
            let _ = p.send_event(UserEvent::Ext(Ev::Progress(id2.clone(), got, total)));
        })
        .and_then(|bytes| {
            let h: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            if !a.sha256.is_empty() && h != a.sha256 {
                return Err("the package is not the one the update service announced (SHA-256 differs)".to_string());
            }
            crate::crx::unpack_bytes(&bytes, &a.id, Some(&a.id))
        });
        crate::log(&format!(
            "[ext] update to {} downloaded in {} ms: {}",
            a.version,
            t.elapsed().as_millis(),
            match &res { Ok(u) => format!("SHA-256 ok, {}", u.signed), Err(e) => format!("not installed: {}", no_ids(e)) }
        ));
        let _ = proxy.send_event(UserEvent::Ext(Ev::Unpacked(a.id, res)));
    });
}

pub fn crx_url(id: &str) -> String {
    format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion={}&acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc",
        runtime_version()
    )
}

fn agent(bridge_port: u16) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let proxy = if bridge_port > 0 { ureq::Proxy::new(&format!("socks5://127.0.0.1:{bridge_port}")).ok() } else { None };
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .proxy(proxy)
        .user_agent(format!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{} Safari/537.36", runtime_version()))
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_global(Some(std::time::Duration::from_secs(600)))
        .build()
        .into()
}

const MAX_CRX: u64 = 300 * 1_048_576;

/// Download a store .crx (or any .crx address) into memory.
pub fn fetch(url: &str, bridge_port: u16, progress: &dyn Fn(u64, u64)) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut r = agent(bridge_port).get(url).call().map_err(|e| format!("download failed: {e}"))?;
    let total = r.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    if total > MAX_CRX {
        return Err(format!("the package is too big ({} MB)", total / 1_048_576));
    }
    let mut reader = r.body_mut().with_config().limit(MAX_CRX).reader();
    let mut out = Vec::with_capacity(total as usize);
    let mut buf = vec![0u8; 64 * 1024];
    let mut last = std::time::Instant::now();
    progress(0, total);
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if last.elapsed().as_millis() >= 200 {
            last = std::time::Instant::now();
            progress(out.len() as u64, total);
        }
    }
    progress(out.len() as u64, total);
    if out.is_empty() {
        return Err("the store sent no package (the item may be unavailable for this engine version or region)".into());
    }
    Ok(out)
}

/// Log text without extension ids (32 letters a-p).
pub fn no_ids(t: &str) -> String {
    t.split(' ')
        .map(|w| {
            let core = w.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if valid_id(core) { w.replace(core, "<ext>") } else { w.to_string() }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Download + unpack on a worker; the window thread loads the folder.
pub fn start_install(id: String, url: Option<String>, bridge_port: u16, proxy: EventLoopProxy<UserEvent>) {
    let _ = std::thread::Builder::new().name("lemon-crx".into()).spawn(move || {
        let t = std::time::Instant::now();
        let from_store = url.is_none();
        let url = url.unwrap_or_else(|| crx_url(&id));
        let p = proxy.clone();
        let id2 = id.clone();
        let res = fetch(&url, bridge_port, &|got, total| {
            let _ = p.send_event(UserEvent::Ext(Ev::Progress(id2.clone(), got, total)));
        })
        .and_then(|bytes| {
            let size = bytes.len();
            let want = if from_store && valid_id(&id) { Some(id.as_str()) } else { None };
            let u = crate::crx::unpack_bytes(&bytes, &id, want);
            crate::log(&format!(
                "[ext] {} .crx {:.1} MB in {} ms: {}",
                if from_store { "store" } else { "web" },
                size as f64 / 1_048_576.0,
                t.elapsed().as_millis(),
                match &u { Ok(u) => format!("CRX{} ok (id matches{}), unpacked version {}", u.crx, if u.signed.is_empty() { String::new() } else { format!(", {}", u.signed) }, u.version), Err(e) => format!("not installed: {}", no_ids(e)) }
            ));
            u
        });
        if let Err(e) = &res {
            if e.starts_with("download failed") || e.starts_with("the store sent") || e.starts_with("the package") {
                crate::log(&format!("[ext] .crx download from {} not done in {} ms: {}", crate::forensics::origin(&url), t.elapsed().as_millis(), crate::forensics::scrub(&no_ids(e))));
            }
        }
        let _ = proxy.send_event(UserEvent::Ext(Ev::Unpacked(id, res)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_from_store_urls() {
        let bw = "nngceckbapebfimnlniiiahkandclblb";
        assert_eq!(id_from_url("https://chromewebstore.google.com/detail/bitwarden-password-manage/nngceckbapebfimnlniiiahkandclblb?browser=vivaldi").as_deref(), Some(bw));
        assert_eq!(id_from_url("https://chromewebstore.google.com/detail/nngceckbapebfimnlniiiahkandclblb").as_deref(), Some(bw));
        assert_eq!(id_from_url("https://chromewebstore.google.com/detail/x/nngceckbapebfimnlniiiahkandclblb/reviews#top").as_deref(), Some(bw));
        assert_eq!(id_from_url("https://chrome.google.com/webstore/detail/bitwarden/nngceckbapebfimnlniiiahkandclblb").as_deref(), Some(bw));
        assert_eq!(id_from_url("https://example.com/detail/x/nngceckbapebfimnlniiiahkandclblb"), None);
        assert_eq!(id_from_url("https://chromewebstore.google.com/category/extensions"), None);
    }

    #[test]
    fn bitwarden_like_manifest() {
        let m: serde_json::Value = serde_json::from_str(r#"{"manifest_version":3,"name":"x","version":"1","action":{"default_popup":"popup/index.html"},
            "permissions":["tabs","contextMenus","sidePanel","clipboardRead","storage"],"optional_permissions":["nativeMessaging"],
            "host_permissions":["https://*/*","http://*/*"],"side_panel":{"default_path":"a.html"},"commands":{"_execute_action":{}}}"#).unwrap();
        let r = analyze(&m);
        assert!(r.blocked.is_none());
        assert!(r.popup);
        assert!(r.perms.iter().any(|p| p.0.contains("all websites")));
        assert!(r.warnings.len() >= 3, "{:?}", r.warnings);
    }

    #[test]
    fn update_xml() {
        let x = r#"<?xml version="1.0"?><gupdate xmlns="http://www.google.com/update2/response" protocol="2.0"><app appid="nngceckbapebfimnlniiiahkandclblb" cohort="1::" status="ok"><updatecheck _esbAllowlist="true" codebase="https://clients2.googleusercontent.com/crx/blobs/AV/NNGC_2026_11_3_0.crx" fp="1.f6" hash_sha256="F6AF04" protected="0" size="34954849" status="ok" version="2026.11.3"/></app><app appid="cjpalhdlnbpafiamejdnhcphjbkeiagm" status="ok"><updatecheck status="noupdate"/></app></gupdate>"#;
        let a = parse_updates(x);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].id, "nngceckbapebfimnlniiiahkandclblb");
        assert_eq!(a[0].version, "2026.11.3");
        assert_eq!(a[0].sha256, "f6af04");
        assert_eq!(a[0].size, 34954849);
        assert!(newer("2026.11.3", "2026.1.0") && !newer("1.0", "1.0.0") && newer("1.10", "1.9.9"));
    }

    #[test]
    fn log_has_no_ids() {
        assert_eq!(no_ids("for another extension (nngceckbapebfimnlniiiahkandclblb instead of x)"), "for another extension (<ext> instead of x)");
    }

    #[test]
    fn theme_and_app_blocked() {
        assert!(analyze_text(r#"{"manifest_version":3,"theme":{}}"#).blocked.is_some());
        assert!(analyze_text(r#"{"manifest_version":2,"app":{}}"#).blocked.is_some());
        assert!(analyze_text("not json").blocked.is_some());
        assert!(analyze_text(r#"{"manifest_version":2,"name":"old"}"#).warnings[0].0.contains("Manifest V2"));
    }
}

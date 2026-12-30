//! 0.4.10: the window's side of Chrome Web Store installs (webstore.rs,
//! webstore.js): the store page's requests, Lemon's install dialog, the
//! download/unpack worker's results, loading the folder into the engine,
//! and telling the store page what is installed.

use crate::{crx, log, webstore, App};
use serde_json::{json, Value};

#[derive(Default, Debug)]
pub struct ExtJob {
    pub id: String,
    pub name: String,
    pub icon: String,
    /// the store tab that asked (Lemon answers its calls there)
    pub tab: Option<u64>,
    /// beginInstallWithManifest3's call, waiting for the dialog (0 = none)
    pub begin_seq: u64,
    /// completeInstall's call, waiting for the install (0 = none yet)
    pub complete_seq: u64,
    /// ask | busy | done | error
    pub stage: &'static str,
    pub got: u64,
    pub total: u64,
    pub report: webstore::Report,
    /// error text (English, Persian)
    pub msg: (String, String),
    pub result: Option<Result<(), String>>,
    /// a .crx address outside the store
    pub url: Option<String>,
    /// the dialog was answered before the download (store path)
    pub asked: bool,
    pub folder: String,
    pub started: Option<std::time::Instant>,
    /// 0.4.11: an automatic or manual update (no dialog, a toast at the end)
    pub update: bool,
    /// 0.4.11: download speed (bytes/s, smoothed) and the last sample
    pub speed: f64,
    pub sample: Option<(std::time::Instant, u64)>,
}

fn fa_err(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("download failed") || l.contains("timed out") || l.contains("dns") || l.contains("connect") {
        "دانلود از فروشگاه انجام نشد. اینترنت یا تنظیم پروکسی لیمو را بررسی کنید و دوباره «Add to Chrome» را بزنید.".into()
    } else if l.contains("disk is full") {
        "دیسک پر است؛ کمی جا باز کنید و دوباره امتحان کنید.".into()
    } else if l.contains("another extension") || l.contains("does not match") || l.contains("broken") || l.contains("not a .crx") {
        "فایل افزونه سالم نبود یا با این افزونه جور نبود. دوباره امتحان کنید.".into()
    } else if l.contains("starts with _") || l.contains("_metadata") {
        "این افزونه فایلی دارد که نامش با _ شروع می‌شود و موتور آن را نمی‌پذیرد.".into()
    } else if l.contains("no extension support") || l.contains("not supported") || l.contains("0x80070032") {
        "موتور WebView2 این رایانه افزونه‌ها را پشتیبانی نمی‌کند (یا با افزونه‌ها شروع نشد). WebView2 را به‌روز کنید و لیمو را دوباره باز کنید.".into()
    } else if l.contains("unavailable") || l.contains("no package") {
        "فروشگاه فایلی برای این افزونه نداد (شاید برای این نسخهٔ موتور یا منطقهٔ شما در دسترس نباشد).".into()
    } else {
        format!("موتور این افزونه را نپذیرفت: {e}")
    }
}

impl App {
    fn ext_reply(&self, tab: u64, seq: u64, v: Value) {
        if seq == 0 {
            return;
        }
        if let Some(i) = self.index_of(tab) {
            if let Some(view) = &self.tabs[i].view {
                let _ = view.evaluate_script(&format!("window.__lemonCws&&window.__lemonCws.reply({seq},{v})"));
            }
        }
    }

    fn ext_store_list(&self) -> Value {
        Value::Array(
            self.extensions
                .iter()
                .map(|e| json!({"id": e.id, "name": e.name, "enabled": e.enabled, "version": e.version}))
                .collect(),
        )
    }

    /// Tell every open store page what is installed (changed: after an
    /// install or removal, so the page fires onInstalled/onUninstalled).
    pub(crate) fn ext_push_store(&self, changed: bool) {
        let l = self.ext_store_list();
        for t in &self.tabs {
            if !webstore::is_store_host(&t.page_url.borrow()) {
                continue;
            }
            if let Some(view) = &t.view {
                let _ = view.evaluate_script(&format!("window.__lemonCws&&window.__lemonCws.list({l},{changed})"));
            }
        }
    }

    /// The dialog in the chrome (null closes it).
    pub(crate) fn ext_push_dialog(&self) {
        let d = match self.ext_ask.as_ref().and_then(|id| self.ext_jobs.get(id)) {
            Some(j) => json!({
                "id": j.id, "name": j.name, "icon": j.icon, "stage": j.stage, "got": j.got, "total": j.total,
                "speed": j.speed.round() as u64,
                "eta": if j.speed > 1.0 && j.total > j.got { ((j.total - j.got) as f64 / j.speed).round() as u64 } else { 0 },
                "float": self.settings.ext_dialog_float,
                "perms": j.report.perms, "warnings": j.report.warnings, "msg": [j.msg.0, j.msg.1],
                "popup": j.report.popup, "store": webstore::valid_id(&j.id),
            }),
            None => Value::Null,
        };
        let _ = self.ui.evaluate_script(&format!("window.__extAsk&&window.__extAsk({d})"));
    }

    /// A message from webstore.js. Only a tab that is on the store gets
    /// an answer; the page's own words are never trusted for the address.
    pub(crate) fn on_cws(&mut self, tab: u64, v: &Value) {
        let Some(i) = self.index_of(tab) else { return };
        let url = self.tabs[i].page_url.borrow().clone();
        if !webstore::is_store_host(&url) {
            return;
        }
        let seq = v["seq"].as_u64().unwrap_or(0);
        let id = v["id"].as_str().unwrap_or("").to_string();
        match v["op"].as_str().unwrap_or("") {
            "hello" => {
                if !v["ok"].as_bool().unwrap_or(false) {
                    log("[ext] store page: Lemon's install hooks could not replace the engine's; the store may use the engine's own (broken) install");
                }
                let l = self.ext_store_list();
                if let Some(view) = &self.tabs[i].view {
                    let _ = view.evaluate_script(&format!("window.__lemonCws&&window.__lemonCws.list({l},false)"));
                }
            }
            "begin" => {
                if !webstore::valid_id(&id) {
                    self.ext_reply(tab, seq, json!({"result": "invalid_id"}));
                    return;
                }
                if self.ext_jobs.get(&id).is_some_and(|j| j.stage == "busy") {
                    self.ext_ask = Some(id);
                    self.ext_push_dialog();
                    self.ext_reply(tab, seq, json!({"result": ""}));
                    return;
                }
                let report = webstore::analyze_text(v["manifest"].as_str().unwrap_or(""));
                let name: String = v["name"].as_str().unwrap_or("").chars().take(80).collect();
                let icon = v["icon"].as_str().filter(|u| u.starts_with("https://")).unwrap_or("").to_string();
                let mut job = ExtJob {
                    id: id.clone(),
                    name: if name.is_empty() { id.clone() } else { name },
                    icon,
                    tab: Some(tab),
                    begin_seq: seq,
                    stage: "ask",
                    report,
                    ..Default::default()
                };
                if !self.ext_engine {
                    job.stage = "error";
                    job.msg = (
                        "Lemon's engine started without extension support (the WebView2 runtime refused it). Update the WebView2 runtime and restart Lemon.".into(),
                        "موتور لیمو بدون پشتیبانی افزونه شروع شد (WebView2 آن را نپذیرفت). WebView2 را به‌روز کنید و لیمو را دوباره باز کنید.".into(),
                    );
                } else if let Some(b) = job.report.blocked.clone() {
                    job.stage = "error";
                    job.msg = b;
                }
                if job.stage == "error" {
                    // the store shows nothing for a cancel; Lemon's dialog says why
                    job.begin_seq = 0;
                    self.ext_reply(tab, seq, json!({"result": "user_cancelled"}));
                }
                log(&format!("[ext] store asks to add an extension ({}; {} warnings{})", if job.stage == "error" { "cannot be added" } else { "asking" }, job.report.warnings.len(), if job.report.popup { ", has a popup" } else { "" }));
                self.ext_jobs.insert(id.clone(), job);
                self.ext_ask = Some(id);
                self.ext_push_dialog();
            }
            "complete" => {
                let res = match self.ext_jobs.get_mut(&id) {
                    Some(j) => {
                        j.complete_seq = seq;
                        j.tab = Some(tab);
                        j.result.clone()
                    }
                    None => Some(Err("Install canceled".into())),
                };
                if let Some(r) = res {
                    let err = r.err().unwrap_or_default();
                    self.ext_reply(tab, seq, json!({ "err": err }));
                    if let Some(j) = self.ext_jobs.get_mut(&id) {
                        j.complete_seq = 0;
                    }
                }
            }
            "enable" => {
                let on = v["on"].as_bool().unwrap_or(true);
                #[cfg(windows)]
                crate::win::extension_action(&self.ui, &id, Some(on), self.proxy.clone());
                if let Some(e) = self.extensions.iter_mut().find(|e| e.id == id) {
                    e.enabled = on;
                }
                crx::save_registry(&self.extensions);
                self.ext_reply(tab, seq, json!({}));
                self.push_state();
            }
            "remove" => {
                let known = self.extensions.iter().any(|e| e.id == id);
                if known {
                    self.remove_extension(&id);
                }
                self.ext_reply(tab, seq, json!({ "err": if known { "" } else { "Not installed" } }));
                self.ext_push_store(true);
            }
            _ => {}
        }
    }

    /// The dialog's buttons: ok = Add, !ok = Cancel / Close.
    pub(crate) fn ext_answer(&mut self, ok: bool) {
        let Some(id) = self.ext_ask.clone() else { return };
        let Some(j) = self.ext_jobs.get_mut(&id) else {
            self.ext_ask = None;
            self.ext_push_dialog();
            return;
        };
        match (j.stage, ok) {
            ("ask", true) => {
                j.stage = "busy";
                j.asked = true;
                j.started = Some(std::time::Instant::now());
                let (tab, seq, url) = (j.tab, j.begin_seq, j.url.clone());
                j.begin_seq = 0;
                webstore::start_install(id.clone(), url, self.bridge_port, self.proxy.clone());
                if let Some(t) = tab {
                    self.ext_reply(t, seq, json!({"result": ""}));
                }
                self.ext_push_dialog();
            }
            ("ask", false) => {
                let (tab, seq) = (j.tab, j.begin_seq);
                self.ext_jobs.remove(&id);
                if let Some(t) = tab {
                    self.ext_reply(t, seq, json!({"result": "user_cancelled"}));
                }
                log("[ext] add canceled in Lemon's dialog");
                self.ext_ask = None;
                self.ext_push_dialog();
            }
            ("busy", _) => {
                // hidden; the install goes on and ends with a toast
                self.ext_ask = None;
                self.ext_push_dialog();
            }
            _ => {
                self.ext_jobs.remove(&id);
                self.ext_ask = None;
                self.ext_push_dialog();
            }
        }
    }

    /// The engine started downloading a .crx in a tab. On the store this
    /// is the engine's own install (Lemon's hooks did not take): its
    /// download cannot work in WebView2, so Lemon cancels it and installs
    /// from the store page's id. Elsewhere Lemon downloads the address.
    pub(crate) fn on_crx_seen(&mut self, tab: u64, uri: String, mime: String) {
        let Some(i) = self.index_of(tab) else { return };
        let page = self.tabs[i].page_url.borrow().clone();
        let redacted = uri.contains("permanently-removed.invalid");
        let (key, url) = if let Some(id) = webstore::id_from_url(&page) {
            (id, None)
        } else if !redacted && (uri.starts_with("https://") || uri.starts_with("http://")) {
            (format!("web-{}", crate::now_ms()), Some(uri.clone()))
        } else {
            self.toast(if self.ui_fa() {
                "این افزونه دانلود نشد. صفحهٔ آن را در Chrome Web Store باز کنید و «Add to Chrome» را بزنید."
            } else {
                "Lemon could not download this extension. Open its Chrome Web Store page and press Add to Chrome there."
            });
            return;
        };
        log(&format!("[ext] engine .crx download ({mime}) {} -> Lemon installs it itself", if redacted { "to the engine's placeholder address" } else { "from a page" }));
        if self.ext_jobs.contains_key(&key) {
            return;
        }
        if !self.ext_engine {
            self.toast("Lemon's engine started without extension support; update the WebView2 runtime");
            return;
        }
        let job = ExtJob {
            id: key.clone(),
            name: if url.is_none() { self.tabs[i].title.split(" - Chrome Web Store").next().unwrap_or("").trim().to_string() } else { String::new() },
            tab: Some(tab),
            stage: "busy",
            url: url.clone(),
            started: Some(std::time::Instant::now()),
            ..Default::default()
        };
        self.ext_jobs.insert(key.clone(), job);
        self.ext_ask = Some(key.clone());
        self.ext_push_dialog();
        webstore::start_install(key, url, self.bridge_port, self.proxy.clone());
    }

    pub(crate) fn on_ext_ev(&mut self, ev: webstore::Ev) {
        match ev {
            webstore::Ev::Progress(id, got, total) => {
                if let Some(j) = self.ext_jobs.get_mut(&id) {
                    // 0.4.11: speed for the dialog (MB/s) and the time left,
                    // smoothed over the ~200 ms samples
                    let now = std::time::Instant::now();
                    match j.sample {
                        Some((t, g)) if got > g => {
                            let dt = now.duration_since(t).as_secs_f64();
                            if dt >= 0.15 {
                                let v = (got - g) as f64 / dt;
                                j.speed = if j.speed > 0.0 { j.speed * 0.7 + v * 0.3 } else { v };
                                j.sample = Some((now, got));
                            }
                        }
                        None => j.sample = Some((now, got)),
                        _ => {}
                    }
                    j.got = got;
                    j.total = total;
                    if self.ext_ask.as_deref() == Some(id.as_str()) {
                        self.ext_push_dialog();
                    }
                }
            }
            webstore::Ev::Unpacked(id, res) => match res {
                Ok(u) => {
                    let folder = u.folder.to_string_lossy().to_string();
                    let Some(j) = self.ext_jobs.get_mut(&id) else {
                        let _ = std::fs::remove_dir_all(&u.folder);
                        return;
                    };
                    // installed without the dialog first (fallback, a .crx
                    // link): read the real manifest now
                    if !j.asked {
                        let text = std::fs::read_to_string(u.folder.join("manifest.json")).unwrap_or_default();
                        j.report = webstore::analyze_text(&text);
                        if j.name.is_empty() || j.name == j.id {
                            j.name = crx::display_name(&u.folder, &u.id);
                        }
                        if let Some(b) = j.report.blocked.clone() {
                            let _ = std::fs::remove_dir_all(&u.folder);
                            self.ext_finish(&id, Err(b.0.clone()), Some(b));
                            return;
                        }
                    }
                    j.folder = folder.clone();
                    #[cfg(windows)]
                    crate::win::add_extension(&self.ui, &u.folder, self.proxy.clone());
                    #[cfg(not(windows))]
                    let _ = folder;
                }
                Err(e) => {
                    let fa = fa_err(&e);
                    self.ext_finish(&id, Err(e.clone()), Some((e, fa)));
                }
            },
            webstore::Ev::Updates(manual, res) => self.on_ext_updates(manual, res),
        }
    }

    /// The engine answered AddBrowserExtension for a folder Lemon unpacked.
    /// Returns true when it belonged to a store/.crx job.
    pub(crate) fn ext_added_for_job(&mut self, folder: &str, res: &Result<(String, String), String>) -> bool {
        let Some(key) = self.ext_jobs.iter().find(|(_, j)| !j.folder.is_empty() && j.folder == folder).map(|(k, _)| k.clone()) else {
            return false;
        };
        match res {
            Ok((id, engine_name)) => {
                let path = std::path::Path::new(folder);
                let (popup, options) = crx::manifest_pages(path);
                let (version, icon, warnings) = crx::manifest_extras(path);
                let name = crx::display_name(path, engine_name);
                // older versions of the same extension: the engine kept only
                // the newest; their folders go
                for old in self.extensions.iter().filter(|e| e.id == *id && e.folder != folder) {
                    if !old.folder.is_empty() && old.folder.starts_with(&*crx::ext_dir().to_string_lossy()) {
                        let _ = std::fs::remove_dir_all(&old.folder);
                    }
                }
                self.extensions.retain(|e| e.id != *id && e.folder != folder);
                self.extensions.push(crx::ExtInfo {
                    id: id.clone(),
                    name: name.clone(),
                    folder: folder.to_string(),
                    popup,
                    options,
                    enabled: true,
                    version: version.clone(),
                    store: webstore::valid_id(&key),
                    icon,
                    warnings,
                });
                crx::save_registry(&self.extensions);
                if webstore::valid_id(&key) && key != *id {
                    log("[ext] note: the engine gave the extension another id than the store's");
                }
                if let Some(j) = self.ext_jobs.get_mut(&key) {
                    j.name = name;
                }
                let ms = self.ext_jobs.get(&key).and_then(|j| j.started).map(|t| t.elapsed().as_millis()).unwrap_or(0);
                log(&format!("[ext] extension added to this profile (version {version}, {ms} ms from the click)"));
                self.ext_finish(&key, Ok(()), None);
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(folder);
                log(&format!("[ext] the engine refused the unpacked extension: {}", crate::forensics::scrub(&webstore::no_ids(e))));
                let fa = fa_err(e);
                self.ext_finish(&key, Err(e.clone()), Some((format!("The engine refused this extension: {e}"), fa)));
            }
        }
        true
    }

    fn ext_finish(&mut self, key: &str, res: Result<(), String>, msg: Option<(String, String)>) {
        let fa = self.ui_fa();
        let Some(j) = self.ext_jobs.get_mut(key) else { return };
        j.stage = if res.is_ok() { "done" } else { "error" };
        if let Some(m) = msg {
            j.msg = m;
        }
        j.result = Some(res.clone());
        let (tab, seq, name, upd) = (j.tab, j.complete_seq, j.name.clone(), j.update);
        j.complete_seq = 0;
        if let (Some(t), true) = (tab, seq != 0) {
            let err = res.as_ref().err().cloned().unwrap_or_default();
            self.ext_reply(t, seq, json!({ "err": err }));
        }
        if upd {
            let ver = self.extensions.iter().find(|e| e.id == key).map(|e| e.version.clone()).unwrap_or_default();
            let t = match (&res, fa) {
                (Ok(()), false) => format!("{name} updated to {ver}"),
                (Ok(()), true) => format!("«{name}» به نسخهٔ {ver} به‌روز شد"),
                (Err(e), false) => format!("{name} could not be updated: {e}"),
                (Err(_), true) => format!("«{name}» به‌روز نشد؛ نسخهٔ قبلی می‌ماند"),
            };
            log(&format!("[ext] update {}", if res.is_ok() { "installed".to_string() } else { format!("failed: {}", crate::forensics::scrub(&webstore::no_ids(res.as_ref().err().map(|s| s.as_str()).unwrap_or("")))) }));
            self.toast(&t);
            self.ext_jobs.remove(key);
        } else if self.ext_ask.as_deref() == Some(key) {
            self.ext_push_dialog();
        } else {
            let t = match (&res, fa) {
                (Ok(()), false) => format!("{name} added to Lemon"),
                (Ok(()), true) => format!("«{name}» به لیمو اضافه شد"),
                (Err(_), false) => format!("{name} could not be added: open Extensions for details"),
                (Err(_), true) => format!("«{name}» اضافه نشد"),
            };
            self.toast(&t);
            // a finished job nobody looks at
            if res.is_ok() {
                self.ext_jobs.remove(key);
            }
        }
        self.ext_push_store(true);
        self.push_state();
    }

    /// 0.4.11: ask the update service about every store extension that is
    /// on (manual: from the button; tells the result either way).
    pub(crate) fn ext_check_updates(&mut self, manual: bool) {
        let list: Vec<(String, String)> = self
            .extensions
            .iter()
            .filter(|e| e.store && e.enabled && webstore::valid_id(&e.id) && !self.ext_jobs.contains_key(&e.id))
            .map(|e| (e.id.clone(), if e.version.is_empty() { "0".into() } else { e.version.clone() }))
            .collect();
        if list.is_empty() {
            if manual {
                self.toast(if self.ui_fa() { "افزونه‌ای از Chrome Web Store برای به‌روزرسانی نیست" } else { "No Chrome Web Store extensions to update" });
            }
            return;
        }
        self.settings.ext_update_at = crate::now_ms();
        self.settings.save();
        log(&format!("[ext] checking {} extension(s) for updates{}", list.len(), if manual { " (button)" } else { "" }));
        webstore::check_updates(list, manual, self.bridge_port, self.proxy.clone());
        if manual {
            self.toast(if self.ui_fa() { "در حال بررسی به‌روزرسانی افزونه‌ها…" } else { "Checking extensions for updates…" });
        }
    }

    pub(crate) fn on_ext_updates(&mut self, manual: bool, res: Result<Vec<webstore::Avail>, String>) {
        let fa = self.ui_fa();
        match res {
            Err(e) => {
                log(&format!("[ext] {}", crate::forensics::scrub(&e)));
                if manual {
                    self.toast(if fa { "بررسی به‌روزرسانی انجام نشد؛ اینترنت یا پروکسی را بررسی کنید" } else { "Could not check for updates; check the connection or proxy" });
                }
            }
            Ok(list) if list.is_empty() => {
                log("[ext] all extensions are up to date");
                if manual {
                    self.toast(if fa { "همهٔ افزونه‌ها به‌روز هستند" } else { "All extensions are up to date" });
                }
            }
            Ok(list) => {
                log(&format!("[ext] {} update(s) available", list.len()));
                for a in list {
                    let Some(e) = self.extensions.iter().find(|e| e.id == a.id && e.enabled) else { continue };
                    if self.ext_jobs.contains_key(&a.id) {
                        continue;
                    }
                    let job = ExtJob {
                        id: a.id.clone(),
                        name: e.name.clone(),
                        icon: e.icon.clone(),
                        stage: "busy",
                        asked: true,
                        update: true,
                        report: webstore::analyze_text(&std::fs::read_to_string(std::path::Path::new(&e.folder).join("manifest.json")).unwrap_or_default()),
                        started: Some(std::time::Instant::now()),
                        ..Default::default()
                    };
                    self.ext_jobs.insert(a.id.clone(), job);
                    webstore::start_update(a, self.bridge_port, self.proxy.clone());
                }
            }
        }
    }

    /// 0.4.11: the menu of an extension's toolbar button (and the panel)
    pub(crate) fn ext_menu_act(&mut self, id: &str, act: &str) {
        let Some(e) = self.ext_by_id(id).cloned() else { return };
        match act {
            "ext_open" => {
                let _ = self.ui.evaluate_script(&format!("window.__extOpen&&window.__extOpen({})", serde_json::Value::String(e.id.clone())));
            }
            "ext_options" => {
                if !e.options.is_empty() {
                    self.open_tab(format!("chrome-extension://{}/{}", e.id, e.options.trim_start_matches('/')), true);
                }
            }
            "ext_side" => {
                let side = crx::side_panel(std::path::Path::new(&e.folder));
                if !side.is_empty() {
                    self.open_tab(format!("chrome-extension://{}/{}", e.id, side.trim_start_matches('/')), true);
                }
            }
            "ext_pin" | "ext_unpin" => {
                let mut l = self.settings.ext_unpinned.clone();
                l.retain(|x| x != id);
                if act == "ext_unpin" {
                    l.push(id.to_string());
                }
                self.patch_settings(&json!({ "ext_unpinned": l }));
                self.push_state();
            }
            "ext_keys" => {
                let _ = self.ui.evaluate_script("window.__open('settings','shortcuts')");
            }
            "ext_store" => {
                if webstore::valid_id(id) {
                    self.open_tab(webstore::detail_url(id), true);
                }
            }
            "ext_update" => self.ext_check_updates(true),
            "ext_off" => {
                #[cfg(windows)]
                crate::win::extension_action(&self.ui, id, Some(false), self.proxy.clone());
                if let Some(x) = self.extensions.iter_mut().find(|x| x.id == id) {
                    x.enabled = false;
                }
                crx::save_registry(&self.extensions);
                self.push_state();
            }
            "ext_manage" => {
                let _ = self.ui.evaluate_script("window.__open('ext')");
            }
            "ext_remove" => {
                self.remove_extension(id);
                self.ext_push_store(true);
            }
            _ => {}
        }
    }

    /// Remove from the engine, the registry and the disk.
    pub(crate) fn remove_extension(&mut self, id: &str) {
        #[cfg(windows)]
        crate::win::extension_action(&self.ui, id, None, self.proxy.clone());
        let dir = crx::ext_dir();
        for e in self.extensions.iter().filter(|e| e.id == id) {
            // only folders Lemon owns
            if !e.folder.is_empty() && std::path::Path::new(&e.folder).starts_with(&dir) {
                let _ = std::fs::remove_dir_all(&e.folder);
            }
        }
        self.extensions.retain(|e| e.id != id);
        crx::save_registry(&self.extensions);
        self.ext_jobs.remove(id);
        log("[ext] extension removed");
        self.push_state();
    }
}

/// Registry entries whose folder moved with Lemon's data folder: point
/// them at the same folder name under the current extensions folder.
pub fn fix_moved_folders(list: &mut [crx::ExtInfo]) -> bool {
    let dir = crx::ext_dir();
    let mut changed = false;
    for e in list.iter_mut() {
        if e.folder.is_empty() || std::path::Path::new(&e.folder).join("manifest.json").exists() {
            continue;
        }
        if let Some(name) = std::path::Path::new(&e.folder).file_name() {
            let n = dir.join(name);
            if n.join("manifest.json").exists() {
                e.folder = n.to_string_lossy().to_string();
                changed = true;
            }
        }
    }
    changed
}


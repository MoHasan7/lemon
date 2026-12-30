//! 0.4.4: Settings › Storage, the low-disk guard and "recovering" mode, on
//! the App side (storage.rs has the folder logic).

use crate::{App, UserEvent, log, phase, since_start, storage, store};
use std::time::Instant;

fn mb(b: u64) -> String {
    if b >= 1_073_741_824 { format!("{:.1} GB", b as f64 / 1_073_741_824.0) } else { format!("{} MB", b / 1_048_576) }
}

impl App {
    /// Free disk and commit, measured on a worker.
    pub(crate) fn check_space(&mut self, force_toast: bool) {
        self.last_space_check = Instant::now();
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let sp = storage::space();
            let mut j = sp.json();
            j["force"] = serde_json::json!(force_toast);
            let _ = p.send_event(UserEvent::Space(sp.level(), j, sp.summary()));
        });
    }

    pub(crate) fn on_space(&mut self, level: u8, json: serde_json::Value, line: String) {
        let force = json["force"].as_bool().unwrap_or(false);
        if level != self.space_level {
            log(&format!("[storage] free space changed: {line}"));
        }
        self.space_level = level;
        self.space_json = json.clone();
        if level == 0 {
            self.space_warned = 0;
        } else if level > self.space_warned || (force && self.space_warned == 0) {
            self.space_warned = level;
            let gb = |k: &str| json[k].as_u64().unwrap_or(0) as f64 / 1_073_741_824.0;
            // 0.4.5: name the drive that is actually short
            let (dk, fk) = if json["data_free"].as_u64().unwrap_or(u64::MAX) < json["sys_free"].as_u64().unwrap_or(u64::MAX) { ("data_drive", "data_free") } else { ("sys_drive", "sys_free") };
            let drive = json[dk].as_str().unwrap_or("C:").to_string();
            let gb = |k: &str| gb(if k == "sys_free" { fk } else { k });
            let text = if self.ui_fa() {
                if level == 2 {
                    format!("درایو {drive} تقریباً پر است ({:.1} گیگابایت). ممکن است صفحه‌ها با «کمبود حافظه» بسته شوند. تنظیمات › فضای ذخیره‌سازی", gb("sys_free"))
                } else {
                    format!("جای خالی درایو {drive} کم است ({:.1} گیگابایت). تنظیمات › فضای ذخیره‌سازی", gb("sys_free"))
                }
            } else if level == 2 {
                format!("{drive} is almost full ({:.1} GB free): pages may crash with \"out of memory\". Settings › Storage", gb("sys_free"))
            } else {
                format!("Low disk space on {drive} ({:.1} GB free). Settings › Storage", gb("sys_free"))
            };
            self.toast(&text);
        }
        self.push_state();
    }

    pub(crate) fn end_recovering(&mut self) {
        if !self.recovering {
            return;
        }
        self.recovering = false;
        let title = if self.profile.id == "default" { "Lemon".to_string() } else { format!("Lemon - {}", self.profile.name) };
        self.window.set_title(&title);
        phase("startup", "recovered (first page has content)", since_start());
        self.push_state();
    }

    fn send_storage(&self, v: serde_json::Value) {
        let js = format!("window.__storage&&window.__storage({})", v);
        let _ = self.ui.evaluate_script(&js);
    }

    pub(crate) fn on_storage_event(&mut self, v: serde_json::Value) {
        self.send_storage(v);
    }

    /// (bytes, before?) of the engine cache, measured on a worker.
    pub(crate) fn on_cache_measured(&mut self, bytes: u64, before: bool) {
        if before {
            self.cache_before = Some(bytes);
            #[cfg(windows)]
            {
                let now = store::now() as f64 + 60.0;
                if !crate::winx::clear_data(&self.ui, &["cache".to_string()], 0.0, now, self.proxy.clone()) {
                    self.cache_before = None;
                    self.toast("This WebView2 runtime can't clear the cache; Lemon deletes it at the next start");
                    let _ = std::fs::write(storage::root().join("prune-cache.flag"), b"1");
                }
            }
            return;
        }
        let was = self.cache_before.take().unwrap_or(bytes);
        let freed = was.saturating_sub(bytes);
        log(&format!("[storage] cache cleared: {} -> {} ({} freed)", mb(was), mb(bytes), mb(freed)));
        let text = if self.ui_fa() { format!("کش پاک شد: {} آزاد شد", mb(freed)) } else { format!("Cache cleared: {} freed", mb(freed)) };
        self.toast(&text);
        // what the engine still holds open is deleted at the next start
        if bytes > 64 * 1_048_576 {
            let _ = std::fs::write(storage::root().join("prune-cache.flag"), bytes.to_string());
        }
        self.storage_info();
    }

    /// Called when the engine reports that browsing data was cleared.
    pub(crate) fn cache_cleared(&mut self) -> bool {
        if self.cache_before.is_none() {
            return false;
        }
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let after = storage::cache_size(&storage::root());
            let _ = p.send_event(UserEvent::CacheMeasured(after, false));
        });
        true
    }

    pub(crate) fn storage_info(&self) {
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = p.send_event(UserEvent::Storage(storage::breakdown()));
        });
    }

    pub(crate) fn on_ui_storage(&mut self, cmd: &str, _v: &serde_json::Value) -> bool {
        match cmd {
            "storageInfo" => self.storage_info(),
            "storageOpen" => {
                #[cfg(windows)]
                let _ = crate::winx::open_folder(&storage::root().display().to_string());
            }
            "storageVm" => storage::open_virtual_memory(),
            "storageCleanup" => storage::open_disk_cleanup(),
            "storageWin" => storage::open_storage_settings(),
            "storageClearCache" => {
                if self.cache_before.is_some() {
                    return true;
                }
                let p = self.proxy.clone();
                std::thread::spawn(move || {
                    let before = storage::cache_size(&storage::root());
                    let _ = p.send_event(UserEvent::CacheMeasured(before, true));
                });
            }
            #[cfg(windows)]
            "storagePick" => {
                let start = storage::root().parent().map(|p| p.display().to_string()).unwrap_or_default();
                let title = if self.ui_fa() { "پوشهٔ داده‌های لیمو" } else { "Folder for Lemon's data" };
                if let Some(dir) = crate::winx::pick_folder(&self.window, &start, title) {
                    let to = storage::target_for(std::path::Path::new(&dir));
                    self.move_data_to(to);
                }
            }
            "storageDefault" => self.move_data_to(storage::default_dir()),
            _ => return false,
        }
        true
    }

    /// Check, confirm, then close Lemon and let the next start move the data.
    fn move_data_to(&mut self, to: std::path::PathBuf) {
        if let Some(why) = storage::check_target(&to) {
            self.toast(&why);
            return;
        }
        if self.secondary || !storage::other_lemons(None).is_empty() {
            self.toast("Close the other Lemon windows (all profiles) first · اول پنجره‌های دیگر لیمو را ببندید");
            return;
        }
        let root = storage::root();
        let used = storage::tree_size(&root, true);
        let free = storage::free_space(&to).map(|f| f.0).unwrap_or(u64::MAX);
        if free < used + 64 * 1_048_576 {
            self.toast(&format!("Not enough space there: {} needed, {} free · جای کافی نیست", mb(used + 64 * 1_048_576), mb(free)));
            return;
        }
        let text = format!(
            "داده‌های لیمو ({} بدون کش) به این پوشه منتقل شوند؟\n{}\n\nلیمو بسته می‌شود، داده‌ها با پنجرهٔ پیشرفت ویندوز کپی و بررسی می‌شوند، پوشهٔ قبلی فقط پس از موفقیت پاک می‌شود و لیمو دوباره باز می‌شود. کش منتقل نمی‌شود.\n\nMove Lemon's data ({} without cache) here? Lemon closes, copies and verifies it, deletes the old folder only after success, and opens again.",
            mb(used),
            to.display(),
            mb(used)
        );
        if storage::ask(&text, storage::Kind::YesNo) != storage::Answer::Yes {
            return;
        }
        if let Err(e) = storage::request_move(&to) {
            self.toast(&format!("Could not start the move: {e}"));
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        self.save_session();
        if self.data_loaded {
            self.history.save();
        }
        log(&format!("[storage] closing to move the data folder to {}", to.display()));
        let spawned = std::process::Command::new(exe)
            .arg("--move-data")
            .arg(std::process::id().to_string())
            .arg("--profile")
            .arg(&self.profile.id)
            .spawn();
        if spawned.is_err() {
            let _ = std::fs::remove_file(storage::root().join("move.json"));
            self.toast("Could not restart Lemon to move the data");
            return;
        }
        store::unregister_window();
        { crate::log_flush(300); std::process::exit(0); }
    }
}

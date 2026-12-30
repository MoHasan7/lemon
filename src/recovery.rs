//! 0.4.2: first paint, engine process failures, liveness checks and the
//! window material at run time.
//!
//! In 0.4.1 nothing listened to WebView2's ProcessFailed event: after a
//! renderer, GPU or browser process failure the views stayed white (the
//! user saw a fully white "Lemon - work" window after a download from AI
//! Studio). Now every failure is logged with its kind, reason, exit code,
//! process description and frame origins, and the window recovers.

use crate::{
    apply_material, fatal, forensics, log, now_ms, phase, since_start, store, theme_solid, ui_html, App, UserEvent,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static FIRST_PAINT: AtomicBool = AtomicBool::new(false);

pub fn ev_name(ev: &UserEvent) -> &'static str {
    match ev {
        UserEvent::Ui(_) => "chrome message",
        UserEvent::Content(..) => "page message",
        UserEvent::Title(..) => "title",
        UserEvent::Load(..) => "page load",
        UserEvent::OpenTab(..) => "open tab",
        UserEvent::Download(..) => "download",
        UserEvent::ProcFailed(..) => "engine process failure",
        UserEvent::Later(w) => w,
        UserEvent::EngineLoaded(..) => "ad-block engine loaded",
        UserEvent::AdblockReady(_) => "ad-block engine rebuilt",
        UserEvent::DataLoaded(..) => "history loaded",
        UserEvent::Procs(_) => "process list",
        UserEvent::PerfProcs(_) | UserEvent::PerfTab(..) => "performance report",
        UserEvent::Update(_) => "updater",
        UserEvent::Dropped(_) => "files dropped",
        UserEvent::Ping => "ping",
        UserEvent::Commit(..) => "commit level",
        UserEvent::Guard(_) => "memory guard",
        UserEvent::GuardProcs(_) => "process map",
        _ => "other event",
    }
}

fn error_page(url: &str, why: &str, oom: bool) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let (title, en, fa) = if oom {
        (
            "This page ran out of memory",
            "Its renderer process asked Windows for more memory than it could get (a page building a big file in memory, such as a zip export, does this). Close other heavy tabs or programs, then reload. Unsaved work in the page is lost.",
            "حافظهٔ این صفحه تمام شد (مثلاً هنگام ساختن یک فایل zip بزرگ داخل صفحه). زبانه‌ها یا برنامه‌های سنگین دیگر را ببندید و دوباره بارگذاری کنید.",
        )
    } else {
        ("This page stopped", "", "این صفحه چند بار پشت سر هم متوقف شد. برای بارگذاری دوباره روی Reload بزنید.")
    };
    format!(
        r#"<!doctype html><meta charset=utf-8><title>{title}</title><body style="font:15px system-ui;background:#0E1A13;color:#EEF7E8;display:grid;place-items:center;height:100vh;margin:0"><div style="max-width:480px;text-align:center;padding:20px"><div style="font-size:42px">&#127819;</div><h2>{title}</h2><p style="color:#8FAE9A">{} &middot; {}</p><p style="color:#8FAE9A">{en}</p><p style="color:#8FAE9A" dir="rtl">{fa}</p><p><a href="{}" style="display:inline-block;padding:10px 22px;border-radius:14px;background:#C7F24E;color:#0B0B12;text-decoration:none;font-weight:700">Reload &middot; بارگذاری دوباره</a></p></div>"#,
        esc(&forensics::host(url)),
        esc(why),
        esc(url)
    )
}

impl App {
    pub(crate) fn on_painted(&mut self, id: u64) {
        let Some(i) = self.index_of(id) else { return };
        if self.tabs[i].hooks.painted.replace(true) {
            return;
        }
        // 0.4.8: the page has drawn, so the view's own canvas goes back to
        // white, as in Chrome. The theme colour (0.4.2, against the white
        // flash) stayed for the tab's whole life before, and a page that
        // paints no background of its own (as.com around its content
        // column) showed it as a dark frame.
        if let Some(v) = &self.tabs[i].view {
            let _ = v.set_background_color(crate::PAGE_CANVAS);
        }
        if !FIRST_PAINT.swap(true, Ordering::Relaxed) {
            phase("startup", "first page has content (DOMContentLoaded)", since_start());
            // 0.4.9: how much of that was the page itself: his 15-59 s
            // "first page" times on 0.4.7/0.4.8 mostly started with a
            // Settings tab in front (no page at start), so the clock ran
            // until another tab was picked
            let built = self.tabs[i].hooks.built.get();
            log(&format!(
                "[startup] that page's view was built at {built} ms ({}): the page itself took {} ms; commit free {}",
                if i == self.active { "tab in front" } else { "tab in split view" },
                since_start().saturating_sub(built),
                crate::forensics::commit_short()
            ));
        }
        if self.recovering {
            self.end_recovering();
        }
        self.layout();
    }

    fn tab_label(&self, id: u64) -> String {
        if id == 0 {
            return "chrome".into();
        }
        match self.index_of(id) {
            Some(i) => format!("tab #{i} {}", forensics::host(&self.tabs[i].url)),
            None => format!("closed tab {id}"),
        }
    }

    /// 0.4.3: what the log needs to explain a failure when the engine gives
    /// no frame list (runtimes before 159.0.4399): the tab's state, the
    /// other tabs of the same site (the same renderer is likely), active
    /// downloads, Lemon's last memory reading and the machine's memory.
    fn fail_context(&self, id: u64) -> String {
        let Some(i) = self.index_of(id) else { return String::new() };
        let t = &self.tabs[i];
        let split_idx = self.split.and_then(|s| self.index_of(s));
        let visible = i == self.active || Some(i) == split_idx;
        let site = crate::blocker::site_key(&t.url);
        let same: Vec<String> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(j, o)| *j != i && o.view.is_some() && crate::blocker::site_key(&o.url) == site)
            .map(|(j, o)| format!("#{j} {}{}", forensics::host(&o.url), if j == self.active { " (visible)" } else { "" }))
            .collect();
        let dl = self.downloads.iter().filter(|d| d.tab == id && (d.state == "progress" || d.state == "asking")).count();
        let last = self.store.samples.last().map(|s| format!("Lemon {:.0} MB", s.total_mb)).unwrap_or_default();
        format!(
            " · {} {}{} · same-site tabs with a page: [{}] · downloads running in it: {dl} · {last} · {} · one process per site {}",
            if visible { "visible" } else { "hidden" },
            match t.state() { crate::TabState::Live => "live", crate::TabState::Frozen => "frozen", crate::TabState::Discarded => "discarded" },
            if t.low { ", memory target Low" } else { "" },
            same.join(", "),
            forensics::system_memory(),
            if self.engine_args.contains("--process-per-site") { "on" } else { "off" },
        )
    }

    pub(crate) fn on_proc_failed(&mut self, id: u64, kind: i32, reason: i32, exit: i32, desc: &str, frames: &str) {
        // 0.4.9: a hidden tab whose page the memory guard ended: the view is
        // kept (no close while memory is short) and loads again when picked
        if kind == 1 && id != 0 {
            if let Some(i) = self.index_of(id) {
                let split_idx = self.split.and_then(|s| self.index_of(s));
                let visible = i == self.active || Some(i) == split_idx;
                if !visible && (crate::memguard::was_killed(id) || self.tabs[i].hooks.dead.get() || exit as u32 == 0x4C4D_4E00) {
                    let t = &mut self.tabs[i];
                    t.hooks.dead.set(true);
                    t.frozen = false;
                    t.low = false;
                    t.loading = false;
                    log(&format!("[memory] tab #{id}: its page process ended by the memory guard (asleep until picked)"));
                    self.push_state();
                    return;
                }
            }
        }
        let code = match exit as u32 {
            0xE000_0008 => " = Chromium out-of-memory exception",
            0xC000_0005 => " = access violation",
            0xC000_0409 => " = stack buffer overrun / fast fail",
            _ => "",
        };
        forensics::event(
            "engine",
            &format!(
                "{} reason {} exit {} (0x{:08X}{code}) process '{}' in {} frames [{}]{}",
                forensics::failed_kind(kind),
                forensics::failed_reason(reason),
                exit,
                exit as u32,
                desc,
                self.tab_label(id),
                if frames.is_empty() { "not reported by this runtime" } else { frames },
                format!("{} · {}", self.fail_context(id), crate::storage::space_line())
            ),
        );
        match kind {
            // the whole engine is gone: every view is dead
            0 => self.relaunch_after_engine_crash(exit as u32 == 0xE000_0008),
            // a renderer ended
            1 => {
                if id == 0 {
                    self.reload_chrome("chrome renderer ended");
                    return;
                }
                let Some(i) = self.index_of(id) else { return };
                let split_idx = self.split.and_then(|s| self.index_of(s));
                let visible = i == self.active || Some(i) == split_idx;
                let now = now_ms();
                let (n, first) = self.tabs[i].hooks.crashes.get();
                let (n, first) = if now.saturating_sub(first) > 60_000 { (1, now) } else { (n + 1, first) };
                self.tabs[i].hooks.crashes.set((n, first));
                // 0.4.5: a renderer that ran out of memory means commit is
                // short for everyone: give back what the other background
                // tabs and helper views hold, so a Reload / retry has room
                // (Chrome's browser process does the same trade at a commit
                // failure by terminating a background renderer)
                let freed = if reason == 5 { self.free_memory("a page ran out of memory", false) } else { 0 };
                if !visible && self.commit_level >= 1 {
                    // 0.4.9: memory is short: keep the dead view (closing it
                    // now can block this thread); it loads again when picked
                    let t = &mut self.tabs[i];
                    t.hooks.dead.set(true);
                    t.frozen = false;
                    t.low = false;
                    t.loading = false;
                    self.push_state();
                    return;
                }
                if !visible {
                    // a hidden tab simply loses its page; it loads again when picked
                    let t = &mut self.tabs[i];
                    t.view = None;
                    t.frozen = false;
                    t.low = false;
                    t.loading = false;
                    self.push_state();
                    return;
                }
                let url = self.tabs[i].url.clone();
                // 0.4.3: out of memory: no automatic reload (the page would
                // rebuild the same big data and fail again, and the user's
                // unsaved work is gone anyway); a page that says what
                // happened, with a one-click Reload that restores the address
                if reason == 5 {
                    if self.tabs[i].view.is_none() {
                        self.ensure_view(i);
                    }
                    if let Some(v) = &self.tabs[i].view {
                        let _ = v.load_html(&error_page(&url, "out of memory", true));
                        self.tabs[i].hooks.painted.set(true);
                    }
                    self.layout();
                    let (free, _) = crate::lean::commit_now();
                    let free_mb = if free == u64::MAX { 0 } else { free / 1_048_576 };
                    let text = match (self.ui_fa(), freed) {
                        (true, 0) => format!("حافظهٔ این صفحه تمام شد (حافظهٔ آزاد ویندوز: {free_mb} MB). برنامه‌های سنگین (مثلاً Chrome) را ببندید و «بارگذاری دوباره» را بزنید."),
                        (true, n) => format!("حافظهٔ این صفحه تمام شد. لیمو {n} زبانهٔ دیگر را خواباند تا جا باز شود (آزاد: {free_mb} MB). «بارگذاری دوباره» را بزنید و دوباره امتحان کنید."),
                        (false, 0) => format!("This page ran out of memory (Windows has {free_mb} MB free). Close heavy programs such as Chrome, then press Reload."),
                        (false, n) => format!("This page ran out of memory. Lemon put {n} other tabs to sleep to make room ({free_mb} MB free now). Press Reload and try again."),
                    };
                    self.toast(&text);
                    self.push_state();
                    return;
                }
                if n <= 2 {
                    // a fresh view (new controller), as if the tab was reopened
                    self.tabs[i].view = None;
                    self.ensure_view(i);
                    self.layout();
                    self.toast(&format!("The page stopped ({}); reloaded it", forensics::failed_reason(reason).to_lowercase()));
                } else if let Some(v) = &self.tabs[i].view {
                    let _ = v.load_html(&error_page(&url, forensics::failed_reason(reason), false));
                    self.tabs[i].hooks.painted.set(true);
                    self.layout();
                }
                self.push_state();
            }
            // a renderer stopped answering
            2 => {
                if id == 0 {
                    self.reload_chrome("chrome renderer not responding");
                    return;
                }
                let Some(i) = self.index_of(id) else { return };
                let n = self.tabs[i].hooks.unresponsive.get() + 1;
                self.tabs[i].hooks.unresponsive.set(n);
                let visible = i == self.active || self.split == Some(id);
                if n == 1 {
                    self.toast("This page is not responding. Lemon reloads it if it stays stuck");
                } else if n >= 4 && visible {
                    self.tabs[i].hooks.unresponsive.set(0);
                    self.tabs[i].view = None;
                    self.ensure_view(i);
                    self.layout();
                    self.toast("The page was stuck; reloaded it");
                    self.push_state();
                }
            }
            // the graphics process ended: the engine starts a new one, but
            // the views can stay blank (white) until they are shown again
            6 => {
                let now = Instant::now();
                self.gpu_fails.retain(|t| now.duration_since(*t) < Duration::from_secs(600));
                self.gpu_fails.push(now);
                self.later("gpu_kick", 800);
                if self.gpu_fails.len() == 3 {
                    self.toast("The graphics process restarted 3 times. If pages go blank, try Settings › Disable GPU");
                }
            }
            _ => {}
        }
    }

    /// Re-show every visible view so it gets a new surface from the new
    /// graphics process.
    pub(crate) fn gpu_kick(&mut self) {
        let _ = self.ui.set_visible(false);
        let _ = self.ui.set_visible(true);
        let split_idx = self.split.and_then(|s| self.index_of(s));
        for (i, t) in self.tabs.iter().enumerate() {
            if i == self.active || Some(i) == split_idx {
                if let Some(v) = &t.view {
                    let _ = v.set_visible(false);
                }
            }
        }
        self.layout();
        log("[engine] views re-shown after the graphics process restart");
    }

    pub(crate) fn reload_chrome(&mut self, why: &str) {
        if self.ui_reloads >= 5 {
            log(&format!("[engine] chrome not reloaded ({why}): already reloaded 5 times"));
            return;
        }
        self.ui_reloads += 1;
        forensics::event("engine", &format!("reloading the chrome page ({why})"));
        let _ = self.ui.load_html(&ui_html());
        self.ui_pong = Instant::now();
    }

    /// The browser process ended: no view can come back in this process.
    /// Save, start a new Lemon that waits for this one, and end.
    fn relaunch_after_engine_crash(&mut self, oom: bool) {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if ONCE.swap(true, Ordering::Relaxed) {
            return;
        }
        if self.secondary {
            log("[engine] engine ended; this second window closes (the main window restarts Lemon)");
            store::unregister_window();
            { crate::log_flush(300); std::process::exit(0); }
        }
        self.save_session();
        if self.data_loaded {
            self.history.save();
        }
        // 0.4.9: the next start keeps the busiest page's tab asleep
        if oom {
            let host = crate::memguard::suspect_host();
            crate::memguard::write_marker("engine", &host);
        }
        // 0.4.4: with the disk or commit critically low a blind restart would
        // most likely crash again (his 0.4.3 log: browser process
        // 0xE0000008 with C: full, then a 40 s restart); explain instead
        let sp = crate::storage::space();
        if sp.level() >= 2 {
            log(&format!("[engine] not restarting blindly: {}", sp.summary()));
            let text = format!(
                "موتور مرورگر به خاطر کمبود حافظه بسته شد.\n\n{}\n\nYes: لیمو دوباره باز شود · Restart Lemon now\nNo: بستن لیمو و باز کردن تنظیمات حافظهٔ مجازی · Close Lemon and open the virtual memory settings",
                crate::storage::low_disk_text(&sp)
            );
            if crate::storage::ask(&text, crate::storage::Kind::YesNo) != crate::storage::Answer::Yes {
                crate::storage::open_virtual_memory();
                { crate::log_flush(300); std::process::exit(0); }
            }
        }
        let again = std::env::args().any(|a| a == "--after-crash") && since_start() < 30_000;
        if again {
            fatal("The browser engine stopped again right after starting.\n\nOpen Lemon again; if it keeps happening, turn on Settings › Disable GPU and send lemon.log.");
            { crate::log_flush(300); std::process::exit(1); }
        }
        forensics::event("engine", if oom { "restarting Lemon after the engine ran out of memory (lean engine switches)" } else { "restarting Lemon after the engine ended" });
        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = std::process::Command::new(exe);
            // 0.4.5: after an out-of-memory engine exit the next engine
            // starts lean (no spare renderer, no back-forward cache)
            if oom {
                cmd.arg("--lean");
            }
            let _ = cmd
                .arg("--after-crash")
                .arg(std::process::id().to_string())
                .arg("--profile")
                .arg(&self.profile.id)
                .spawn();
        }
        { crate::log_flush(300); std::process::exit(0); }
    }

    /// Every tick (5 s): is the chrome page alive? A white chrome after an
    /// engine problem shows up here; after 30 s of silence it is reloaded.
    pub(crate) fn check_chrome_alive(&mut self) {
        // 0.4.9: a long gap since the last check means Windows slept (or
        // this thread was stuck): start counting again instead of
        // reporting "not answered for 3421 s" and reloading the chrome
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now = since_start();
        let prev = LAST.swap(now, Ordering::Relaxed);
        if prev != 0 && now.saturating_sub(prev) > 30_000 {
            self.ui_pong = Instant::now();
            self.ui_ping = Instant::now() - Duration::from_secs(10);
        }
        if !self.shown || self.window.is_minimized() || !self.window.is_visible() {
            self.ui_pong = Instant::now();
            return;
        }
        let silent = self.ui_pong.elapsed();
        if silent >= Duration::from_secs(15) && !self.ui_hang_logged {
            self.ui_hang_logged = true;
            forensics::event("hang", &format!("chrome page has not answered for {} s; {}", silent.as_secs(), self.snapshot()));
        }
        if silent >= Duration::from_secs(30) {
            self.ui_hang_logged = false;
            self.reload_chrome("chrome page silent for 30 s");
            return;
        }
        if self.ui_ping.elapsed() >= Duration::from_millis(4500) {
            self.ui_ping = Instant::now();
            let _ = self.ui.evaluate_script(r#"window.ipc&&window.ipc.postMessage('{"cmd":"pong"}')"#);
        }
    }

    /// One line on the state, for hang reports (hosts only).
    pub(crate) fn snapshot(&self) -> String {
        let live = self.tabs.iter().filter(|t| t.view.is_some()).count();
        let active = self.tabs.get(self.active).map(|t| forensics::host(&t.url)).unwrap_or_default();
        format!("{} tabs, {live} live, active {active}, material {}, {}", self.tabs.len(), self.material, forensics::system_memory())
    }

    /// Windows 11 + glass_auto: Mica off on battery / battery saver, back on mains.
    pub(crate) fn check_power(&mut self) {
        if self.last_power_check.elapsed() < Duration::from_secs(60) {
            return;
        }
        self.last_power_check = Instant::now();
        let (battery, saver) = forensics::power();
        let want = if battery || saver { "solid" } else { "mica" };
        if want == self.material {
            return;
        }
        let m = apply_material(&self.window, &self.settings, self.win_build);
        if m != self.material {
            log(&format!("[look] window material {} -> {m}", self.material));
            self.set_material(m);
        }
    }

    pub(crate) fn set_material(&mut self, m: &'static str) {
        self.material = m;
        let bg = if m == "mica" { (0, 0, 0, 0) } else { theme_solid(&self.settings.theme) };
        let _ = self.ui.set_background_color(bg);
        self.push_state();
    }
}

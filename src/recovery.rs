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
        _ => "other event",
    }
}

fn error_page(url: &str, why: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    format!(
        r#"<!doctype html><meta charset=utf-8><title>Page stopped</title><body style="font:15px system-ui;background:#0E1A13;color:#EEF7E8;display:grid;place-items:center;height:100vh;margin:0"><div style="max-width:460px;text-align:center;padding:20px"><div style="font-size:42px">&#127819;</div><h2>This page stopped</h2><p style="color:#8FAE9A">{} &middot; {}</p><p style="color:#8FAE9A" dir="rtl">این صفحه چند بار پشت سر هم متوقف شد. برای بارگذاری دوباره روی Reload بزنید.</p><p><a href="{}" style="display:inline-block;padding:10px 22px;border-radius:14px;background:#C7F24E;color:#0B0B12;text-decoration:none;font-weight:700">Reload</a></p></div>"#,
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
        if !FIRST_PAINT.swap(true, Ordering::Relaxed) {
            phase("startup", "first page has content (DOMContentLoaded)", since_start());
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

    pub(crate) fn on_proc_failed(&mut self, id: u64, kind: i32, reason: i32, exit: i32, desc: &str, frames: &str) {
        forensics::event(
            "engine",
            &format!(
                "{} reason {} exit {} (0x{:08X}) process '{}' in {} frames [{}]",
                forensics::failed_kind(kind),
                forensics::failed_reason(reason),
                exit,
                exit as u32,
                desc,
                self.tab_label(id),
                frames
            ),
        );
        match kind {
            // the whole engine is gone: every view is dead
            0 => self.relaunch_after_engine_crash(),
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
                if n <= 2 {
                    // a fresh view (new controller), as if the tab was reopened
                    self.tabs[i].view = None;
                    self.ensure_view(i);
                    self.layout();
                    self.toast(&format!("The page stopped ({}); reloaded it", forensics::failed_reason(reason).to_lowercase()));
                } else if let Some(v) = &self.tabs[i].view {
                    let _ = v.load_html(&error_page(&url, forensics::failed_reason(reason)));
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
    fn relaunch_after_engine_crash(&mut self) {
        static ONCE: AtomicBool = AtomicBool::new(false);
        if ONCE.swap(true, Ordering::Relaxed) {
            return;
        }
        if self.secondary {
            log("[engine] engine ended; this second window closes (the main window restarts Lemon)");
            store::unregister_window();
            std::process::exit(0);
        }
        self.save_session();
        if self.data_loaded {
            self.history.save();
        }
        let again = std::env::args().any(|a| a == "--after-crash") && since_start() < 30_000;
        if again {
            fatal("The browser engine stopped again right after starting.\n\nOpen Lemon again; if it keeps happening, turn on Settings › Disable GPU and send lemon.log.");
            std::process::exit(1);
        }
        forensics::event("engine", "restarting Lemon after the engine ended");
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe)
                .arg("--after-crash")
                .arg(std::process::id().to_string())
                .arg("--profile")
                .arg(&self.profile.id)
                .spawn();
        }
        std::process::exit(0);
    }

    /// Every tick (5 s): is the chrome page alive? A white chrome after an
    /// engine problem shows up here; after 30 s of silence it is reloaded.
    pub(crate) fn check_chrome_alive(&mut self) {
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

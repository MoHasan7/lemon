//! 0.4.9: the window's side of the memory guard (memguard.rs): what the
//! guard may end, what it ended, the banner, the out-of-memory note at
//! start. Nothing here waits for the engine: the calls on views are the
//! engine's asynchronous ones, and views are only closed when memory is
//! fine again.

use crate::{forensics, log, memguard, now_ms, App};
use std::collections::HashMap;
use std::time::{Duration, Instant};

impl App {
    /// A process map arrived (GetProcessExtendedInfos).
    pub(crate) fn on_guard_procs(&mut self, list: Vec<(u32, u8, Vec<String>, String)>) {
        use crate::telemetry::host_of;
        let tab_hosts: Vec<(u64, String)> = self
            .tabs
            .iter()
            .filter(|t| t.view.is_some() && !t.hooks.dead.get())
            .map(|t| (t.id, host_of(&t.url)))
            .collect();
        let procs = list
            .into_iter()
            .map(|(pid, kind, urls, label)| {
                let hosts: Vec<String> = urls.iter().map(|u| host_of(u)).filter(|h| !h.is_empty()).collect();
                let tabs = if kind == 1 && !hosts.is_empty() {
                    tab_hosts.iter().filter(|(_, h)| hosts.contains(h)).map(|(id, _)| *id).collect()
                } else {
                    vec![]
                };
                memguard::PInfo { pid, kind, label: forensics::host(&label), tabs }
            })
            .collect();
        memguard::set_procs(procs);
        self.guard_sync();
    }

    /// Tell the guard which tabs are on screen and which are protected.
    pub(crate) fn guard_sync(&self) {
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let downloading = self.tabs_downloading();
        let now = now_ms();
        let mut m = HashMap::new();
        for (i, t) in self.tabs.iter().enumerate() {
            let visible = i == self.active || Some(i) == split_idx;
            #[cfg(windows)]
            let audio = t.view.as_ref().is_some_and(crate::win::playing_audio);
            #[cfg(not(windows))]
            let audio = false;
            m.insert(
                t.id,
                memguard::TabFlag {
                    hidden_ms: if visible { 0 } else { now.saturating_sub(t.hidden_since.elapsed().as_millis() as u64).max(1) },
                    soft: (t.pinned && self.settings.keep_pinned_alive) || audio || downloading.contains(&t.id),
                    hard: visible || self.zs_tab_busy(t.id),
                },
            );
        }
        memguard::set_tabs(m);
    }

    /// A fresh process map for the guard, at most every 3 s.
    pub(crate) fn guard_query_soon(&mut self) {
        if self.last_guard_query.elapsed() >= Duration::from_secs(3) {
            self.guard_query_now();
        }
    }

    pub(crate) fn guard_query_now(&mut self) {
        self.last_guard_query = Instant::now();
        #[cfg(windows)]
        crate::win::query_processes_for(&self.env, self.proxy.clone(), true);
    }

    pub(crate) fn on_guard(&mut self, e: memguard::Ev) {
        match e {
            memguard::Ev::Killed(ids, _mb, _why) => {
                let mut n = 0;
                for id in ids {
                    let Some(i) = self.index_of(id) else { continue };
                    let t = &mut self.tabs[i];
                    if t.view.is_some() {
                        t.hooks.dead.set(true);
                        t.frozen = false;
                        t.low = false;
                        t.loading = false;
                        n += 1;
                    }
                }
                if n > 0 {
                    self.push_state();
                }
                self.guard_query_soon();
            }
            memguard::Ev::Warn(free) => {
                self.mem_banner = true;
                let free_mb = free / memguard::MB;
                let _ = self.ui.evaluate_script(&format!("window.__memwarn&&window.__memwarn(true,{free_mb})"));
                log(&format!("[memory] banner shown (commit free {free_mb} MB)"));
                // the visible page trims too (memory target Low for 3 s:
                // the renderer drops caches and collects garbage), at most
                // once a minute
                if self.last_trim.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    self.last_trim = Some(Instant::now());
                    let split_idx = self.split.and_then(|id| self.index_of(id));
                    #[cfg(windows)]
                    for (i, t) in self.tabs.iter().enumerate() {
                        if (i == self.active || Some(i) == split_idx) && !self.zs_tab_busy(t.id) {
                            if let Some(v) = &t.view {
                                let _ = crate::win::set_low(v, true);
                            }
                        }
                    }
                    log("[memory] visible page asked to trim (memory target Low for 3 s)");
                    self.later("trim_back", 3000);
                }
                // hidden tabs the guard cannot end (process not known yet):
                // memory target Low (asynchronous)
                let split_now = split_idx_of(self.split, &self.tabs);
                let active = self.active;
                #[cfg(windows)]
                for (i, t) in self.tabs.iter_mut().enumerate() {
                    if i != active && Some(i) != split_now && !t.low && !t.hooks.dead.get() {
                        if let Some(v) = &t.view {
                            let _ = crate::win::set_low(v, true);
                            t.low = true;
                        }
                    }
                }
            }
            memguard::Ev::Calm => {
                if self.mem_banner {
                    self.mem_banner = false;
                    let _ = self.ui.evaluate_script("window.__memwarn&&window.__memwarn(false,0)");
                    log("[memory] banner hidden (memory is fine again)");
                }
            }
            memguard::Ev::CapHit(_pid, _label, _cap) => {
                // the page that hits its limit ends in its own renderer; the
                // out-of-memory page and toast come from ProcessFailed
                self.guard_query_soon();
            }
        }
    }

    /// The visible page goes back to the normal memory target.
    pub(crate) fn trim_back(&mut self) {
        let split_idx = self.split.and_then(|id| self.index_of(id));
        #[cfg(windows)]
        for (i, t) in self.tabs.iter().enumerate() {
            if (i == self.active || Some(i) == split_idx) && !t.low {
                if let Some(v) = &t.view {
                    let _ = crate::win::set_low(v, false);
                }
            }
        }
        let _ = split_idx;
    }

    /// From tick: with memory fine for 20 s, close up to two views whose
    /// pages the guard ended (closing them while the engine was starved is
    /// what blocked this thread). Returns true when something changed.
    pub(crate) fn guard_calm_tick(&mut self) -> bool {
        let free = memguard::FREE.load(std::sync::atomic::Ordering::Relaxed);
        let fine = self.commit_level == 0 && (free == u64::MAX || free >= memguard::cfg().discard);
        if !fine {
            self.calm_since = None;
            return false;
        }
        let since = *self.calm_since.get_or_insert_with(Instant::now);
        if since.elapsed() < Duration::from_secs(20) {
            return false;
        }
        let mut n = 0;
        for i in 0..self.tabs.len() {
            if n >= 2 {
                break;
            }
            if i == self.active {
                continue;
            }
            let t = &mut self.tabs[i];
            if t.hooks.dead.get() && t.view.is_some() {
                t.view = None;
                t.hooks.dead.set(false);
                memguard::forget_killed(t.id);
                n += 1;
            }
        }
        n > 0
    }

    /// After the session is restored: the last session ended out of memory.
    pub(crate) fn apply_oom_marker(&mut self) {
        let Some((kind, host)) = memguard::take_marker() else { return };
        let what = if kind == "lemon" { "Lemon" } else { "the engine" };
        let Some(t) = self.tabs.get(self.active) else { return };
        let active_host = forensics::host(&t.url);
        let matches = !host.is_empty() && (active_host == host || active_host.ends_with(&format!(".{host}")) || host.ends_with(&format!(".{active_host}")));
        if !matches {
            log(&format!("[memory] last session: {what} ran out of memory (busiest page {}); restored tabs sleep as usual", if host.is_empty() { "?" } else { &host }));
            return;
        }
        let t = &mut self.tabs[self.active];
        t.hooks.hold.set(true);
        t.loading = false;
        log(&format!("[memory] last session: {what} ran out of memory on {host}; that tab is restored asleep (click to reload)"));
        let text = if self.ui_fa() {
            format!("دفعهٔ قبل حافظهٔ ویندوز روی {host} تمام شد. این زبانه خواب ماند؛ هر وقت آماده بودید «بارگذاری دوباره» را بزنید.")
        } else {
            format!("Last time Windows ran out of memory on {host}. This tab was left asleep; press Reload when you are ready.")
        };
        self.toast(&text);
    }

    /// 0.4.9: the cache is far over its cap: clear the HTTP cache through
    /// the engine now (asynchronous), unless memory is short.
    pub(crate) fn cache_over(&mut self) {
        if self.commit_level > 0 {
            log("[storage] cache cap: not cleared now (memory is short); moved aside at the next start");
            return;
        }
        #[cfg(windows)]
        {
            let now = crate::store::now() as f64 + 60.0;
            if crate::winx::clear_data(&self.ui, &["httpcache".to_string()], 0.0, now, self.proxy.clone()) {
                self.cache_auto_clear = true;
            }
        }
    }

    /// The note's Reload: load the held tab now.
    pub(crate) fn hold_reload(&mut self, id: Option<u64>) {
        let i = id.and_then(|id| self.index_of(id)).unwrap_or(self.active);
        let Some(t) = self.tabs.get(i) else { return };
        if !t.hooks.hold.get() {
            return;
        }
        t.hooks.hold.set(false);
        log(&format!("[memory] held tab #{} loaded by the user", t.id));
        self.ensure_view(i);
        self.layout();
        self.push_state();
    }
}

fn split_idx_of(split: Option<u64>, tabs: &[crate::Tab]) -> Option<usize> {
    split.and_then(|id| tabs.iter().position(|t| t.id == id))
}

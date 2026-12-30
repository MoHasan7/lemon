//! 0.4.5: lean mode when Windows' commit (RAM + page file) runs short.
//!
//! Why: his laptop has 11.9 GB RAM, a page file on a full C: that cannot
//! grow and ~1.8 GB commit headroom. AI Studio's zip export (JSZip builds the
//! whole archive in the page, then `new Blob(...)` hands it to the engine's
//! browser process) pushed both the page's renderer and the WebView2 browser
//! process into 0xE0000008 (Chromium's out-of-memory exit).
//!
//! Chrome survives the same squeeze more often because, on Windows, its
//! browser process retries a failed commit for ~1.25 s and first terminates a
//! "less important" renderer (a background tab) chosen by
//! performance_manager's TerminationTargetPolicy (chrome/ layer, 2025):
//!   base/allocator/partition_allocator/src/partition_alloc/page_allocator_internals_win.h
//!     (VirtualAllocWithRetry, TerminateAnotherProcessOnCommitFailure)
//!   chrome/browser/performance_manager/policies/termination_target_policy.h
//! A WebView2 host has no such policy for its own tabs (the tabs are the
//! host's views), so Lemon does the same trade itself and earlier: it
//! watches commit every second and, when it gets short, discards background
//! tabs (each discarded tab ends its renderer and gives its commit back)
//! and frees its helper views, before the engine has to fail an allocation.


const MB: u64 = 1_048_576;

/// (available commit, commit limit) in bytes; (u64::MAX, 0) when unknown.
pub fn commit_now() -> (u64, u64) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            return (m.ullAvailPageFile, m.ullTotalPageFile);
        }
    }
    (u64::MAX, 0)
}

/// 0 fine · 1 tight (< 2 GB or < 12 %) · 2 low (< 1 GB or < 6 %) ·
/// 3 critical (< 512 MB or < 3 %)
pub fn level_for(free: u64, limit: u64) -> u8 {
    if limit == 0 || free == u64::MAX {
        return 0;
    }
    let pct = free.saturating_mul(100) / limit.max(1);
    if free < 512 * MB || pct < 3 {
        3
    } else if free < 1024 * MB || pct < 6 {
        2
    } else if free < 2048 * MB || pct < 12 {
        1
    } else {
        0
    }
}

/// Commit is short right now (used once, when the engine's switches are
/// chosen at start).
pub fn tight_at_start() -> bool {
    let (f, l) = commit_now();
    level_for(f, l) >= 1
}

fn mb(b: u64) -> String {
    if b == u64::MAX {
        return "?".into();
    }
    if b >= 1024 * MB { format!("{:.1} GB", b as f64 / (1024 * MB) as f64) } else { format!("{} MB", b / MB) }
}

impl crate::App {
    /// The commit level changed (memguard.rs thread).
    pub(crate) fn on_commit(&mut self, level: u8, free: u64, limit: u64) {
        let prev = self.commit_level;
        self.commit_level = level;
        crate::log(&format!("[memory] commit {} free of {} -> level {level} (was {prev})", mb(free), mb(limit)));
        if level >= 1 {
            // a fresh process map for the guard (async; the answer comes later)
            self.guard_query_soon();
        }
        if !self.settings.lean_auto || level < 2 {
            return;
        }
        // level 2+: give commit back now (the guard already ends hidden
        // pages by itself below its line; this covers a guard turned off)
        let n = self.free_memory(if level >= 3 { "commit critical" } else { "commit low" }, level >= 3);
        if n > 0 && !self.commit_warned {
            self.commit_warned = true;
            let text = if self.ui_fa() {
                format!("حافظهٔ ویندوز (RAM + فایل صفحه‌بندی) تقریباً پر است ({} آزاد). لیمو {n} زبانهٔ پس‌زمینه را خواباند تا این صفحه زنده بماند؛ با کلیک دوباره باز می‌شوند.", mb(free))
            } else {
                format!("Windows memory (RAM + page file) is almost full ({} free). Lemon put {n} background tabs to sleep to keep this page alive; click them to load again.", mb(free))
            };
            self.toast(&text);
        }
    }

    /// Put every hidden tab that can go to sleep (not visible, not in split
    /// view, not playing audio, not downloading; pinned ones only when
    /// `all`). Returns how many tabs gave their page back.
    ///
    /// 0.4.9: while memory is short this never closes a view on the
    /// window's thread (his log: the window's thread stuck 24 s exactly
    /// while a background tab's view was being closed with the engine
    /// starved). The guard thread ends those pages' processes instead and
    /// the views are closed later, when memory is fine.
    pub(crate) fn free_memory(&mut self, why: &str, all: bool) -> usize {
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let downloading = self.tabs_downloading();
        let keep_pinned = self.settings.keep_pinned_alive && !all;
        let guard = self.settings.mem_guard && cfg!(windows);
        let known = crate::memguard::known_tabs();
        let mut to_kill = vec![];
        let mut n = 0;
        for i in 0..self.tabs.len() {
            if i == self.active || Some(i) == split_idx {
                continue;
            }
            let t = &self.tabs[i];
            if t.view.is_none() || t.hooks.dead.get() || downloading.contains(&t.id) || (t.pinned && keep_pinned) || self.zs_tab_busy(t.id) {
                continue;
            }
            #[cfg(windows)]
            if t.view.as_ref().is_some_and(crate::win::playing_audio) {
                continue;
            }
            if guard && known.contains(&t.id) {
                to_kill.push(t.id);
                n += 1;
                continue;
            }
            if guard && self.commit_level >= 1 {
                // process unknown yet: lower its memory target (async) and
                // leave the view; the next process map lets the guard act
                #[cfg(windows)]
                if let Some(v) = &self.tabs[i].view {
                    let _ = crate::win::set_low(v, true);
                }
                self.tabs[i].low = true;
                continue;
            }
            let t = &mut self.tabs[i];
            t.view = None;
            t.frozen = false;
            t.low = false;
            t.loading = false;
            n += 1;
        }
        if !to_kill.is_empty() {
            crate::memguard::request_kill(to_kill);
        }
        let mut helpers = vec![];
        if self.commit_level == 0 {
            if !self.omni_open && self.omni.take().is_some() {
                helpers.push("suggestions");
            }
            if !self.menu_open && self.menu.take().is_some() {
                helpers.push("tab menu");
            }
        }
        if n > 0 || !helpers.is_empty() {
            crate::log(&format!("[memory] freed ({why}): {n} background tabs {}, helper views closed: [{}]", if guard { "asked to sleep" } else { "discarded" }, helpers.join(", ")));
            self.push_state();
        }
        n
    }
}

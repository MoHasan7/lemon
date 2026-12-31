//! 0.4.9: the memory guard. Keeps an out-of-memory page inside its own tab.
//!
//! His 0.4.7/0.4.8 log: the whole engine (BROWSER_PROCESS_EXITED 0xE0000008)
//! and three times lemon.exe itself ("NATIVE CRASH code=0xE0000008", the
//! WebView2 client DLL that runs inside lemon.exe failing an allocation)
//! died when Windows' commit (RAM + a page file on a full C: that cannot
//! grow) went from ~2 GB to ~100 MB free within 2-4 s while AI Studio was
//! open. Any process that asks for memory at that moment fails, and it is
//! as likely the browser process or lemon.exe as the page that grew. The
//! 0.4.5 watcher (lean.rs) reacted on the window's thread, which was itself
//! stuck for 8-24 s at those moments, so it freed one tab, too late.
//!
//! What this thread does instead, without ever waiting for the window's
//! thread:
//! * Every engine child process (renderers, GPU, utilities; never the
//!   browser process) goes into its own Windows job with a per-process
//!   commit limit (JOB_OBJECT_LIMIT_PROCESS_MEMORY). The limit is the
//!   process's current commit plus whatever Windows has free above
//!   `reserve`, capped by `cap` for page processes, and it is lowered every
//!   250 ms while memory is short. So the process that keeps growing when
//!   only the reserve is left gets an allocation failure in its own process:
//!   Chromium ends that renderer as out-of-memory (the tab shows Lemon's
//!   out-of-memory page; a cross-site frame such as AI Studio's app preview
//!   shows a sad frame) while the browser process and lemon.exe keep the
//!   reserve. Chromium nests our job under its own sandbox job (Windows 8+).
//! * Polls commit every second (every 250 ms below `discard` + 512 MB); a
//!   GlobalMemoryStatusEx call costs microseconds.
//! * Below `discard` it ends hidden tabs' renderers (0.4.10: one per 30 s,
//!   hidden ≥ 3 min, not one he came back to in 10 min; below `warn` all at once,
//!   formerly after 10 s
//!   for a tab just left, none below `warn`) with TerminateProcess, here on
//!   this thread. The window's thread only marks those tabs asleep; their
//!   views are closed later when memory is fine (closing a view while the
//!   engine is starved is what blocked the window's thread for 24 s).
//! * Holds `ballast` MB of committed (never touched, so no RAM) memory in
//!   lemon.exe and gives it back below 512 MB free, and in the crash filter.
//! * Logs `[memory]` lines: levels, caps, kills, the biggest processes.

use crate::UserEvent;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

pub const MB: u64 = 1_048_576;
/// 0.4.10: between the warn and discard lines a tab must be hidden this long
const SOFT_GRACE_MS: u64 = 180_000;
/// 0.4.10: a tab he came back to is left alone this long (unless memory is low)
const REVIVED_MS: u64 = 600_000;

#[derive(Clone, Debug)]
pub struct Cfg {
    pub on: bool,
    /// static ceiling for one page process (bytes)
    pub cap: u64,
    pub reserve: u64,
    pub discard: u64,
    pub warn: u64,
    pub ballast: u64,
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg { on: true, cap: 4096 * MB, reserve: 640 * MB, discard: 3072 * MB, warn: 1536 * MB, ballast: 128 * MB }
    }
}

/// An engine process as the window's thread knows it.
#[derive(Clone, Debug, Default)]
pub struct PInfo {
    pub pid: u32,
    /// 0 browser, 1 renderer, 2 gpu, 3 utility / other
    pub kind: u8,
    /// host shown in the log (first main frame, else first frame)
    pub label: String,
    /// tabs whose page lives in this process
    pub tabs: Vec<u64>,
}

/// What the guard may do to a tab.
#[derive(Clone, Copy, Debug, Default)]
pub struct TabFlag {
    /// unix ms since it is hidden; 0 = on screen
    pub hidden_ms: u64,
    /// kept unless memory is critical: pinned (keep awake), audio, download
    pub soft: bool,
    /// never: streaming an export
    pub hard: bool,
}

#[derive(Debug)]
pub enum Ev {
    /// renderers ended for these tabs: (tabs, MB given back, why)
    Killed(Vec<u64>, u64, &'static str),
    /// free commit is below the warning line (bytes)
    Warn(u64),
    /// free commit is fine again
    Calm,
    /// a page process hit its limit (pid, label, cap MB)
    CapHit(u32, String, u64),
}

#[derive(Default)]
struct Shared {
    cfg: Cfg,
    browser: u32,
    procs: Vec<PInfo>,
    tabs: HashMap<u64, TabFlag>,
    kill_now: Vec<u64>,
    killed: HashSet<u64>,
    /// 0.4.10: tabs loaded again after the guard ended them: unix ms
    revived: HashMap<u64, u64>,
}

static SH: LazyLock<Mutex<Shared>> = LazyLock::new(|| Mutex::new(Shared { cfg: Cfg::default(), ..Default::default() }));
/// last free commit seen (bytes), for anyone who wants it without a call
pub static FREE: AtomicU64 = AtomicU64::new(u64::MAX);
static BALLAST_PTR: AtomicUsize = AtomicUsize::new(0);
static BALLAST_LEN: AtomicUsize = AtomicUsize::new(0);
/// host of the biggest page process (for the out-of-memory note)
static TOP_HOST: Mutex<String> = Mutex::new(String::new());
static ACTIVE_HOST: Mutex<String> = Mutex::new(String::new());

pub fn configure(s: &crate::settings::Settings) {
    let (_, limit) = crate::lean::commit_now();
    let auto_cap = if limit == 0 { 4096 * MB } else { (limit / 4).clamp(2048 * MB, 4096 * MB) };
    let cfg = Cfg {
        on: s.mem_guard,
        cap: if s.tab_cap_mb == 0 { auto_cap } else { (s.tab_cap_mb as u64).max(512) * MB },
        reserve: (s.mem_reserve_mb as u64).clamp(256, 4096) * MB,
        discard: s.mem_discard_mb as u64 * MB,
        warn: s.mem_warn_mb as u64 * MB,
        ballast: (s.emergency_mb as u64).min(1024) * MB,
    };
    if let Ok(mut g) = SH.lock() {
        g.cfg = cfg;
    }
}

pub fn cfg() -> Cfg {
    SH.lock().map(|g| g.cfg.clone()).unwrap_or_default()
}

/// 0.4.13: the engine's browser process commit (bytes), refreshed by the
/// guard thread every 250 ms - 1 s
static BROWSER_COMMIT: AtomicU64 = AtomicU64::new(0);

pub fn browser_commit() -> u64 {
    BROWSER_COMMIT.load(Ordering::Relaxed)
}

pub fn set_browser_pid(pid: u32) {
    if let Ok(mut g) = SH.lock() {
        g.browser = pid;
    }
}

pub fn set_procs(p: Vec<PInfo>) {
    if let Ok(mut g) = SH.lock() {
        g.procs = p;
    }
}

pub fn set_tabs(t: HashMap<u64, TabFlag>) {
    if let Ok(mut g) = SH.lock() {
        g.tabs = t;
    }
}

/// A tab came on screen: never end its page from now on (before the next
/// full update of the flags).
pub fn tab_shown(id: u64) {
    if let Ok(mut g) = SH.lock() {
        g.tabs.insert(id, TabFlag { hidden_ms: 0, soft: true, hard: true });
        if g.killed.remove(&id) {
            g.revived.insert(id, crate::now_ms());
        }
        g.kill_now.retain(|x| *x != id);
    }
}

/// End these hidden tabs' pages off the window's thread (next pass).
pub fn request_kill(ids: Vec<u64>) {
    if let Ok(mut g) = SH.lock() {
        for id in ids {
            if !g.kill_now.contains(&id) {
                g.kill_now.push(id);
            }
        }
    }
}

/// Tabs whose page process the guard knows (it can end only those).
pub fn known_tabs() -> HashSet<u64> {
    SH.lock().map(|g| g.procs.iter().filter(|p| p.kind == 1).flat_map(|p| p.tabs.iter().copied()).collect()).unwrap_or_default()
}

pub fn was_killed(id: u64) -> bool {
    SH.lock().map(|g| g.killed.contains(&id)).unwrap_or(false)
}

pub fn forget_killed(id: u64) {
    if let Ok(mut g) = SH.lock() {
        if g.killed.remove(&id) {
            g.revived.insert(id, crate::now_ms());
        }
    }
}

pub fn set_active_host(h: &str) {
    if let Ok(mut a) = ACTIVE_HOST.try_lock() {
        if a.as_str() != h {
            a.clear();
            a.push_str(h);
        }
    }
}

/// The host most likely to have run out of memory (biggest page process,
/// else the tab on screen). Never blocks (used by the crash filter).
pub fn suspect_host() -> String {
    let top = TOP_HOST.try_lock().map(|s| s.clone()).unwrap_or_default();
    if !top.is_empty() {
        return top;
    }
    ACTIVE_HOST.try_lock().map(|s| s.clone()).unwrap_or_default()
}

/// Physical RAM in bytes (0 when unknown).
pub fn total_ram() -> u64 {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            return m.ullTotalPhys;
        }
    }
    0
}

// ------------------------------------------------------------ ballast

/// Commit `bytes` in lemon.exe (reserved and committed, never touched: it
/// costs commit, not RAM).
pub fn arm_ballast(bytes: u64) -> bool {
    if bytes == 0 || BALLAST_PTR.load(Ordering::Relaxed) != 0 {
        return false;
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Memory::{VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE};
        let p = VirtualAlloc(None, bytes as usize, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if !p.is_null() {
            BALLAST_LEN.store(bytes as usize, Ordering::Relaxed);
            BALLAST_PTR.store(p as usize, Ordering::Release);
            return true;
        }
    }
    false
}

/// Give the reserve back to Windows. Safe from any thread and from the
/// crash filter (no allocation). Returns the bytes freed.
pub fn release_ballast() -> u64 {
    let p = BALLAST_PTR.swap(0, Ordering::AcqRel);
    if p == 0 {
        return 0;
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Memory::{VirtualFree, MEM_RELEASE};
        let _ = VirtualFree(p as *mut core::ffi::c_void, 0, MEM_RELEASE);
    }
    BALLAST_LEN.load(Ordering::Relaxed) as u64
}

fn mb(b: u64) -> String {
    if b == u64::MAX {
        return "?".into();
    }
    if b >= 1024 * MB { format!("{:.1} GB", b as f64 / (1024 * MB) as f64) } else { format!("{} MB", b / MB) }
}

fn kind_name(k: u8) -> &'static str {
    match k {
        0 => "browser",
        1 => "page",
        2 => "gpu",
        _ => "helper",
    }
}

// ------------------------------------------------------------ the thread

#[cfg(windows)]
mod job {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{
        OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    use windows_core::PCWSTR;

    pub struct Proc {
        pub h: HANDLE,
        pub job: Option<HANDLE>,
        pub cap: u64,
        pub usage: u64,
        pub peak_hit: bool,
        /// Windows refused the job: no more tries for this process
        pub refused: bool,
        /// 0.4.13: refusals so far and when the last one was
        pub tries: u8,
        pub refused_at: Option<std::time::Instant>,
    }

    impl Drop for Proc {
        fn drop(&mut self) {
            unsafe {
                if let Some(j) = self.job.take() {
                    let _ = CloseHandle(j);
                }
                let _ = CloseHandle(self.h);
            }
        }
    }

    /// Open a process for limiting and ending it. Err = Win32 error code.
    pub fn open(pid: u32) -> Result<Proc, u32> {
        unsafe {
            let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
            match OpenProcess(rights, false, pid) {
                Ok(h) => Ok(Proc { h, job: None, cap: 0, usage: 0, peak_hit: false, refused: false, tries: 0, refused_at: None }),
                Err(e) => Err(e.code().0 as u32 & 0xFFFF),
            }
        }
    }

    /// Put the process in a job of its own with a commit limit. Err = code.
    pub fn limit(p: &mut Proc, cap: u64) -> Result<(), u32> {
        unsafe {
            if p.job.is_none() {
                let j = CreateJobObjectW(None, PCWSTR::null()).map_err(|e| e.code().0 as u32 & 0xFFFF)?;
                if let Err(e) = set(j, cap) {
                    let _ = CloseHandle(j);
                    return Err(e);
                }
                if let Err(e) = AssignProcessToJobObject(j, p.h) {
                    let _ = CloseHandle(j);
                    return Err(e.code().0 as u32 & 0xFFFF);
                }
                p.job = Some(j);
                p.cap = cap;
                return Ok(());
            }
            set(p.job.unwrap(), cap)?;
            p.cap = cap;
            Ok(())
        }
    }

    fn set(j: HANDLE, cap: u64) -> Result<(), u32> {
        unsafe {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = cap as usize;
            SetInformationJobObject(
                j,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| e.code().0 as u32 & 0xFFFF)
        }
    }

    /// Private commit of the process (bytes).
    pub fn usage(p: &Proc) -> u64 {
        unsafe {
            let mut m = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
            if GetProcessMemoryInfo(p.h, &mut m as *mut _ as *mut _, m.cb).is_ok() { m.PrivateUsage as u64 } else { 0 }
        }
    }

    pub fn gone(p: &Proc) -> bool {
        unsafe { WaitForSingleObject(p.h, 0) == WAIT_OBJECT_0 }
    }

    /// 0.4.13: has it ended within `ms`?
    pub fn ends_within(p: &Proc, ms: u32) -> bool {
        unsafe { WaitForSingleObject(p.h, ms) == WAIT_OBJECT_0 }
    }

    /// Every process under `root` (children, grandchildren), not `root`.
    /// Only the engine's own tree: lemon.exe's children (a second Lemon
    /// window, IDM) are never limited.
    pub fn descendants(root: u32) -> Vec<u32> {
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
        };
        let mut all: Vec<(u32, u32)> = vec![];
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    all.push((e.th32ProcessID, e.th32ParentProcessID));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        let me = std::process::id();
        let mut keep: Vec<u32> = vec![root];
        for _ in 0..4 {
            for (pid, ppid) in &all {
                if keep.contains(ppid) && !keep.contains(pid) && *pid != me && *pid != 0 {
                    keep.push(*pid);
                }
            }
        }
        keep.retain(|p| *p != root);
        keep
    }

    pub fn kill(p: &Proc) -> bool {
        // 0x4C4D4E00 ("LMN"): ended by Lemon's memory guard
        unsafe { TerminateProcess(p.h, 0x4C4D_4E00).is_ok() }
    }
}

/// Start the guard thread (replaces lean.rs's 0.4.5 watcher). It also sends
/// the commit level changes the window's thread logs and shows.
pub fn start(proxy: EventLoopProxy<UserEvent>) {
    let _ = std::thread::Builder::new().name("lemon-memguard".into()).spawn(move || run(proxy));
}

fn run(proxy: EventLoopProxy<UserEvent>) {
    #[cfg(windows)]
    let mut procs: HashMap<u32, job::Proc> = HashMap::new();
    #[cfg(windows)]
    let mut open_failed: HashMap<u32, u32> = HashMap::new();
    let mut last_level = 0u8;
    let mut last_sent_free = u64::MAX;
    let mut better_since: Option<Instant> = None;
    let mut warned_at: Option<Instant> = None;
    let mut warned_free = u64::MAX;
    let mut calm_since: Option<Instant> = None;
    let mut last_tree = Instant::now() - Duration::from_secs(60);
    let mut last_top_log = Instant::now() - Duration::from_secs(60);
    let mut top_logged_free = u64::MAX;
    let mut job_err_logged = false;
    let mut refused_n = 0u32;
    let mut last_soft_kill = Instant::now() - Duration::from_secs(600);
    let mut first_limits_logged = false;
    let mut ballast_rearm: Option<Instant> = None;
    let mut tree: Vec<u32> = vec![];
    let started = Instant::now();
    let c0 = cfg();
    if c0.on && arm_ballast(c0.ballast) {
        crate::log(&format!("[memory] guard on: page limit {} (auto unless set), reserve {}, end hidden pages below {}, warn below {}, emergency reserve {} held", mb(c0.cap), mb(c0.reserve), mb(c0.discard), mb(c0.warn), mb(c0.ballast)));
    } else {
        crate::log(&format!("[memory] guard {}: page limit {}, reserve {}, end hidden pages below {}, warn below {}", if c0.on { "on" } else { "off" }, mb(c0.cap), mb(c0.reserve), mb(c0.discard), mb(c0.warn)));
    }
    loop {
        let (free, limit) = crate::lean::commit_now();
        if limit == 0 {
            return; // not measurable (not Windows)
        }
        FREE.store(free, Ordering::Relaxed);
        let level = crate::lean::level_for(free, limit);
        let falling = level >= 2 && last_sent_free != u64::MAX && free + 256 * MB < last_sent_free;
        // worse at once; better only after 3 s (his log flapped between
        // levels 0 and 1 around 2 GB many times a minute)
        let better_ok = level < last_level && {
            let since = *better_since.get_or_insert_with(Instant::now);
            since.elapsed() >= Duration::from_secs(3)
        };
        if level >= last_level {
            better_since = None;
        }
        if level > last_level || better_ok || falling {
            better_since = None;
            last_level = level;
            last_sent_free = free;
            if proxy.send_event(UserEvent::Commit(level, free, limit)).is_err() {
                return;
            }
        }
        let (c, browser, infos, flags, kill_now, killed, revived) = match SH.lock() {
            Ok(mut g) => {
                let now = crate::now_ms();
                g.revived.retain(|_, t| now.saturating_sub(*t) < REVIVED_MS);
                (g.cfg.clone(), g.browser, g.procs.clone(), g.tabs.clone(), std::mem::take(&mut g.kill_now), g.killed.clone(), g.revived.clone())
            }
            Err(_) => return,
        };
        let short = free < c.discard.saturating_add(512 * MB);
        if !c.on {
            if release_ballast() > 0 {
                crate::log("[memory] guard off: emergency reserve given back");
            }
            std::thread::sleep(Duration::from_millis(1000));
            continue;
        }

        // ---- 1. the engine's child processes (Toolhelp every 2-3 s)
        #[cfg(windows)]
        {
            if browser != 0 {
                if let Some(m) = crate::perf::win_perf::read(browser) {
                    BROWSER_COMMIT.store((m.commit * MB as f64) as u64, Ordering::Relaxed);
                }
            }
            if browser != 0 && last_tree.elapsed() >= Duration::from_millis(if short { 2000 } else { 3000 }) {
                last_tree = Instant::now();
                tree = job::descendants(browser);
            }
            let wanted: HashSet<u32> = tree.iter().copied().chain(infos.iter().filter(|i| i.kind != 0 && i.pid != browser).map(|i| i.pid)).collect();
            procs.retain(|pid, p| wanted.contains(pid) && !job::gone(p));
            open_failed.retain(|pid, _| wanted.contains(pid));
            for pid in &wanted {
                if procs.contains_key(pid) || open_failed.contains_key(pid) {
                    continue;
                }
                match job::open(*pid) {
                    Ok(p) => {
                        procs.insert(*pid, p);
                    }
                    Err(code) => {
                        open_failed.insert(*pid, code);
                        // 0.4.13: error 87 = that process number no longer
                        // exists (it ended between the list and the open):
                        // nothing to limit, nothing to report
                        if code != 87 && !job_err_logged {
                            job_err_logged = true;
                            crate::log(&format!("[memory] cannot open an engine process for limits (error {code}); tabs are still ended when memory is short where possible"));
                        }
                    }
                }
            }
            // ---- 2. usage, per-process limits
            let headroom = free.saturating_sub(c.reserve);
            let mut biggest: Option<(u64, u32)> = None;
            for (pid, p) in procs.iter_mut() {
                p.usage = job::usage(p);
                let kind = infos.iter().find(|i| i.pid == *pid).map(|i| i.kind).unwrap_or(3);
                if kind == 1 && biggest.is_none_or(|(u, _)| p.usage > u) {
                    biggest = Some((p.usage, *pid));
                }
                let ceiling = if kind == 1 { c.cap } else { limit };
                // what the process holds now + what Windows can still give
                // above the reserve (+16 MB so a quiet process near the line
                // is not failed for a small allocation)
                let want = (p.usage + headroom + 16 * MB).min(ceiling).max(p.usage.min(ceiling));
                let diff = want.abs_diff(p.cap);
                // 0.4.13: a refused process is tried again after 5 s, 3 times
                let retry = p.refused && p.tries < 3 && p.refused_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(5));
                if retry {
                    p.refused = false;
                }
                if !p.refused && (p.cap == 0 || diff > 32 * MB || (want < p.cap && diff > 8 * MB)) {
                    match job::limit(p, want) {
                        Ok(()) => {
                            if p.tries > 0 {
                                crate::log(&format!("[memory] limit applied to one {} process after {} refusal(s)", kind_name(kind), p.tries));
                                p.tries = 0;
                            }
                        }
                        Err(code) => {
                            p.refused = true;
                            p.tries = p.tries.saturating_add(1);
                            p.refused_at = Some(Instant::now());
                            // 0.4.13: his 0.4.11 log: every "error 5" came
                            // seconds after an extension popup closed, a page
                            // was swapped or Lemon was closing: Windows says
                            // "access denied" to AssignProcessToJobObject for
                            // a process that is already ending. Such a process
                            // is not reported (and not counted).
                            if job::ends_within(p, 300) {
                                p.tries = 3;
                            } else if p.tries >= 3 {
                                refused_n += 1;
                                if refused_n <= 3 {
                                    let label = infos.iter().find(|i| i.pid == *pid).map(|i| i.label.clone()).unwrap_or_default();
                                    crate::log(&format!(
                                        "[memory] Windows refused a limit for one {} process {} 3 times (error {code}{}); it can still be ended when memory is short, the other processes keep their limits",
                                        kind_name(kind),
                                        if label.is_empty() { "?".to_string() } else { forensics_host(&label) },
                                        if code == 5 { ": access denied" } else { "" }
                                    ));
                                }
                            }
                        }
                    }
                }
                // ran into its limit: it is about to fail its next allocation
                let at_cap = p.cap > 0 && p.usage + 4 * MB >= p.cap;
                if at_cap && !p.peak_hit {
                    p.peak_hit = true;
                    let label = infos.iter().find(|i| i.pid == *pid).map(|i| i.label.clone()).unwrap_or_default();
                    crate::log(&format!("[memory] {} process {} reached its limit {} (commit free {}): it fails here instead of the engine", kind_name(kind), if label.is_empty() { "?".into() } else { label.clone() }, mb(p.cap), mb(free)));
                    let _ = proxy.send_event(UserEvent::Guard(Ev::CapHit(*pid, label, p.cap / MB)));
                } else if !at_cap && p.usage + 64 * MB < p.cap {
                    p.peak_hit = false;
                }
            }
            if !first_limits_logged && !procs.is_empty() && procs.values().any(|p| p.job.is_some()) {
                first_limits_logged = true;
                crate::log(&format!("[memory] per-process limits active on {} engine processes (page limit {}, reserve {})", procs.values().filter(|p| p.job.is_some()).count(), mb(c.cap), mb(c.reserve)));
            }
            if let Some((_, pid)) = biggest {
                // the busiest page's own tab; a frame of another site (AI
                // Studio's app preview) has no tab: then the tab on screen
                let host = infos.iter().find(|i| i.pid == pid).filter(|i| !i.tabs.is_empty()).map(|i| i.label.clone()).unwrap_or_default();
                if let Ok(mut t) = TOP_HOST.try_lock() {
                    if *t != host {
                        *t = host;
                    }
                }
            }

            // ---- 3. end hidden tabs' pages
            // 0.4.10: his 0.4.9 log: commit sat at 2.3-2.5 GB free for hours
            // (below the 3 GB line), so every tab he left was ended 10 s
            // later and reloaded when he came back (75-258 MB each, commit
            // did not move). Between `warn` and `discard` now: a tab hidden
            // for 3 min, the one hidden longest, one per 30 s, never one he
            // came back to in the last 10 min. Below `warn`: as before.
            let now = crate::now_ms();
            let critical = free < 512 * MB;
            let low = free < c.warn;
            let grace = if low { 0 } else { SOFT_GRACE_MS };
            let mut ended: Vec<u64> = vec![];
            let mut gave = 0u64;
            let mut why = "";
            let mut cands: Vec<(u64, &PInfo, bool)> = vec![];
            for info in infos.iter().filter(|i| i.kind == 1 && !i.tabs.is_empty()) {
                let asked = info.tabs.iter().all(|t| kill_now.contains(t) || killed.contains(t));
                let auto = free < c.discard;
                if !(asked || auto) {
                    continue;
                }
                if info.tabs.iter().all(|t| killed.contains(t)) {
                    continue;
                }
                let mut oldest = u64::MAX;
                let ok = info.tabs.iter().all(|t| match flags.get(t) {
                    None => false,
                    Some(f) => {
                        oldest = oldest.min(f.hidden_ms);
                        let came_back = revived.get(t).is_some_and(|r| now.saturating_sub(*r) < REVIVED_MS);
                        f.hidden_ms > 0
                            && !f.hard
                            && (!f.soft || critical)
                            && (asked || now.saturating_sub(f.hidden_ms) >= grace)
                            && (asked || low || !came_back)
                    }
                });
                if ok {
                    cands.push((oldest, info, asked));
                }
            }
            cands.sort_by_key(|c| c.0);
            let soft_ok = last_soft_kill.elapsed() >= Duration::from_secs(30);
            let mut soft_used = false;
            for (_, info, asked) in cands {
                let soft_zone = !asked && !low;
                if soft_zone && (!soft_ok || soft_used) {
                    continue;
                }
                let Some(p) = procs.get(&info.pid) else { continue };
                let u = p.usage;
                if job::kill(p) {
                    ended.extend(info.tabs.iter().copied());
                    gave += u;
                    if soft_zone {
                        soft_used = true;
                        last_soft_kill = Instant::now();
                    }
                    why = if asked && free >= c.discard { "asked" } else if critical { "commit critical" } else if low { "commit low" } else { "commit short" };
                }
            }
            if !ended.is_empty() {
                if let Ok(mut g) = SH.lock() {
                    for t in &ended {
                        g.killed.insert(*t);
                    }
                }
                crate::log(&format!("[memory] ended the pages of {} hidden tabs ({why}; commit free {}), about {} given back", ended.len(), mb(free), mb(gave)));
                let _ = proxy.send_event(UserEvent::Guard(Ev::Killed(ended, gave / MB, why)));
            }

            // ---- 4. the biggest processes, for the log (when it gets short)
            if free < c.warn && (last_top_log.elapsed() >= Duration::from_secs(20) || free + 512 * MB < top_logged_free) {
                last_top_log = Instant::now();
                top_logged_free = free;
                let mut rows: Vec<(u64, String)> = procs
                    .iter()
                    .map(|(pid, p)| {
                        let i = infos.iter().find(|i| i.pid == *pid);
                        let k = i.map(|i| i.kind).unwrap_or(3);
                        let l = i.map(|i| i.label.clone()).unwrap_or_default();
                        (p.usage, format!("{} {} {}", kind_name(k), l, mb(p.usage)))
                    })
                    .collect();
                if browser != 0 {
                    if let Some(m) = crate::perf::win_perf::read(browser) {
                        rows.push(((m.commit * MB as f64) as u64, format!("browser {}", mb((m.commit * MB as f64) as u64))));
                    }
                }
                if let Some(m) = crate::perf::win_perf::read(std::process::id()) {
                    rows.push(((m.commit * MB as f64) as u64, format!("lemon.exe {}", mb((m.commit * MB as f64) as u64))));
                }
                rows.sort_by(|a, b| b.0.cmp(&a.0));
                let list: Vec<String> = rows.into_iter().take(6).map(|r| r.1.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
                crate::log(&format!("[memory] commit free {}: biggest by commit (private bytes, not Task Manager's Memory column) {}", mb(free), list.join(" · ")));
            }
        }
        #[cfg(not(windows))]
        {
            let _ = (&revived, &mut refused_n, &mut last_soft_kill);
            let _ = (browser, &infos, &flags, &kill_now, &killed, &mut tree, &mut last_tree, &mut last_top_log, &mut top_logged_free, &mut job_err_logged, &mut first_limits_logged);
        }

        // ---- 5. emergency reserve
        if free < 512 * MB {
            let b = release_ballast();
            if b > 0 {
                crate::log(&format!("[memory] commit free {}: emergency reserve of {} given back to Windows", mb(free), mb(b)));
                ballast_rearm = None;
            }
        } else if c.ballast > 0 && BALLAST_PTR.load(Ordering::Relaxed) == 0 && free > c.discard + 1024 * MB {
            let since = *ballast_rearm.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(30) && started.elapsed() > Duration::from_secs(5) {
                ballast_rearm = None;
                if arm_ballast(c.ballast) {
                    crate::log(&format!("[memory] emergency reserve of {} held again", mb(c.ballast)));
                }
            }
        } else {
            ballast_rearm = None;
        }

        // ---- 6. banner / calm
        // 0.4.13: his 0.4.12 log showed the banner (and a trim request) at
        // 1317, 1472, 1470 and 1511 MB within 3 minutes: it came back every
        // 45 s while commit hovered around the 1.5 GB line, and "calm" needed
        // 3 GB free, which his laptop rarely has. Now once per episode: again
        // only when commit fell another 384 MB below the last warning, or
        // after 10 minutes; an episode ends once commit stays 512 MB above
        // the warn line for 30 s.
        if free < c.warn {
            calm_since = None;
            let again = match warned_at {
                None => true,
                Some(t) => free + 384 * MB < warned_free || t.elapsed() >= Duration::from_secs(600),
            };
            if again {
                warned_at = Some(Instant::now());
                warned_free = free;
                let _ = proxy.send_event(UserEvent::Guard(Ev::Warn(free)));
            }
        } else if free >= c.warn + 512 * MB {
            let since = *calm_since.get_or_insert_with(Instant::now);
            if warned_at.is_some() && since.elapsed() >= Duration::from_secs(if free >= c.discard { 10 } else { 30 }) {
                warned_at = None;
                warned_free = u64::MAX;
                let _ = proxy.send_event(UserEvent::Guard(Ev::Calm));
            }
        } else {
            calm_since = None;
        }
        std::thread::sleep(Duration::from_millis(if short { 250 } else { 1000 }));
    }
}

fn forensics_host(label: &str) -> String {
    let h = crate::forensics::host(label);
    if h.is_empty() { label.chars().take(40).collect() } else { h }
}

// ------------------------------------------------------------ out-of-memory marker

fn marker_path() -> std::path::PathBuf {
    crate::settings::data_dir().join("oom-crash.json")
}

/// The session ended out of memory (engine or lemon.exe): remember the
/// host so the next start does not load it straight away. No allocation
/// beyond a small string; called from the crash filter after the reserve
/// was given back.
pub fn write_marker(kind: &str, host: &str) {
    let host: String = host.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '-' | '*')).take(120).collect();
    let _ = std::fs::write(marker_path(), format!("{{\"t\":{},\"kind\":\"{kind}\",\"host\":\"{host}\"}}", crate::telemetry::now()));
}

/// (kind, host) of an out-of-memory end within the last 6 hours; the
/// marker is removed.
pub fn take_marker() -> Option<(String, String)> {
    let p = marker_path();
    let s = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    let t = v["t"].as_u64().unwrap_or(0);
    if crate::telemetry::now().saturating_sub(t) > 6 * 3600 {
        return None;
    }
    Some((v["kind"].as_str().unwrap_or("").to_string(), v["host"].as_str().unwrap_or("").to_string()))
}

//! Local usage monitor. Nothing leaves the PC: samples are kept in
//! %LOCALAPPDATA%\Lemon\telemetry.jsonl (last 24 hours) and a report is
//! only written when the user presses "Export report".

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const KEEP_SECS: u64 = 24 * 3600;

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct TabSample {
    pub id: u64,
    pub title: String,
    pub host: String,
    /// live | frozen | discarded | active
    pub state: String,
    pub mb: f64,
    /// percent of one CPU core
    pub cpu: f64,
    pub audio: bool,
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Sample {
    /// unix seconds
    pub t: u64,
    /// every engine process + Lemon itself
    pub total_mb: f64,
    pub total_cpu: f64,
    pub tabs_open: usize,
    pub tabs_live: usize,
    /// browser, GPU, network, extension and other shared processes
    pub shared_mb: f64,
    pub tabs: Vec<TabSample>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn path() -> PathBuf {
    crate::settings::data_dir().join("telemetry.jsonl")
}

pub struct Store {
    pub samples: Vec<Sample>,
}

impl Store {
    /// Load the last 24 h and rewrite the file without older lines.
    pub fn load() -> Self {
        let cutoff = now().saturating_sub(KEEP_SECS);
        let mut samples = Vec::new();
        if let Ok(f) = std::fs::File::open(path()) {
            for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(s) = serde_json::from_str::<Sample>(&line) {
                    if s.t >= cutoff {
                        samples.push(s);
                    }
                }
            }
        }
        let store = Store { samples };
        store.rewrite();
        store
    }

    fn rewrite(&self) {
        if let Ok(mut f) = std::fs::File::create(path()) {
            for s in &self.samples {
                if let Ok(l) = serde_json::to_string(s) {
                    let _ = writeln!(f, "{l}");
                }
            }
        }
    }

    pub fn push(&mut self, s: Sample) {
        if let Ok(l) = serde_json::to_string(&s) {
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path()) {
                let _ = writeln!(f, "{l}");
            }
        }
        self.samples.push(s);
        let cutoff = now().saturating_sub(KEEP_SECS);
        if self.samples.first().is_some_and(|s| s.t < cutoff) {
            self.samples.retain(|s| s.t >= cutoff);
            // trim the file now and then, not on every sample
            if self.samples.len() % 60 == 0 {
                self.rewrite();
            }
        }
    }

    /// Summary for the dashboard over the last `secs` seconds.
    pub fn summary(&self, secs: u64) -> serde_json::Value {
        let cutoff = now().saturating_sub(secs);
        let window: Vec<&Sample> = self.samples.iter().filter(|s| s.t >= cutoff).collect();

        // keep the chart small: at most ~120 points
        let step = (window.len() / 120).max(1);
        let series: Vec<_> = window
            .iter()
            .step_by(step)
            .map(|s| serde_json::json!([s.t, s.total_mb.round(), s.total_cpu, s.tabs_open, s.tabs_live]))
            .collect();

        #[derive(Default)]
        struct Acc {
            title: String,
            host: String,
            mb_sum: f64,
            mb_max: f64,
            cpu_sum: f64,
            hidden_cpu_sum: f64,
            n: f64,
            hidden_n: f64,
            audio: bool,
            pinned: bool,
            states: HashMap<String, u32>,
        }
        let mut per: HashMap<u64, Acc> = HashMap::new();
        for s in &window {
            for t in &s.tabs {
                let a = per.entry(t.id).or_default();
                a.title = t.title.clone();
                a.host = t.host.clone();
                a.mb_sum += t.mb;
                a.mb_max = a.mb_max.max(t.mb);
                a.cpu_sum += t.cpu;
                a.n += 1.0;
                if t.state != "active" {
                    a.hidden_cpu_sum += t.cpu;
                    a.hidden_n += 1.0;
                }
                a.audio |= t.audio;
                a.pinned |= t.pinned;
                *a.states.entry(t.state.clone()).or_default() += 1;
            }
        }
        let mut tabs: Vec<_> = per
            .into_iter()
            .map(|(id, a)| {
                let avg_mb = a.mb_sum / a.n.max(1.0);
                let avg_cpu = a.cpu_sum / a.n.max(1.0);
                let hidden_cpu = a.hidden_cpu_sum / a.hidden_n.max(1.0);
                let active_share = *a.states.get("active").unwrap_or(&0) as f64 / a.n.max(1.0);
                let mut why = Vec::new();
                if a.audio {
                    why.push("played audio or video, so it was never put to sleep");
                }
                if a.pinned {
                    why.push("pinned, kept in memory");
                }
                if active_share > 0.5 {
                    why.push("it was the tab you were using most of the time");
                }
                if a.hidden_n > 0.0 && hidden_cpu > 2.0 && !a.audio {
                    why.push("kept working in the background before it was frozen");
                }
                if a.mb_max > 600.0 {
                    why.push("heavy page (big web app, many images or ads)");
                }
                if why.is_empty() {
                    why.push("normal page");
                }
                serde_json::json!({
                    "id": id, "title": a.title, "host": a.host,
                    "avg_mb": avg_mb.round(), "max_mb": a.mb_max.round(),
                    "avg_cpu": (avg_cpu * 10.0).round() / 10.0,
                    "why": why.join("; "),
                })
            })
            .collect();
        tabs.sort_by(|a, b| b["avg_mb"].as_f64().partial_cmp(&a["avg_mb"].as_f64()).unwrap());
        let top_ram: Vec<_> = tabs.iter().take(5).cloned().collect();
        tabs.sort_by(|a, b| b["avg_cpu"].as_f64().partial_cmp(&a["avg_cpu"].as_f64()).unwrap());
        let top_cpu: Vec<_> = tabs.iter().take(5).cloned().collect();

        let n = window.len().max(1) as f64;
        let last = window.last();
        serde_json::json!({
            "range_secs": secs,
            "samples": window.len(),
            "now": last.map(|s| serde_json::json!({
                "total_mb": s.total_mb.round(), "total_cpu": s.total_cpu,
                "tabs_open": s.tabs_open, "tabs_live": s.tabs_live, "shared_mb": s.shared_mb.round()
            })),
            "avg_mb": (window.iter().map(|s| s.total_mb).sum::<f64>() / n).round(),
            "peak_mb": window.iter().map(|s| s.total_mb).fold(0.0, f64::max).round(),
            "avg_cpu": ((window.iter().map(|s| s.total_cpu).sum::<f64>() / n) * 10.0).round() / 10.0,
            "max_tabs": window.iter().map(|s| s.tabs_open).max().unwrap_or(0),
            "avg_live": ((window.iter().map(|s| s.tabs_live as f64).sum::<f64>() / n) * 10.0).round() / 10.0,
            "series": series,
            "top_ram": top_ram,
            "top_cpu": top_cpu,
        })
    }
}

/// Write a report file to Downloads and return its path.
pub fn export(store: &Store, extra: serde_json::Value) -> Option<PathBuf> {
    let dir = dirs::download_dir().unwrap_or_else(crate::settings::data_dir);
    let file = dir.join(format!("Lemon-report-{}.json", now()));
    let report = serde_json::json!({
        "app": "Lemon",
        "version": env!("CARGO_PKG_VERSION"),
        "created_unix": now(),
        "last_1h": store.summary(3600),
        "last_24h": store.summary(KEEP_SECS),
        "environment": extra,
        "note": "Memory is private working set per process. Tabs that share one process (same site) share its memory equally."
    });
    std::fs::write(&file, serde_json::to_vec_pretty(&report).ok()?).ok()?;
    Some(file)
}

pub fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_string()
}

/// Per-process memory and CPU on Windows.
#[cfg(windows)]
pub mod proc {
    use std::collections::HashMap;
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn current_pid() -> u32 {
        unsafe { GetCurrentProcessId() }
    }

    fn ft(f: FILETIME) -> u64 {
        ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
    }

    /// (private MB, total CPU time in 100 ns units)
    pub fn read(pid: u32) -> Option<(f64, u64)> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
            let ok_mem = GetProcessMemoryInfo(
                h,
                &mut mem as *mut _ as *mut _,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
            .is_ok();
            let (mut c, mut e, mut k, mut u) =
                (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            let ok_t = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
            let _ = CloseHandle(h);
            if !ok_mem {
                return None;
            }
            let cpu = if ok_t { ft(k) + ft(u) } else { 0 };
            Some((mem.PrivateUsage as f64 / 1_048_576.0, cpu))
        }
    }

    /// Turns cumulative CPU time into a percentage between two samples.
    #[derive(Default)]
    pub struct CpuMeter {
        last: HashMap<u32, (u64, std::time::Instant)>,
    }

    impl CpuMeter {
        pub fn percent(&mut self, pid: u32, cpu_100ns: u64) -> f64 {
            let now = std::time::Instant::now();
            let pct = match self.last.get(&pid) {
                Some((prev, t)) if cpu_100ns >= *prev => {
                    let wall = now.duration_since(*t).as_secs_f64();
                    if wall > 0.0 {
                        // share of the whole machine, like Task Manager: one
                        // busy core of four is 25 %, never above 100 %
                        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
                        ((cpu_100ns - prev) as f64 / 1e7 / wall * 100.0 / cores).min(100.0)
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            self.last.insert(pid, (cpu_100ns, now));
            (pct * 10.0).round() / 10.0
        }
        pub fn forget_except(&mut self, alive: &[u32]) {
            self.last.retain(|p, _| alive.contains(p));
        }
    }
}

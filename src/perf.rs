//! Performance report (0.4.1): Settings › Diagnostics › Performance report.
//!
//! For ~45 s it samples every engine process (memory and CPU from Windows,
//! kind and frames from WebView2), each tab's state, and Lemon's own
//! timings, then shows the report (readable summary + the full JSON) in a
//! preview; Copy / Save write it out. Nothing runs when no report is being
//! made.
//!
//! 0.4.2 privacy: the whole text goes through forensics::scrub (hosts only,
//! no full addresses, query strings, user folders, proxy port or tokens);
//! page titles only when the user ticks "Include page titles".

use crate::{log, phases, settings, telemetry, App, TabState, UserEvent};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct FrameRow {
    pub url: String,
    /// main | iframe | embed | object | unknown
    pub kind: String,
    pub id: u32,
    /// the page (main frame) this frame belongs to
    pub top: String,
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct ProcRow {
    pub pid: u32,
    pub kind: String,
    pub frames: Vec<FrameRow>,
}

#[derive(Default, serde::Serialize, Clone)]
pub struct ProcStat {
    pub pid: u32,
    pub exe: String,
    pub kind: String,
    pub samples: u32,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    /// private working set (Task Manager's "Memory" column), MB
    pub private_ws_mb: f64,
    pub private_ws_max_mb: f64,
    /// commit charge (private bytes), MB
    pub commit_mb: f64,
    pub working_set_mb: f64,
    pub frames: Vec<FrameRow>,
    #[serde(skip)]
    cpu_sum: f64,
    #[serde(skip)]
    last: Option<(u64, Instant)>,
}

pub struct Run {
    pub started: Instant,
    pub secs: u64,
    pub steps: u32,
    pub stats: HashMap<u32, ProcStat>,
    pub latest: Vec<ProcRow>,
    pub tab_frames: HashMap<u64, String>,
    /// tabs whose DevTools Performance domain the report switched on
    pub metrics_on: HashSet<u64>,
    pub total_samples: Vec<(f64, f64)>,
    /// 0.4.2: each page's DevTools metrics (DOM nodes, frames, documents, JS heap used)
    pub tab_metrics: HashMap<u64, serde_json::Value>,
}

static CHROME: std::sync::Mutex<serde_json::Value> = std::sync::Mutex::new(serde_json::Value::Null);

fn r1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// UTC date for file names and the header: 2026-12-29 01:30
pub(crate) fn utc(secs: u64) -> (String, String) {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    (
        format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC"),
        format!("{y:04}{m:02}{d:02}-{h:02}{mi:02}{s:02}"),
    )
}

impl App {
    pub(crate) fn on_perf_cmd(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        match cmd {
            "perfReport" => {
                if self.perf_run.is_some() {
                    return true;
                }
                // 0.4.3: what the chrome page itself reports: the GPU the
                // engine draws with (WebGL's unmasked renderer: Intel or
                // NVIDIA) and how many animations run in the chrome now
                if let Ok(mut c) = CHROME.lock() {
                    *c = v["chrome"].clone();
                }
                let secs = v["secs"].as_u64().unwrap_or(45).clamp(10, 120);
                log(&format!("[perf] report started ({secs} s)"));
                self.perf_run = Some(Run {
                    started: Instant::now(),
                    secs,
                    steps: 0,
                    stats: HashMap::new(),
                    latest: vec![],
                    tab_frames: HashMap::new(),
                    metrics_on: HashSet::new(),
                    total_samples: vec![],
                    tab_metrics: HashMap::new(),
                });
                self.perf_step();
            }
            "perfCancel" => {
                self.perf_stop();
                log("[perf] report cancelled");
                self.perf_ui(serde_json::json!({"state": "idle"}));
            }
            "perfCopy" | "perfSave" => {
                let titles = v["titles"].as_bool().unwrap_or(false);
                let Some((name, plain, titled)) = self.perf_preview.clone() else { return true };
                let text = if titles { titled } else { plain };
                if cmd == "perfCopy" {
                    #[cfg(windows)]
                    let ok = crate::win::set_clipboard(&text);
                    #[cfg(not(windows))]
                    let ok = false;
                    self.toast(if ok { "Report copied · گزارش کپی شد" } else { "Could not copy" });
                } else {
                    // 0.4.4: Lemon's download folder, else Downloads when it is
                    // not on the (full) system drive, else <data>\reports
                    let dir = crate::storage::reports_dir();
                    let path = dir.join(&name);
                    if std::fs::write(&path, text.as_bytes()).is_ok() {
                        log(&format!("[perf] report saved: {}", path.display()));
                        #[cfg(windows)]
                        let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
                        self.perf_ui(serde_json::json!({"state": "saved", "path": crate::forensics::scrub(&path.display().to_string())}));
                        self.toast("Performance report saved; its folder is open");
                    } else {
                        self.perf_ui(serde_json::json!({"state": "error"}));
                    }
                }
            }
            "perfState" => {
                let st = match &self.perf_run {
                    Some(r) => serde_json::json!({"state": "running", "left": r.secs.saturating_sub(r.started.elapsed().as_secs()), "secs": r.secs}),
                    None => serde_json::json!({"state": "idle"}),
                };
                self.perf_ui(st);
            }
            _ => return false,
        }
        true
    }

    fn perf_ui(&self, v: serde_json::Value) {
        let _ = self.ui.evaluate_script(&format!("window.__perf&&window.__perf({v})"));
    }

    fn perf_stop(&mut self) {
        if let Some(r) = self.perf_run.take() {
            #[cfg(windows)]
            for t in &self.tabs {
                if let (Some(v), true) = (&t.view, r.metrics_on.contains(&t.id)) {
                    win_perf::devtools(v, "Performance.disable");
                }
            }
            #[cfg(not(windows))]
            let _ = r;
        }
    }

    /// One sample every 3 s while a report runs.
    pub(crate) fn perf_step(&mut self) {
        let Some(run) = self.perf_run.as_mut() else { return };
        let first = run.steps == 0;
        run.steps += 1;
        #[cfg(windows)]
        {
            let root = win_perf::root_pid(&self.ui);
            let tree = win_perf::process_tree(root);
            let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
            let now = Instant::now();
            let (mut tot_mb, mut tot_cpu) = (0.0, 0.0);
            for (pid, exe) in tree {
                let Some(m) = win_perf::read(pid) else { continue };
                let st = run.stats.entry(pid).or_insert_with(|| ProcStat { pid, exe: exe.clone(), ..Default::default() });
                let cpu = match st.last {
                    Some((prev, t)) if m.cpu >= prev => {
                        let wall = now.duration_since(t).as_secs_f64();
                        if wall > 0.0 { ((m.cpu - prev) as f64 / 1e7 / wall * 100.0 / cores).min(100.0) } else { 0.0 }
                    }
                    _ => -1.0,
                };
                st.last = Some((m.cpu, now));
                if cpu >= 0.0 {
                    st.samples += 1;
                    st.cpu_sum += cpu;
                    st.cpu_max = st.cpu_max.max(cpu);
                    st.cpu_avg = r1(st.cpu_sum / st.samples as f64);
                    tot_cpu += cpu;
                }
                st.private_ws_mb = r1(m.private_ws);
                st.private_ws_max_mb = r1(st.private_ws_max_mb.max(m.private_ws));
                st.commit_mb = r1(m.commit);
                st.working_set_mb = r1(m.ws);
                tot_mb += m.private_ws;
            }
            if !first {
                run.total_samples.push((r1(tot_mb), r1(tot_cpu)));
            }
            win_perf::query(&self.env, self.proxy.clone());
            // each live page: its own frames (any runtime) and JS heap
            for t in &self.tabs {
                let Some(v) = &t.view else { continue };
                if t.frozen {
                    continue;
                }
                if first || run.steps % 5 == 0 {
                    let p = self.proxy.clone();
                    let id = t.id;
                    let _ = v.evaluate_script_with_callback(
                        "JSON.stringify([...document.querySelectorAll('iframe,frame,embed,object')].slice(0,80).map(f=>{const r=f.getBoundingClientRect();return {src:String(f.src||f.data||'about:blank').slice(0,300),w:Math.round(r.width),h:Math.round(r.height)}}))",
                        move |json| {
                            let _ = p.send_event(UserEvent::PerfTab(id, json));
                        },
                    );
                }
                if !crate::win::frame_infos_safe() || first {
                    // switch the Performance domain on only where the
                    // monitor has not already; those are switched off at the end
                    let enable = !self.perf_on.contains(&t.id) && run.metrics_on.insert(t.id);
                    crate::win::page_metrics(v, t.id, enable, self.proxy.clone());
                }
            }
        }
        let (secs, elapsed) = (run.secs, run.started.elapsed());
        if elapsed >= Duration::from_secs(secs) {
            self.perf_finish();
        } else {
            self.perf_ui(serde_json::json!({"state": "running", "left": secs.saturating_sub(elapsed.as_secs()), "secs": secs}));
            self.later("perf", 3000);
        }
    }

    pub(crate) fn on_perf_procs(&mut self, rows: Vec<ProcRow>) {
        if let Some(r) = self.perf_run.as_mut() {
            for p in &rows {
                if let Some(st) = r.stats.get_mut(&p.pid) {
                    st.kind = p.kind.clone();
                    if !p.frames.is_empty() {
                        st.frames = p.frames.clone();
                    }
                }
            }
            r.latest = rows;
        }
    }

    fn perf_finish(&mut self) {
        let Some(run) = self.perf_run.as_ref() else { return };
        let created = telemetry::now();
        let (when, stamp) = utc(created);
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let now = Instant::now();

        // ---- processes, heaviest CPU first
        let mut procs: Vec<ProcStat> = run.stats.values().cloned().collect();
        for p in procs.iter_mut() {
            if p.kind.is_empty() {
                p.kind = if p.pid == telemetry_pid() { "lemon (this app)".into() } else { "unknown".into() };
            }
        }
        procs.sort_by(|a, b| b.cpu_avg.partial_cmp(&a.cpu_avg).unwrap_or(std::cmp::Ordering::Equal));

        // ---- tabs
        let tabs: Vec<serde_json::Value> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let visible = i == self.active || Some(i) == split_idx;
                #[cfg(windows)]
                let (level, suspended, audio) = match &t.view {
                    Some(v) => (crate::win::memory_level(v), crate::win::is_suspended(v), crate::win::playing_audio(v)),
                    None => ("none", None, false),
                };
                #[cfg(not(windows))]
                let (level, suspended, audio) = ("unknown", None::<bool>, false);
                let frames: serde_json::Value = run
                    .tab_frames
                    .get(&t.id)
                    .and_then(|j| serde_json::from_str::<String>(j).ok().or(Some(j.clone())))
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or(serde_json::Value::Null);
                let heap = self.perf.get(&t.id).map(|p| r1(p.2));
                serde_json::json!({
                    "index": i,
                    "site": crate::forensics::origin(&t.url),
                    "title": t.title,
                    "page_metrics": run.tab_metrics.get(&t.id).cloned().unwrap_or(serde_json::Value::Null),
                    "visible": visible,
                    "state": match t.state() { TabState::Live => "live", TabState::Frozen => "frozen (suspend asked)", TabState::Discarded => "discarded (no page)" },
                    "engine_suspended": suspended,
                    "memory_target": level,
                    "low_set_by_lemon": t.low,
                    "playing_audio": audio,
                    "pinned": t.pinned,
                    "hidden_secs": if visible { 0 } else { now.duration_since(t.hidden_since).as_secs() },
                    "js_heap_mb": heap,
                    "frames_in_page": frames,
                })
            })
            .collect();

        // ---- settings without anything personal
        let mut st = serde_json::to_value(&self.settings).unwrap_or_default();
        if let Some(o) = st.as_object_mut() {
            for k in ["adblock_allow", "popup_allow", "custom_hide", "custom_block", "auto_block", "filter_lists"] {
                let n = o.get(k).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
                o.insert(k.to_string(), serde_json::json!(format!("{n} entries")));
            }
            if let Some(px) = o.get_mut("proxy").and_then(|p| p.as_object_mut()) {
                px.remove("host");
                px.remove("bypass");
                px.remove("port");
                px.remove("user");
                px.remove("pass");
            }
            o.remove("hotkeys");
        }
        let lists = crate::blocker::last_status();
        let adblock = serde_json::json!({
            "blocked_this_session": self.blocked.get(),
            "engine": self.diag.engine.borrow().clone(),
            "interceptor": self.diag.interceptor.borrow().clone(),
            "lists_ok": lists.lists.iter().filter(|l| l.ok).count(),
            "lists": lists.lists.len(),
            "engine_kb": lists.engine_kb,
            "learned_ad_sources": self.settings.auto_block.len(),
        });
        let log_lines: Vec<String> = std::fs::read_to_string(settings::data_dir().join("lemon.log"))
            .unwrap_or_default()
            .lines()
            .rev()
            .take(200)
            .map(String::from)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let timings: Vec<serde_json::Value> = phases().into_iter().map(|(n, ms)| serde_json::json!({"phase": n, "ms": ms})).collect();
        let runtime = wry::webview_version().unwrap_or_default();
        #[cfg(windows)]
        let frames_ok = crate::win::frame_infos_safe();
        #[cfg(not(windows))]
        let frames_ok = false;
        let (avg_mb, avg_cpu) = if run.total_samples.is_empty() {
            (0.0, 0.0)
        } else {
            let n = run.total_samples.len() as f64;
            (r1(run.total_samples.iter().map(|s| s.0).sum::<f64>() / n), r1(run.total_samples.iter().map(|s| s.1).sum::<f64>() / n))
        };

        // ---- findings a person can read
        let mut hints: Vec<String> = vec![];
        for p in &procs {
            let sub: Vec<&FrameRow> = p.frames.iter().filter(|f| f.kind != "main").collect();
            let main: Vec<&FrameRow> = p.frames.iter().filter(|f| f.kind == "main").collect();
            let who = if main.is_empty() && !sub.is_empty() {
                format!("subframes of {}", host_list(sub.iter().map(|f| f.url.as_str())))
            } else if !main.is_empty() {
                format!("pages {}", host_list(main.iter().map(|f| f.url.as_str())))
            } else {
                p.kind.clone()
            };
            if p.cpu_avg >= 8.0 {
                hints.push(format!("PID {} ({}, {}) used {:.1}% CPU on average (max {:.1}%).", p.pid, p.kind, who, p.cpu_avg, p.cpu_max));
            }
            if p.private_ws_mb >= 300.0 {
                hints.push(format!("PID {} ({}, {}) holds {:.0} MB.", p.pid, p.kind, who, p.private_ws_mb));
            }
            let tops: HashSet<&str> = p.frames.iter().map(|f| f.top.as_str()).filter(|t| !t.is_empty()).collect();
            if p.kind == "renderer" && tops.len() > 1 {
                hints.push(format!("PID {} is shared by {} pages (one process per site): it can only be trimmed or suspended when all of them are hidden.", p.pid, tops.len()));
            }
        }
        if run.total_samples.is_empty() {
            hints.push("No samples (the report was too short).".into());
        }
        {
            let sp = crate::storage::space();
            if sp.level() > 0 {
                hints.push(format!("Disk space is {}: {}. Windows' page file lives on {}; when it cannot grow, the engine dies with 0xE0000008 (out of memory) even with RAM left. Free space there or move the page file (Settings › Storage).", if sp.level() == 2 { "critically low" } else { "low" }, sp.summary(), sp.sys_drive));
            }
        }

        let gpu = {
            let mut g = crate::forensics::gpu_info();
            if let Some(o) = g.as_object_mut() {
                o.insert("window_material".into(), serde_json::json!(self.material));
                o.insert("glass_setting".into(), serde_json::json!(self.settings.glass));
                o.insert("glass_auto".into(), serde_json::json!(self.settings.glass_auto));
                o.insert("disable_gpu".into(), serde_json::json!(self.settings.disable_gpu));
                o.insert("gpu_pref".into(), serde_json::json!(self.settings.gpu_pref));
                let chrome = CHROME.lock().map(|c| c.clone()).unwrap_or_default();
                o.insert("engine_gpu_webgl".into(), chrome["gl"].clone());
                o.insert("chrome_animations_running".into(), chrome["anims"].clone());
                o.insert(
                    "composition".into(),
                    serde_json::json!({
                        "page_hosting": "windowed: every page is its own child window (WebView2 HWND hosting, no DirectComposition visual tree)",
                        "window_transparent": self.win_build == 0 || self.win_build >= 22000,
                        "chrome_view_transparent": self.material == "mica",
                        "page_background": "opaque, theme colour",
                        "page_views_alive": self.tabs.iter().filter(|t| t.view.is_some()).count(),
                    }),
                );
            }
            g
        };
        let engine_events = crate::forensics::events();
        let profile_id = self.profile.id.clone();
        let render = |tabs: &Vec<serde_json::Value>| -> String {
        let json = serde_json::json!({
            "app": "Lemon",
            "version": env!("CARGO_PKG_VERSION"),
            "created": when,
            "duration_secs": run.started.elapsed().as_secs(),
            "samples": run.total_samples.len(),
            "webview2_runtime": runtime,
            "frame_infos": if frames_ok { "yes" } else { "no (runtime older than 159.0.4399: frames read from each page instead)" },
            "cpu_cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            "engine_args": self.engine_args,
            "average_total": {"private_ws_mb": avg_mb, "cpu_percent": avg_cpu},
            "timeline_total": run.total_samples,
            "findings": hints,
            "processes": procs,
            "tabs": tabs,
            "gpu": gpu,
            "system_memory": crate::forensics::system_memory(),
            "free_space": crate::storage::space_line(),
            "data_folder": if crate::storage::portable() { "portable" } else { "installed" },
            "engine_events": engine_events,
            "timings": timings,
            "settings": st,
            "adblock": adblock,
            "log": log_lines,
        });

        // ---- the readable part
        let mut txt = String::new();
        let pr = |t: &mut String, l: String| {
            t.push_str(&l);
            t.push_str("\r\n");
        };
        pr(&mut txt, format!("Lemon performance report · گزارش کارایی لیمو"));
        pr(&mut txt, format!("Lemon {} · {} · {} s · WebView2 {}", env!("CARGO_PKG_VERSION"), when, run.started.elapsed().as_secs(), runtime));
        pr(&mut txt, format!("Average total: {avg_mb} MB private working set, {avg_cpu}% CPU (whole machine, like Task Manager)"));
        pr(&mut txt, format!("Engine switches: {}", self.engine_args));
        pr(&mut txt, format!("{} · {}", crate::forensics::system_memory(), crate::storage::space_line()));
        pr(&mut txt, format!("Data folder: {} (drive {})", crate::forensics::scrub(&crate::storage::root().display().to_string()), crate::storage::drive_of(&crate::storage::root())));
        pr(&mut txt, String::new());
        pr(&mut txt, "== Findings ==".into());
        for h in &hints {
            pr(&mut txt, format!("- {h}"));
        }
        pr(&mut txt, String::new());
        pr(&mut txt, "== Processes (CPU = share of the whole machine) ==".into());
        pr(&mut txt, format!("{:>7}  {:<14} {:>7} {:>7} {:>9} {:>9}  frames", "PID", "kind", "CPU avg", "CPU max", "Mem MB", "Peak MB"));
        for p in &procs {
            let fr: Vec<String> = p
                .frames
                .iter()
                .take(8)
                .map(|f| format!("{}:{}", f.kind, crate::store::host_part(&f.url)))
                .collect();
            pr(
                &mut txt,
                format!(
                    "{:>7}  {:<14} {:>7.1} {:>7.1} {:>9.1} {:>9.1}  {}",
                    p.pid,
                    p.kind.chars().take(14).collect::<String>(),
                    p.cpu_avg,
                    p.cpu_max,
                    p.private_ws_mb,
                    p.private_ws_max_mb,
                    fr.join(" ")
                ),
            );
        }
        pr(&mut txt, String::new());
        pr(&mut txt, "== Tabs ==".into());
        for t in tabs.iter() {
            pr(
                &mut txt,
                format!(
                    "#{} {} · {} · memory {} · audio {} · hidden {} s · {}",
                    t["index"], if t["visible"] == true { "VISIBLE" } else { "hidden" }, t["state"].as_str().unwrap_or(""),
                    t["memory_target"].as_str().unwrap_or(""), t["playing_audio"], t["hidden_secs"], t["site"].as_str().unwrap_or("")
                ),
            );
            if let Some(m) = t["page_metrics"].as_object() {
                let g = |k: &str| m.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                pr(
                    &mut txt,
                    format!(
                        "     page: {} DOM nodes · {} frames · {} documents · JS heap {:.1} of {:.1} MB · {} event listeners",
                        g("Nodes"), g("Frames"), g("Documents"), g("JSHeapUsedSize") / 1_048_576.0, g("JSHeapTotalSize") / 1_048_576.0, g("JSEventListeners")
                    ),
                );
            }
        }
        pr(&mut txt, String::new());
        pr(&mut txt, "== Graphics ==".into());
        pr(&mut txt, format!("Engine draws with: {}", gpu["engine_gpu_webgl"].as_str().unwrap_or("unknown")));
        pr(&mut txt, format!("Chrome (toolbar) animations running while the report started: {}", gpu["chrome_animations_running"]));
        pr(&mut txt, format!("Composition: {}", gpu["composition"]));
        pr(&mut txt, serde_json::to_string(&gpu).unwrap_or_default());
        pr(&mut txt, "How to compare with Chrome fairly: same page, same state (one tab, nothing else open in either browser, the page idle for 30 s), the window the same size and visible, then Task Manager > Details with the columns CPU, Memory (private working set), GPU and GPU engine. Lemon's engine is msedgewebview2.exe; add up its processes (Task Manager's Lemon group). Chrome: add up chrome.exe. GPU engine shows which adapter each process uses (GPU 0 = Intel, GPU 1 = NVIDIA on most hybrid laptops). Compare the GPU process to Chrome's GPU process, the page's renderer to Chrome's renderer for the same site.".into());
        pr(&mut txt, String::new());
        pr(&mut txt, "== Engine events (process failures, downloads, hangs) ==".into());
        if engine_events.is_empty() {
            pr(&mut txt, "none this session".into());
        }
        for e in &engine_events {
            pr(&mut txt, e.clone());
        }
        pr(&mut txt, String::new());
        pr(&mut txt, "== Start / close timings (ms) ==".into());
        for (n, ms) in phases() {
            pr(&mut txt, format!("{ms:>7}  {n}"));
        }
        for l in log_lines.iter().filter(|l| l.contains("[shutdown]")).rev().take(12).collect::<Vec<_>>().into_iter().rev() {
            pr(&mut txt, format!("   last close: {l}"));
        }
        pr(&mut txt, String::new());
        pr(&mut txt, "== Full data (JSON) ==".into());
        pr(&mut txt, serde_json::to_string_pretty(&json).unwrap_or_default());
        // 0.4.2: nothing personal leaves: hosts only, folders and ids masked
        crate::forensics::scrub(&txt).replace(&profile_id, "<profile>")
        };
        let plain_tabs: Vec<serde_json::Value> = tabs
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if let Some(o) = t.as_object_mut() {
                    o.remove("title");
                }
                t
            })
            .collect();
        let plain = render(&plain_tabs);
        let titled = render(&tabs);
        self.perf_stop();
        log("[perf] report ready (preview)");
        self.perf_ui(serde_json::json!({"state": "done", "preview": plain, "preview_titles": titled}));
        self.perf_preview = Some((format!("Lemon-performance-{stamp}.txt"), plain, titled));
    }
}

fn telemetry_pid() -> u32 {
    std::process::id()
}

fn host_list<'a>(urls: impl Iterator<Item = &'a str>) -> String {
    let mut seen: Vec<String> = vec![];
    for u in urls {
        let h = crate::store::host_part(u);
        if !h.is_empty() && !seen.contains(&h) {
            seen.push(h);
        }
    }
    if seen.is_empty() {
        return "about:blank".into();
    }
    let n = seen.len();
    let mut s = seen.into_iter().take(4).collect::<Vec<_>>().join(", ");
    if n > 4 {
        s.push_str(&format!(" +{}", n - 4));
    }
    s
}

#[cfg(windows)]
pub mod win_perf {
    use super::{FrameRow, ProcRow};
    use crate::UserEvent;
    use tao::event_loop::EventLoopProxy;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{take_pwstr, CallDevToolsProtocolMethodCompletedHandler, GetProcessExtendedInfosCompletedHandler};
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_core::{BOOL, HSTRING, Interface, PWSTR};
    use wry::{WebView, WebViewExtWindows};

    pub struct Mem {
        pub private_ws: f64,
        pub commit: f64,
        pub ws: f64,
        pub cpu: u64,
    }

    fn ft(f: FILETIME) -> u64 {
        ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
    }

    pub fn read(pid: u32) -> Option<Mem> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
            m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
            let ok = GetProcessMemoryInfo(h, &mut m as *mut _ as *mut _, m.cb).is_ok();
            let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            let ok_t = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok();
            let _ = CloseHandle(h);
            if !ok {
                return None;
            }
            const MB: f64 = 1_048_576.0;
            // Windows before 10 1809 leaves PrivateWorkingSetSize at 0
            let pws = if m.PrivateWorkingSetSize > 0 { m.PrivateWorkingSetSize } else { m.PrivateUsage };
            Some(Mem {
                private_ws: pws as f64 / MB,
                commit: m.PrivateUsage as f64 / MB,
                ws: m.WorkingSetSize as f64 / MB,
                cpu: if ok_t { ft(k) + ft(u) } else { 0 },
            })
        }
    }

    /// The WebView2 browser process of the chrome view.
    pub fn root_pid(ui: &WebView) -> u32 {
        crate::win::browser_pid(ui)
    }

    /// Lemon itself plus every process under the engine's browser process.
    pub fn process_tree(root: u32) -> Vec<(u32, String)> {
        let mut all: Vec<(u32, u32, String)> = vec![];
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return vec![] };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut e).is_ok() {
                loop {
                    let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                    all.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..n])));
                    if Process32NextW(snap, &mut e).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        let me = std::process::id();
        let mut keep: Vec<u32> = vec![me];
        if root != 0 {
            keep.push(root);
        }
        // a few passes reach grandchildren too
        for _ in 0..4 {
            for (pid, ppid, _) in &all {
                if keep.contains(ppid) && !keep.contains(pid) {
                    keep.push(*pid);
                }
            }
        }
        all.into_iter().filter(|(p, _, _)| keep.contains(p)).map(|(p, _, n)| (p, n)).collect()
    }

    fn pwstr<F: FnOnce(&mut PWSTR) -> windows_core::Result<()>>(f: F) -> String {
        let mut p = PWSTR::null();
        if f(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
    }

    fn kind_name(k: COREWEBVIEW2_PROCESS_KIND) -> &'static str {
        match k {
            COREWEBVIEW2_PROCESS_KIND_BROWSER => "browser",
            COREWEBVIEW2_PROCESS_KIND_RENDERER => "renderer",
            COREWEBVIEW2_PROCESS_KIND_UTILITY => "utility",
            COREWEBVIEW2_PROCESS_KIND_SANDBOX_HELPER => "sandbox helper",
            COREWEBVIEW2_PROCESS_KIND_GPU => "gpu",
            COREWEBVIEW2_PROCESS_KIND_PPAPI_PLUGIN => "plugin",
            COREWEBVIEW2_PROCESS_KIND_PPAPI_BROKER => "plugin broker",
            _ => "other",
        }
    }

    fn frame_kind(f: &ICoreWebView2FrameInfo) -> (String, u32) {
        match f.cast::<ICoreWebView2FrameInfo2>() {
            Ok(f2) => unsafe {
                let mut k = COREWEBVIEW2_FRAME_KIND::default();
                let _ = f2.FrameKind(&mut k);
                let mut id = 0u32;
                let _ = f2.FrameId(&mut id);
                let name = match k {
                    COREWEBVIEW2_FRAME_KIND_MAIN_FRAME => "main",
                    COREWEBVIEW2_FRAME_KIND_IFRAME => "iframe",
                    COREWEBVIEW2_FRAME_KIND_EMBED => "embed",
                    COREWEBVIEW2_FRAME_KIND_OBJECT => "object",
                    _ => "unknown",
                };
                (name.into(), id)
            },
            Err(_) => ("unknown".into(), 0),
        }
    }

    /// The main frame a frame sits in.
    fn top_of(f: &ICoreWebView2FrameInfo) -> String {
        let Ok(mut cur) = f.cast::<ICoreWebView2FrameInfo2>() else { return String::new() };
        let mut src = unsafe { pwstr(|p| f.Source(p)) };
        for _ in 0..20 {
            let parent = unsafe { cur.ParentFrameInfo() };
            match parent {
                Ok(p) => {
                    src = unsafe { pwstr(|x| p.Source(x)) };
                    match p.cast::<ICoreWebView2FrameInfo2>() {
                        Ok(p2) => cur = p2,
                        Err(_) => break,
                    }
                }
                Err(_) => break,
            }
        }
        src
    }

    /// Every engine process with its kind and (runtime 159.0.4399+) frames.
    pub fn query(env: &ICoreWebView2Environment, proxy: EventLoopProxy<UserEvent>) {
        let frames_ok = crate::win::frame_infos_safe();
        unsafe {
            let Ok(env13) = env.cast::<ICoreWebView2Environment13>() else { return };
            let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |_hr, list| {
                let mut out = Vec::new();
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(info) = list.GetValueAtIndex(i) else { continue };
                        let Ok(p) = info.ProcessInfo() else { continue };
                        let mut pid = 0i32;
                        let _ = p.ProcessId(&mut pid);
                        let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
                        let _ = p.Kind(&mut kind);
                        let mut frames = vec![];
                        if frames_ok && kind == COREWEBVIEW2_PROCESS_KIND_RENDERER {
                            if let Ok(it) = info.AssociatedFrameInfos().and_then(|c| c.GetIterator()) {
                                let mut has = BOOL::default();
                                let _ = it.HasCurrent(&mut has);
                                let mut guard = 0;
                                while has.as_bool() && guard < 300 {
                                    guard += 1;
                                    if let Ok(f) = it.GetCurrent() {
                                        let (k, id) = frame_kind(&f);
                                        let url = pwstr(|x| f.Source(x));
                                        let top = if k == "main" { url.clone() } else { top_of(&f) };
                                        frames.push(FrameRow { url: url.chars().take(300).collect(), kind: k, id, top: top.chars().take(300).collect() });
                                    }
                                    if it.MoveNext(&mut has).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        out.push(ProcRow { pid: pid as u32, kind: kind_name(kind).into(), frames });
                    }
                }
                let _ = proxy.send_event(UserEvent::PerfProcs(out));
                Ok(())
            }));
            let _ = env13.GetProcessExtendedInfos(&handler);
        }
    }

    pub fn devtools(view: &WebView, method: &str) {
        unsafe {
            let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = view.webview().CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from("{}"), &h);
        }
    }
}

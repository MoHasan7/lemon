//! Lemon: a light browser shell for Windows 10 and 11.
//!
//! The engine is WebView2 (the Edge engine that ships with Windows), so site
//! certificates, passkeys, video DRM, Chrome extensions and security updates
//! come from Windows itself. All the saving is in how tabs are managed:
//!
//!   visible  -> normal
//!   hidden   -> after `sleep_after_secs`: memory target Low + TrySuspend
//!               (timers and scripts stop, the renderer trims its memory)
//!            -> after `discard_after_secs`, or when more than
//!               `max_live_background` hidden tabs are alive: the WebView is
//!               destroyed and only the URL and title are kept
//!   audio / split view -> never frozen or discarded
//!
//! Also: Brave's ad blocker, a proxy bridge that switches without restart,
//! .crx install, IDM hand-off, a local usage monitor, vertical tabs, tab
//! search and split view.

#![windows_subsystem = "windows"]

mod blocker;
mod crx;
mod proxy;
mod settings;
mod telemetry;

use settings::{SavedTab, Session, Settings};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Window, WindowBuilder};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{DragDropEvent, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const UI_HTML: &str = include_str!("ui.html");
const TICK: Duration = Duration::from_secs(5);

/// Injected in every page (top frame only). It asks for the page's cosmetic
/// rules once the DOM is ready and forwards a few browser shortcuts.
const CONTENT_JS: &str = r#"(()=>{
if (window.top !== window) return;
const send = m => { try { window.ipc.postMessage(JSON.stringify(m)); } catch (e) {} };
document.addEventListener('DOMContentLoaded', () => send({t:'cos'}), {once:true});
addEventListener('keydown', e => {
  if (!e.isTrusted) return;
  const k = e.key.toLowerCase();
  if (k === 'escape') { send({t:'key', k}); return; }
  if (!e.ctrlKey) return;
  if (k === 't' || k === 'w' || k === 'l' || k === 'tab' || (e.shiftKey && (k === 'a' || k === 's'))) {
    e.preventDefault(); e.stopPropagation();
    send({t:'key', k, shift:e.shiftKey});
  }
}, true);
})();"#;

#[derive(Debug)]
enum UserEvent {
    Ui(String),
    Content(u64, String),
    Title(u64, String),
    Load(u64, String, bool),
    OpenTab(String),
    AdblockReady(Vec<u8>),
    /// (pid, is_renderer, main-frame urls) for every engine process
    Procs(Vec<(u32, bool, Vec<String>)>),
    ExtAdded(Result<(String, String), String>, String),
    ExtList(Vec<(String, String, bool)>),
    Dropped(Vec<PathBuf>),
    Toast(String),
}

#[derive(PartialEq, Clone, Copy)]
enum TabState {
    Live,
    Frozen,
    Discarded,
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    pinned: bool,
    loading: bool,
    view: Option<WebView>,
    frozen: bool,
    hidden_since: Instant,
    /// shared with the request filter so it knows the page a request comes from
    page_url: Rc<RefCell<String>>,
}

impl Tab {
    fn state(&self) -> TabState {
        match (&self.view, self.frozen) {
            (None, _) => TabState::Discarded,
            (Some(_), true) => TabState::Frozen,
            _ => TabState::Live,
        }
    }
}

struct App {
    window: Window,
    ui: WebView,
    #[cfg(windows)]
    env: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    _ctx: WebContext,
    proxy: EventLoopProxy<UserEvent>,
    tabs: Vec<Tab>,
    active: usize,
    /// right-hand tab in split view
    split: Option<u64>,
    last_active: Option<u64>,
    next_id: u64,
    settings: Settings,
    engine: Rc<RefCell<Option<adblock::Engine>>>,
    adblock_on: Rc<blocker::Gate>,
    idm_on: Rc<Cell<bool>>,
    blocked: Rc<Cell<u64>>,
    bridge: proxy::Bridge,
    overlay: bool,
    popup: Option<WebView>,
    extensions: Vec<crx::ExtInfo>,
    store: telemetry::Store,
    #[cfg(windows)]
    cpu: telemetry::proc::CpuMeter,
    last_sample: Instant,
    monitor_range: u64,
    monitor_open: bool,
    dirty: bool,
    last_content_key: Instant,
    /// the usage card under the toolbar is open; its height pushes pages down
    stats_open: bool,
    stats_h: f64,
    /// measuring how much a just-closed tab gave back
    freed: Option<FreedProbe>,
}

struct FreedProbe {
    /// total MB in the last sample before the close
    before_mb: f64,
    /// what the closed tab was charged with in that sample
    est_mb: f64,
    title: String,
    at: Instant,
    queried: bool,
}

fn idm_path() -> Option<PathBuf> {
    [
        r"C:\Program Files (x86)\Internet Download Manager\IDMan.exe",
        r"C:\Program Files\Internet Download Manager\IDMan.exe",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// Append a line to %LOCALAPPDATA%\Lemon\lemon.log (kept small).
pub fn log(line: &str) {
    use std::io::Write;
    let path = settings::data_dir().join("lemon.log");
    if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "[{}] {line}", telemetry::now());
    }
}

/// A visible error instead of the window just vanishing.
fn fatal(msg: &str) {
    log(&format!("FATAL: {msg}"));
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = windows_core::HSTRING::from(format!(
            "{msg}\n\nDetails are in %LOCALAPPDATA%\\Lemon\\lemon.log"
        ));
        MessageBoxW(None, &text, windows_core::w!("Lemon"), MB_OK | MB_ICONERROR);
    }
}

/// Logs native crashes (access violations and the like) with their code,
/// so a silent close leaves a trace in lemon.log.
#[cfg(windows)]
mod win_crash {
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        unsafe {
            let (code, addr) = info
                .as_ref()
                .and_then(|i| i.ExceptionRecord.as_ref())
                .map(|r| (r.ExceptionCode.0 as u32, r.ExceptionAddress as usize))
                .unwrap_or((0, 0));
            crate::log(&format!("NATIVE CRASH code=0x{code:08X} at 0x{addr:X}"));
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    pub fn install() {
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }
}

fn main() {
    #[cfg(windows)]
    win_crash::install();
    std::panic::set_hook(Box::new(|info| {
        fatal(&format!("Lemon stopped: {info}"));
    }));
    log(&format!("start v{}", env!("CARGO_PKG_VERSION")));
    let settings = Settings::load();
    let session = Session::load();

    // the proxy bridge has to exist before the engine starts
    let bridge = match proxy::Bridge::start(settings.proxy.clone()) {
        Ok(b) => b,
        Err(e) => {
            fatal(&format!("Could not start the proxy bridge: {e}"));
            return;
        }
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Lemon")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
        .with_transparent(true)
        .with_theme(Some(tao::window::Theme::Dark))
        .with_window_icon(
            tao::window::Icon::from_rgba(include_bytes!("../assets/icon64.rgba").to_vec(), 64, 64).ok(),
        )
        .build(&event_loop)
        .expect("window");
    apply_material(&window, &settings);

    // ---- the chrome is one transparent WebView under the page views
    let mut ctx = WebContext::new(Some(settings::data_dir().join("profile")));
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    // Try the full setup first. Older WebView2 runtimes (common on Windows 10
    // machines that do not get Edge updates) fail when extensions are
    // switched on, so retry without them, then with no extra flags at all.
    let mut ui = None;
    for attempt in 0..3 {
        let p = proxy.clone();
        let p_drop = proxy.clone();
        let ui_builder = WebViewBuilder::new_with_web_context(&mut ctx)
            .with_html(UI_HTML)
            .with_transparent(true)
            .with_devtools(cfg!(debug_assertions))
            .with_bounds(rect(0.0, 0.0, size.width, size.height))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            // .crx files and extension folders dropped on the chrome
            .with_drag_drop_handler(move |ev| {
                if let DragDropEvent::Drop { paths, .. } = ev {
                    let _ = p_drop.send_event(UserEvent::Dropped(paths));
                }
                true
            })
            .with_ipc_handler(move |req| {
                let _ = p.send_event(UserEvent::Ui(req.body().clone()));
            });
        #[cfg(windows)]
        let ui_builder = {
            use wry::WebViewBuilderExtWindows;
            let b = ui_builder
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false);
            let b = if attempt < 2 {
                b.with_additional_browser_args(settings.browser_args(bridge.port))
            } else {
                b.with_additional_browser_args(format!(
                    "--proxy-server=socks5://127.0.0.1:{}",
                    bridge.port
                ))
            };
            if attempt == 0 {
                b.with_browser_extensions_enabled(true).with_extensions_path(crx::ext_dir())
            } else {
                b
            }
        };
        match ui_builder.build_as_child(&window) {
            Ok(v) => {
                log(&format!("engine started (attempt {attempt})"));
                #[cfg(windows)]
                let _ = win::frame_infos_safe();
                ui = Some(v);
                break;
            }
            Err(e) => {
                log(&format!("engine start failed (attempt {attempt}): {e}"));
                // a different extensions setting needs a fresh profile folder
                ctx = WebContext::new(Some(settings::data_dir().join(format!("profile{}", attempt + 1))));
            }
        }
    }
    let Some(ui) = ui else {
        fatal(
            "Microsoft Edge WebView2 Runtime is missing or too old.\n\n\
             Install the Evergreen Runtime from\n\
             https://developer.microsoft.com/microsoft-edge/webview2/\n\
             then open Lemon again.",
        );
        #[cfg(windows)]
        let _ = std::process::Command::new("explorer")
            .arg("https://developer.microsoft.com/microsoft-edge/webview2/")
            .spawn();
        return;
    };

    #[cfg(windows)]
    let env = {
        use wry::WebViewExtWindows;
        ui.environment()
    };

    // ---- ad blocker: cached engine now, refresh in the background if stale
    let engine: Rc<RefCell<Option<adblock::Engine>>> = Rc::new(RefCell::new(None));
    let needs_build = match blocker::load_cached() {
        Some((e, stale)) => {
            *engine.borrow_mut() = Some(e);
            stale
        }
        None => true,
    };
    if needs_build {
        let lists = settings.filter_lists.clone();
        let p = proxy.clone();
        let port = bridge.port;
        // compiling big filter lists recurses deeply: give the worker a big stack
        let _ = std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(move || {
            log("adblock: downloading lists");
            if let Some(bytes) = blocker::build_serialized(&lists, port) {
                log(&format!("adblock: compiled {} KB", bytes.len() / 1024));
                let _ = p.send_event(UserEvent::AdblockReady(bytes));
            }
        });
    }

    let adblock_on = Rc::new(blocker::Gate::new(settings.adblock, &settings.adblock_allow));
    let idm_on = Rc::new(Cell::new(settings.idm));
    let mut app = App {
        window,
        ui,
        #[cfg(windows)]
        env,
        _ctx: ctx,
        proxy,
        tabs: Vec::new(),
        active: 0,
        split: None,
        last_active: None,
        next_id: 1,
        settings,
        engine,
        adblock_on,
        idm_on,
        blocked: Rc::new(Cell::new(0)),
        bridge,
        overlay: false,
        popup: None,
        extensions: crx::load_registry(),
        store: telemetry::Store::load(),
        #[cfg(windows)]
        cpu: Default::default(),
        last_sample: Instant::now(),
        monitor_range: 3600,
        monitor_open: false,
        dirty: false,
        last_content_key: Instant::now() - Duration::from_secs(5),
        stats_open: false,
        stats_h: 0.0,
        freed: None,
    };

    // ---- restore the session lazily: only the active tab gets a renderer
    if session.tabs.is_empty() {
        let home = app.settings.home_url.clone();
        app.open_tab(home, true);
    } else {
        for t in &session.tabs {
            let id = app.alloc_id();
            app.tabs.push(Tab {
                id,
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: t.pinned,
                loading: false,
                view: None,
                frozen: false,
                hidden_since: Instant::now(),
                page_url: Rc::new(RefCell::new(t.url.clone())),
            });
        }
        let idx = session.active.min(app.tabs.len() - 1);
        app.select(idx);
    }
    app.layout();
    app.refresh_extensions();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + TICK);
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => app.tick(),
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    app.save_session();
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Resized(size) => {
                    if size.width == 0 || size.height == 0 {
                        app.on_minimized();
                    } else {
                        app.layout();
                    }
                }
                WindowEvent::ScaleFactorChanged { .. } => app.layout(),
                _ => {}
            },
            Event::UserEvent(ev) => app.on_user_event(ev),
            _ => {}
        }
    });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(w.max(1.0), h.max(1.0)).into(),
    }
}

/// Windows 11: Mica (drawn by the compositor, almost free).
/// Windows 10: DWM blur behind. Acrylic is skipped on 10 because it lags
/// while the window is dragged.
fn apply_material(window: &Window, s: &Settings) {
    #[cfg(windows)]
    {
        let dark = !s.theme.ends_with("light");
        if window_vibrancy::apply_mica(window, Some(dark)).is_err() {
            let tint = if dark { (12, 20, 15, 160) } else { (240, 246, 238, 160) };
            let _ = window_vibrancy::apply_blur(window, Some(tint));
        }
    }
    #[cfg(not(windows))]
    let _ = (window, s);
}

/// Turn what was typed in the address bar into a URL. Script and file
/// schemes are refused so nothing typed there can run code.
fn to_url(input: &str, search: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    for bad in ["javascript:", "vbscript:", "data:", "file:"] {
        if lower.starts_with(bad) {
            return None;
        }
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("about:")
    {
        return Some(s.to_string());
    }
    let looks_like_host = !s.contains(' ')
        && (s.contains('.') || lower.starts_with("localhost"))
        && !s.ends_with('.');
    if looks_like_host {
        return Some(format!("https://{s}"));
    }
    Some(search.replace("%s", &percent_encode(s)))
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl App {
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|t| t.id)
    }

    fn logical_size(&self) -> (f64, f64) {
        let size = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (size.width, size.height)
    }

    /// Where pages are drawn; must match the chrome's CSS in ui.html.
    fn content_area(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.logical_size();
        let compact = self.settings.compact;
        let (x, y) = if self.settings.tab_layout == "vertical" {
            (8.0 + 244.0 + 8.0, if compact { 44.0 } else { 52.0 })
        } else {
            (0.0, if compact { 72.0 } else { 92.0 })
        };
        // the open usage card sits between the toolbar and the page
        let y = y + if self.stats_open { self.stats_h.clamp(0.0, 400.0) } else { 0.0 };
        (x, y, (w - x).max(1.0), (h - y).max(1.0))
    }

    /// (left, right) rects; right only in split view
    fn content_rects(&self) -> (Rect, Option<Rect>) {
        let (x, y, w, h) = self.content_area();
        if self.split.is_some() {
            let half = (w - 6.0) / 2.0;
            (rect(x, y, half, h), Some(rect(x + half + 6.0, y, half, h)))
        } else {
            (rect(x, y, w, h), None)
        }
    }

    fn layout(&mut self) {
        let (w, h) = self.logical_size();
        let _ = self.ui.set_bounds(rect(0.0, 0.0, w, h));
        let (left, right) = self.content_rects();
        let split_idx = self.split.and_then(|id| self.index_of(id));
        for (i, t) in self.tabs.iter().enumerate() {
            if let Some(v) = &t.view {
                let r = if Some(i) == split_idx { right.unwrap_or(left) } else { left };
                let _ = v.set_bounds(r);
                let visible = !self.overlay && (i == self.active || Some(i) == split_idx);
                let _ = v.set_visible(visible);
            }
        }
        if let Some(p) = &self.popup {
            let (x, y, w, _) = self.content_area();
            let _ = p.set_bounds(rect((x + w - 396.0).max(x), y + 6.0, 380.0, 560.0));
        }
    }

    // ---------------------------------------------------------------- tabs

    fn build_view(&self, id: u64, url: &str, page_url: Rc<RefCell<String>>) -> Option<WebView> {
        let p_ipc = self.proxy.clone();
        let p_title = self.proxy.clone();
        let p_load = self.proxy.clone();
        let p_new = self.proxy.clone();
        let p_dl = self.proxy.clone();
        let engine_popup = self.engine.clone();
        let adblock_on = self.adblock_on.clone();
        let idm_on = self.idm_on.clone();
        let popup_src = page_url.clone();
        let builder = WebViewBuilder::new()
            .with_url(url)
            .with_bounds(self.content_rects().0)
            .with_initialization_script(CONTENT_JS)
            .with_ipc_handler(move |req| {
                let _ = p_ipc.send_event(UserEvent::Content(id, req.body().clone()));
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::Title(id, title));
            })
            .with_on_page_load_handler(move |ev, url| {
                let done = matches!(ev, PageLoadEvent::Finished);
                let _ = p_load.send_event(UserEvent::Load(id, url, done));
            })
            // Hand http(s) downloads to IDM when it is installed and enabled.
            // IDM gets the address only, so downloads that need this site's
            // login may fail there; turn the option off for those.
            .with_download_started_handler(move |url, _path| {
                if !idm_on.get() || !(url.starts_with("http://") || url.starts_with("https://")) {
                    return true;
                }
                let Some(idm) = idm_path() else { return true };
                match std::process::Command::new(idm).arg("/d").arg(&url).spawn() {
                    Ok(_) => {
                        let _ = p_dl.send_event(UserEvent::Toast("Sent to IDM".into()));
                        false
                    }
                    Err(_) => true,
                }
            })
            // window.open / target=_blank: opened as a tab, unless the ad
            // engine says it is an ad popup.
            .with_new_window_req_handler(move |url, _features| {
                let is_ad = adblock_on.applies_to(&popup_src.borrow())
                    && engine_popup.borrow().as_ref().is_some_and(|e| {
                        blocker::should_block(e, &url, &popup_src.borrow(), "popup")
                    });
                if !is_ad {
                    let _ = p_new.send_event(UserEvent::OpenTab(url));
                }
                NewWindowResponse::Deny
            });
        #[cfg(windows)]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            builder.with_environment(self.env.clone())
        };
        let view = builder.build_as_child(&self.window).ok()?;
        #[cfg(windows)]
        win::attach_blocker(
            &view,
            self.engine.clone(),
            page_url,
            self.adblock_on.clone(),
            self.blocked.clone(),
        );
        #[cfg(not(windows))]
        let _ = page_url;
        Some(view)
    }

    fn open_tab(&mut self, url: String, activate: bool) {
        let id = self.alloc_id();
        let page_url = Rc::new(RefCell::new(url.clone()));
        let insert_at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        let view = if activate { self.build_view(id, &url, page_url.clone()) } else { None };
        if let Some(v) = &view {
            let _ = v.set_visible(false);
        }
        self.tabs.insert(
            insert_at,
            Tab {
                id,
                url: url.clone(),
                title: String::new(),
                pinned: false,
                loading: activate,
                view,
                frozen: false,
                hidden_since: Instant::now(),
                page_url,
            },
        );
        if insert_at <= self.active && self.tabs.len() > 1 && !activate {
            self.active += 1;
        }
        if activate {
            self.active_shift_fix(insert_at);
            self.select(insert_at);
        } else {
            self.push_state();
        }
        self.dirty = true;
    }

    /// keep `active` pointing at the same tab after an insert before it
    fn active_shift_fix(&mut self, inserted_at: usize) {
        if inserted_at <= self.active && self.tabs.len() > 1 {
            self.active += 1;
        }
    }

    fn ensure_view(&mut self, idx: usize) {
        if self.tabs[idx].view.is_none() {
            let (id, url, pu) = {
                let t = &self.tabs[idx];
                (t.id, t.url.clone(), t.page_url.clone())
            };
            let view = self.build_view(id, &url, pu);
            let t = &mut self.tabs[idx];
            t.view = view;
            t.loading = true;
        }
        let t = &mut self.tabs[idx];
        if let Some(v) = &t.view {
            if t.frozen {
                #[cfg(windows)]
                win::thaw(v);
                t.frozen = false;
            }
        }
    }

    fn select(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.close_popup();
        let now = Instant::now();
        // clicking the right-hand tab of a split just focuses it
        if self.split == Some(self.tabs[idx].id) {
            self.ensure_view(idx);
            if let Some(v) = &self.tabs[idx].view {
                let _ = v.focus();
            }
            self.push_state();
            return;
        }
        if idx != self.active {
            if let Some(prev) = self.tabs.get_mut(self.active) {
                prev.hidden_since = now;
                self.last_active = Some(prev.id);
            }
        }
        self.active = idx;
        self.ensure_view(idx);
        if let Some(r) = self.split.and_then(|id| self.index_of(id)) {
            self.ensure_view(r);
        }
        self.layout();
        if let Some(v) = &self.tabs[idx].view {
            let _ = v.focus();
        }
        self.dirty = true;
        self.push_state();
    }

    fn close(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let id = self.tabs[idx].id;
        if self.split == Some(id) || self.active == idx {
            self.split = None;
        }
        // remember the totals so the next sample can say what came back
        if self.tabs[idx].view.is_some() {
            if let Some(last) = self.store.samples.last() {
                if telemetry::now().saturating_sub(last.t) <= 90 {
                    let est = last.tabs.iter().find(|t| t.id == id).map(|t| t.mb).unwrap_or(0.0);
                    self.freed = Some(FreedProbe {
                        before_mb: last.total_mb,
                        est_mb: est,
                        title: self.tabs[idx].title.clone(),
                        at: Instant::now(),
                        queried: false,
                    });
                }
            }
        }
        self.tabs.remove(idx); // dropping the WebView frees its renderer
        if self.tabs.is_empty() {
            self.active = 0;
            let home = self.settings.home_url.clone();
            self.open_tab(home, true);
            return;
        }
        let next = if idx < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.active = usize::MAX;
        self.select(next);
    }

    fn toggle_split(&mut self) {
        if self.split.take().is_some() {
            self.layout();
            self.push_state();
            return;
        }
        let active_id = self.active_id();
        let partner = self
            .last_active
            .filter(|id| Some(*id) != active_id && self.index_of(*id).is_some())
            .or_else(|| self.tabs.iter().map(|t| t.id).find(|id| Some(*id) != active_id));
        match partner {
            Some(id) => {
                self.split = Some(id);
                if let Some(i) = self.index_of(id) {
                    self.ensure_view(i);
                }
                self.layout();
                self.push_state();
            }
            None => {
                // only one tab: open the home page on the right
                let home = self.settings.home_url.clone();
                let keep = self.active;
                self.open_tab(home, false);
                let new_id = self.tabs[keep + 1].id;
                self.split = Some(new_id);
                self.ensure_view(keep + 1);
                self.layout();
                self.push_state();
            }
        }
    }

    fn on_minimized(&mut self) {
        #[cfg(windows)]
        for t in &self.tabs {
            if let Some(v) = &t.view {
                use wry::WebViewExtWindows;
                let _ = v.set_memory_usage_level(wry::MemoryUsageLevel::Low);
            }
        }
    }

    /// The sleeping policy, plus the monitor. Runs every few seconds.
    fn tick(&mut self) {
        let now = Instant::now();
        let s = self.settings.clone();
        let sleep_after = Duration::from_secs(s.sleep_after_secs.max(5));
        let discard_after = Duration::from_secs(s.discard_after_secs.max(30));
        let split_idx = self.split.and_then(|id| self.index_of(id));

        for (i, t) in self.tabs.iter_mut().enumerate() {
            if i == self.active || Some(i) == split_idx {
                continue;
            }
            let Some(v) = &t.view else { continue };
            #[cfg(windows)]
            if win::playing_audio(v) {
                t.hidden_since = now; // treat audible tabs as just used
                continue;
            }
            let hidden = now.duration_since(t.hidden_since);
            let protected = t.pinned && s.keep_pinned_alive;
            if hidden >= discard_after && !protected {
                log(&format!("discard: tab {i}"));
                t.view = None;
                t.frozen = false;
                continue;
            }
            if !t.frozen && hidden >= sleep_after {
                log(&format!("sleep: tab {i}"));
                #[cfg(windows)]
                win::freeze(v);
                t.frozen = true;
            }
        }

        // keep at most N hidden tabs alive: discard the ones hidden longest
        let mut live: Vec<(usize, Instant)> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                *i != self.active
                    && Some(*i) != split_idx
                    && t.view.is_some()
                    && !(t.pinned && s.keep_pinned_alive)
            })
            .map(|(i, t)| (i, t.hidden_since))
            .collect();
        if live.len() > s.max_live_background {
            live.sort_by_key(|(_, since)| *since);
            let extra = live.len() - s.max_live_background;
            for (i, _) in live.into_iter().take(extra) {
                #[cfg(windows)]
                if self.tabs[i].view.as_ref().is_some_and(win::playing_audio) {
                    continue;
                }
                self.tabs[i].view = None;
                self.tabs[i].frozen = false;
            }
        }

        // sample every 30 s normally, every 5 s while the usage card is open,
        // and once ~2 s after a tab closes to measure what it gave back
        let every = if self.stats_open { 5 } else { s.telemetry_every.max(10) };
        let probe_due = self
            .freed
            .as_ref()
            .is_some_and(|p| !p.queried && now.duration_since(p.at) >= Duration::from_secs(2));
        if probe_due
            || ((s.telemetry || self.stats_open)
                && now.duration_since(self.last_sample) >= Duration::from_secs(every).saturating_sub(Duration::from_millis(300)))
        {
            self.last_sample = now;
            if let Some(p) = self.freed.as_mut() {
                if now.duration_since(p.at) >= Duration::from_secs(2) {
                    p.queried = true;
                }
            }
            #[cfg(windows)]
            win::query_processes(&self.env, self.proxy.clone());
        }
        if self.freed.as_ref().is_some_and(|p| now.duration_since(p.at) > Duration::from_secs(30)) {
            self.freed = None;
        }

        if self.dirty {
            self.save_session();
            self.dirty = false;
        }
        self.push_state();
    }

    /// Turn a process list into one monitor sample.
    fn on_procs(&mut self, procs: Vec<(u32, bool, Vec<String>)>) {
        #[cfg(windows)]
        {
            use telemetry::{host_of, proc, Sample, TabSample};
            let mut total_mb = 0.0;
            let mut total_cpu = 0.0;
            let mut shared_mb = 0.0;
            let split_idx = self.split.and_then(|id| self.index_of(id));
            let mut per_tab: Vec<(f64, f64)> = vec![(0.0, 0.0); self.tabs.len()];
            let mut pids: Vec<u32> = procs.iter().map(|p| p.0).collect();
            pids.push(proc::current_pid());

            let mut all = procs.clone();
            all.push((proc::current_pid(), false, vec![]));
            for (pid, renderer, urls) in &all {
                let Some((mb, cpu_t)) = proc::read(*pid) else { continue };
                let cpu = self.cpu.percent(*pid, cpu_t);
                total_mb += mb;
                total_cpu += cpu;
                // tabs whose page is in this renderer share it equally
                let hosts: Vec<String> = urls.iter().map(|u| host_of(u)).collect();
                let owners: Vec<usize> = if *renderer {
                    self.tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| t.view.is_some() && hosts.contains(&host_of(&t.url)))
                        .map(|(i, _)| i)
                        .collect()
                } else {
                    vec![]
                };
                if owners.is_empty() {
                    shared_mb += mb;
                } else {
                    let n = owners.len() as f64;
                    for i in owners {
                        per_tab[i].0 += mb / n;
                        per_tab[i].1 += cpu / n;
                    }
                }
            }
            self.cpu.forget_except(&pids);

            let tabs: Vec<TabSample> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, t)| TabSample {
                    id: t.id,
                    title: t.title.clone(),
                    host: host_of(&t.url),
                    state: if i == self.active || Some(i) == split_idx {
                        "active".into()
                    } else {
                        match t.state() {
                            TabState::Live => "live",
                            TabState::Frozen => "frozen",
                            TabState::Discarded => "discarded",
                        }
                        .into()
                    },
                    mb: (per_tab[i].0 * 10.0).round() / 10.0,
                    cpu: (per_tab[i].1 * 10.0).round() / 10.0,
                    audio: t.view.as_ref().is_some_and(win::playing_audio),
                    pinned: t.pinned,
                })
                .collect();
            self.store.push(Sample {
                t: telemetry::now(),
                total_mb: (total_mb * 10.0).round() / 10.0,
                total_cpu: (total_cpu * 10.0).round() / 10.0,
                tabs_open: self.tabs.len(),
                tabs_live: self.tabs.iter().filter(|t| t.view.is_some()).count(),
                shared_mb: (shared_mb * 10.0).round() / 10.0,
                tabs,
            });
            if self.monitor_open {
                self.push_monitor();
            }
            self.push_live();
            if let Some(p) = self.freed.take_if(|p| p.queried) {
                let after = self.store.samples.last().map(|s| s.total_mb).unwrap_or(p.before_mb);
                let mb = (p.before_mb - after).max(0.0);
                let pct = if p.before_mb > 0.0 { mb / p.before_mb * 100.0 } else { 0.0 };
                let msg = serde_json::json!({
                    "mb": mb.round(),
                    "pct": (pct * 10.0).round() / 10.0,
                    "est": p.est_mb.round(),
                    "title": p.title,
                });
                let _ = self.ui.evaluate_script(&format!("window.__freed&&window.__freed({msg})"));
            }
        }
        #[cfg(not(windows))]
        let _ = procs;
    }

    /// The latest sample for the usage card: totals, the heaviest tabs and a
    /// short history for its sparkline.
    fn push_live(&self) {
        let Some(last) = self.store.samples.last() else { return };
        #[cfg(windows)]
        let per_tab = win::frame_infos_safe();
        #[cfg(not(windows))]
        let per_tab = false;
        let mut tabs: Vec<_> = last
            .tabs
            .iter()
            .filter(|t| t.mb > 0.0 && self.index_of(t.id).is_some())
            .collect();
        tabs.sort_by(|a, b| b.mb.total_cmp(&a.mb));
        let total = last.total_mb.max(1.0);
        let top: Vec<_> = tabs
            .iter()
            .take(3)
            .map(|t| serde_json::json!({
                "id": t.id, "title": t.title, "host": t.host, "mb": t.mb.round(),
                "cpu": t.cpu, "pct": (t.mb / total * 1000.0).round() / 10.0,
                "audio": t.audio, "state": t.state,
            }))
            .collect();
        let hist: Vec<_> = self
            .store
            .samples
            .iter()
            .rev()
            .take(24)
            .rev()
            .map(|s| serde_json::json!([s.total_mb.round(), s.total_cpu]))
            .collect();
        let live = serde_json::json!({
            "t": last.t,
            "total_mb": last.total_mb.round(),
            "total_cpu": last.total_cpu,
            "shared_mb": last.shared_mb.round(),
            "tabs_open": self.tabs.len(),
            "tabs_live": self.tabs.iter().filter(|t| t.view.is_some()).count(),
            "per_tab": per_tab,
            "top": top,
            "hist": hist,
        });
        let _ = self.ui.evaluate_script(&format!("window.__live&&window.__live({live})"));
    }

    fn push_monitor(&self) {
        let m = self.store.summary(self.monitor_range);
        let _ = self.ui.evaluate_script(&format!("window.__monitor&&window.__monitor({m})"));
    }

    fn toast(&self, text: &str) {
        if let Ok(t) = serde_json::to_string(text) {
            let _ = self.ui.evaluate_script(&format!("window.__toast&&window.__toast({t})"));
        }
    }

    // ---------------------------------------------------------- extensions

    fn refresh_extensions(&self) {
        #[cfg(windows)]
        win::list_extensions(&self.ui, self.proxy.clone());
    }

    fn install_paths(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let is_crx = p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("crx") || e.eq_ignore_ascii_case("zip"));
            let folder = if is_crx {
                crx::unpack_crx(&p)
            } else if p.is_dir() {
                crx::import_folder(&p)
            } else {
                continue;
            };
            match folder {
                Ok(folder) => {
                    #[cfg(windows)]
                    win::add_extension(&self.ui, &folder, self.proxy.clone());
                }
                Err(e) => self.toast(&format!("Could not install: {e}")),
            }
        }
    }

    fn ext_by_id(&self, id: &str) -> Option<&crx::ExtInfo> {
        self.extensions.iter().find(|e| e.id == id)
    }

    fn close_popup(&mut self) {
        self.popup = None;
    }

    fn open_ext_popup(&mut self, id: &str) {
        let Some(e) = self.ext_by_id(id) else { return };
        if e.popup.is_empty() {
            return;
        }
        let url = format!("chrome-extension://{}/{}", e.id, e.popup.trim_start_matches('/'));
        if self.popup.take().is_some() {
            return; // second click closes it
        }
        let (x, y, w, _) = self.content_area();
        let p = self.proxy.clone();
        let b = WebViewBuilder::new()
            .with_url(url)
            .with_bounds(rect((x + w - 396.0).max(x), y + 6.0, 380.0, 560.0))
            .with_initialization_script(
                "addEventListener('keydown',e=>{if(e.key==='Escape')window.ipc.postMessage('{\"cmd\":\"closePopup\"}')},true)",
            )
            .with_ipc_handler(move |req| {
                let _ = p.send_event(UserEvent::Ui(req.body().clone()));
            });
        #[cfg(windows)]
        let b = {
            use wry::WebViewBuilderExtWindows;
            b.with_environment(self.env.clone())
        };
        self.popup = b.build_as_child(&self.window).ok();
        if let Some(v) = &self.popup {
            let _ = v.focus();
        }
    }

    // -------------------------------------------------------------- events

    fn on_user_event(&mut self, ev: UserEvent) {
        match ev {
            UserEvent::Ui(msg) => self.on_ui(&msg),
            UserEvent::Content(id, msg) => self.on_content(id, &msg),
            UserEvent::Title(id, title) => {
                if let Some(i) = self.index_of(id) {
                    self.tabs[i].title = title;
                    self.dirty = true;
                    self.push_state();
                }
            }
            UserEvent::Load(id, url, done) => {
                if let Some(i) = self.index_of(id) {
                    let t = &mut self.tabs[i];
                    t.loading = !done;
                    if !url.is_empty() && !url.starts_with("data:") {
                        t.url = url.clone();
                        *t.page_url.borrow_mut() = url;
                    }
                    self.dirty = true;
                    self.push_state();
                }
            }
            UserEvent::OpenTab(url) => self.open_tab(url, true),
            UserEvent::AdblockReady(bytes) => {
                if let Some(e) = blocker::from_serialized(&bytes) {
                    *self.engine.borrow_mut() = Some(e);
                    log("adblock: active");
                }
            }
            UserEvent::Procs(p) => self.on_procs(p),
            UserEvent::Dropped(paths) => self.install_paths(paths),
            UserEvent::ExtAdded(res, folder) => match res {
                Ok((id, name)) => {
                    let (popup, options) = crx::manifest_pages(std::path::Path::new(&folder));
                    self.extensions.retain(|e| e.id != id && e.folder != folder);
                    self.extensions.push(crx::ExtInfo {
                        id,
                        name: name.clone(),
                        folder,
                        popup,
                        options,
                        enabled: true,
                    });
                    crx::save_registry(&self.extensions);
                    self.toast(&format!("Installed {name}"));
                    self.push_state();
                }
                Err(e) => self.toast(&format!("Could not install: {e}")),
            },
            UserEvent::ExtList(list) => {
                // the engine is the truth for id, name and on/off; our
                // registry adds the folder and the popup page
                let mut out = Vec::new();
                for (id, name, enabled) in list {
                    let mut e = self.ext_by_id(&id).cloned().unwrap_or_default();
                    if e.folder.is_empty() {
                        // loaded from the folder at start: find it by name
                        if let Ok(rd) = std::fs::read_dir(crx::ext_dir()) {
                            for d in rd.flatten() {
                                let txt = std::fs::read_to_string(d.path().join("manifest.json"))
                                    .unwrap_or_default();
                                if txt.contains(&format!("\"{name}\"")) {
                                    e.folder = d.path().to_string_lossy().to_string();
                                }
                            }
                        }
                    }
                    let (popup, options) = crx::manifest_pages(std::path::Path::new(&e.folder));
                    out.push(crx::ExtInfo { id, name, enabled, popup, options, folder: e.folder });
                }
                self.extensions = out;
                crx::save_registry(&self.extensions);
                self.push_state();
            }
            UserEvent::Toast(t) => self.toast(&t),
        }
    }

    fn on_ui(&mut self, msg: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        let id = v["id"].as_u64();
        let cmd = v["cmd"].as_str().unwrap_or("");
        if !matches!(cmd, "ready" | "settings" | "extPopup" | "monitor" | "stats") {
            self.close_popup();
        }
        match cmd {
            "ready" => self.push_state(),
            "newTab" => {
                let home = self.settings.home_url.clone();
                self.open_tab(home, true);
                let _ = self.ui.focus();
                let _ = self.ui.evaluate_script("window.__focusUrl()");
            }
            "navigateNew" => {
                if let Some(url) = to_url(v["url"].as_str().unwrap_or(""), &self.settings.search_url)
                {
                    self.open_tab(url, true);
                }
            }
            "selectTab" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.select(i)
                }
            }
            "closeTab" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.close(i)
                }
            }
            "closeActive" => self.close(self.active),
            "cycle" => self.cycle(v["dir"].as_i64().unwrap_or(1)),
            "split" => self.toggle_split(),
            "pin" => {
                if let Some(i) = id.and_then(|id| self.index_of(id)) {
                    self.tabs[i].pinned = !self.tabs[i].pinned;
                    self.dirty = true;
                    self.push_state();
                }
            }
            "navigate" => {
                if let Some(url) = to_url(v["url"].as_str().unwrap_or(""), &self.settings.search_url)
                {
                    self.navigate_active(&url);
                }
            }
            "back" => self.eval_active("history.back()"),
            "forward" => self.eval_active("history.forward()"),
            "reload" => self.reload_active(),
            "overlay" => {
                self.overlay = v["on"].as_bool().unwrap_or(false);
                self.monitor_open = v["name"].as_str() == Some("monitor");
                if v["name"].as_str() == Some("ext") {
                    self.refresh_extensions();
                }
                self.layout();
                if !self.overlay {
                    if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
                        let _ = v.focus();
                    }
                }
            }
            "monitor" => {
                self.monitor_range = v["range"].as_u64().unwrap_or(3600).clamp(600, 86400);
                self.push_monitor();
            }
            "exportReport" => {
                let extra = serde_json::json!({
                    "settings": self.settings,
                    "tabs_open": self.tabs.len(),
                    "extensions": self.extensions.iter().map(|e| &e.name).collect::<Vec<_>>(),
                    "proxy_connections": self.bridge.stats.conns.load(Ordering::Relaxed),
                    "proxy_failures": self.bridge.stats.failures.load(Ordering::Relaxed),
                    "ads_blocked": self.blocked.get(),
                });
                match telemetry::export(&self.store, extra) {
                    Some(path) => {
                        self.toast(&format!("Saved {}", path.display()));
                        #[cfg(windows)]
                        let _ = std::process::Command::new("explorer")
                            .arg(format!("/select,{}", path.display()))
                            .spawn();
                    }
                    None => self.toast("Could not write the report"),
                }
            }
            "extPopup" => {
                if let Some(id) = v["id"].as_str() {
                    let id = id.to_string();
                    self.open_ext_popup(&id);
                }
            }
            "closePopup" => self.close_popup(),
            "extOptions" => {
                let url = v["id"]
                    .as_str()
                    .and_then(|id| self.ext_by_id(id))
                    .filter(|e| !e.options.is_empty())
                    .map(|e| format!("chrome-extension://{}/{}", e.id, e.options.trim_start_matches('/')));
                if let Some(url) = url {
                    self.open_tab(url, true);
                }
            }
            "extEnable" => {
                #[cfg(windows)]
                if let Some(id) = v["id"].as_str() {
                    win::extension_action(&self.ui, id, Some(v["on"].as_bool().unwrap_or(true)), self.proxy.clone());
                }
            }
            "extRemove" => {
                if let Some(id) = v["id"].as_str() {
                    #[cfg(windows)]
                    win::extension_action(&self.ui, id, None, self.proxy.clone());
                    if let Some(e) = self.ext_by_id(id) {
                        if !e.folder.is_empty() {
                            let _ = std::fs::remove_dir_all(&e.folder);
                        }
                    }
                    let id = id.to_string();
                    self.extensions.retain(|e| e.id != id);
                    crx::save_registry(&self.extensions);
                    self.push_state();
                }
            }
            "settings" => self.patch_settings(&v["patch"]),
            // usage card under the toolbar opened, closed or changed height
            "stats" => {
                let open = v["open"].as_bool().unwrap_or(false);
                let h = v["h"].as_f64().unwrap_or(0.0);
                let was = self.stats_open;
                self.stats_open = open;
                self.stats_h = if open { h } else { 0.0 };
                self.layout();
                if open && !was {
                    self.push_live();
                    // a fresh reading right away instead of waiting up to 30 s
                    self.last_sample = Instant::now();
                    #[cfg(windows)]
                    win::query_processes(&self.env, self.proxy.clone());
                }
            }
            // ad blocker on/off for the current tab's site
            "adblockSite" => {
                let Some(t) = self.tabs.get(self.active) else { return };
                let key = blocker::site_key(&t.page_url.borrow());
                if key.is_empty() {
                    return;
                }
                let allow = !v["block"].as_bool().unwrap_or(true);
                let mut list = self.settings.adblock_allow.clone();
                list.retain(|h| blocker::site_key(h) != key);
                if allow {
                    list.push(key);
                }
                self.patch_settings(&serde_json::json!({ "adblock_allow": list }));
                self.reload_active();
                self.push_state();
            }
            // pause everywhere: minutes, 0 = resume, -1 = until Lemon restarts
            "adblockPause" => {
                let mins = v["mins"].as_i64().unwrap_or(0);
                let until = match mins {
                    0 => 0,
                    m if m < 0 => u64::MAX,
                    m => telemetry::now() + m as u64 * 60,
                };
                self.adblock_on.paused_until.set(until);
                self.reload_active();
                self.push_state();
            }
            _ => {}
        }
    }

    fn on_content(&mut self, id: u64, msg: &str) {
        let Some(i) = self.index_of(id) else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(msg) else { return };
        match v["t"].as_str().unwrap_or("") {
            // page asks for its cosmetic rules; we use the URL we track,
            // never one the page claims
            "cos" => {
                let url = self.tabs[i].page_url.borrow().clone();
                if !(self.settings.cosmetic_filtering && self.adblock_on.applies_to(&url)) {
                    return;
                }
                let js = self
                    .engine
                    .borrow()
                    .as_ref()
                    .and_then(|e| blocker::cosmetic_script(e, &url));
                if let (Some(js), Some(view)) = (js, &self.tabs[i].view) {
                    let _ = view.evaluate_script(&js);
                }
            }
            // shortcuts: only from a visible tab, and rate-limited so a page
            // cannot spam tabs open or closed
            "key" => {
                let visible = i == self.active || self.split == Some(id);
                if !visible || self.last_content_key.elapsed() < Duration::from_millis(250) {
                    return;
                }
                self.last_content_key = Instant::now();
                let shift = v["shift"].as_bool() == Some(true);
                match v["k"].as_str().unwrap_or("") {
                    "escape" => self.close_popup(),
                    "t" => self.on_ui(r#"{"cmd":"newTab"}"#),
                    "w" => self.close(self.active),
                    "l" => {
                        let _ = self.ui.focus();
                        let _ = self.ui.evaluate_script("window.__focusUrl()");
                    }
                    "a" if shift => {
                        let _ = self.ui.focus();
                        let _ = self.ui.evaluate_script("window.__open('search')");
                    }
                    "s" if shift => self.toggle_split(),
                    "tab" => self.cycle(if shift { -1 } else { 1 }),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn cycle(&mut self, dir: i64) {
        let n = self.tabs.len() as i64;
        if n > 1 {
            let next = ((self.active as i64 + dir).rem_euclid(n)) as usize;
            self.select(next);
        }
    }

    fn navigate_active(&mut self, url: &str) {
        let idx = self.active;
        if let Some(t) = self.tabs.get_mut(idx) {
            t.url = url.to_string();
            *t.page_url.borrow_mut() = url.to_string();
        }
        match self.tabs.get(idx).and_then(|t| t.view.as_ref()) {
            Some(v) => {
                let _ = v.load_url(url);
                let _ = v.focus();
            }
            None => {
                self.active = usize::MAX;
                self.select(idx);
            }
        }
        self.dirty = true;
    }

    fn eval_active(&self, js: &str) {
        if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
            let _ = v.evaluate_script(js);
        }
    }

    fn reload_active(&self) {
        if let Some(Some(v)) = self.tabs.get(self.active).map(|t| t.view.as_ref()) {
            let _ = v.reload();
        }
    }

    fn patch_settings(&mut self, patch: &serde_json::Value) {
        let Ok(mut current) = serde_json::to_value(&self.settings) else { return };
        if let (Some(obj), Some(p)) = (current.as_object_mut(), patch.as_object()) {
            for (k, v) in p {
                if obj.contains_key(k) {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        if let Ok(mut new) = serde_json::from_value::<Settings>(current) {
            // New tabs open the chosen engine's page. Before 0.2.5 only the
            // address-bar search changed and new tabs kept opening DuckDuckGo,
            // which looked like the setting was ignored.
            if new.search_url != self.settings.search_url && patch.get("home_url").is_none() {
                let was_engine_home = settings::engine_home(&self.settings.search_url)
                    .is_some_and(|h| h == self.settings.home_url)
                    || settings::ENGINE_HOMES.iter().any(|(_, h)| *h == self.settings.home_url);
                if was_engine_home {
                    if let Some(h) = settings::engine_home(&new.search_url) {
                        new.home_url = h.to_string();
                    }
                }
            }
            let look_changed = new.theme != self.settings.theme;
            let layout_changed =
                new.compact != self.settings.compact || new.tab_layout != self.settings.tab_layout;
            let proxy_changed = new.proxy != self.settings.proxy;
            let engine_changed = new.search_url != self.settings.search_url;
            self.settings = new;
            self.settings.save();
            if engine_changed {
                let name = settings::engine_name(&self.settings.search_url);
                self.toast(&format!("Search engine: {name}. New tabs open it too"));
                // reopen a blank start page with the new engine
                let home = self.settings.home_url.clone();
                if let Some(t) = self.tabs.get(self.active) {
                    let on_start = settings::ENGINE_HOMES.iter().any(|(_, h)| t.url.trim_end_matches('/') == h.trim_end_matches('/'));
                    if on_start && t.url.trim_end_matches('/') != home.trim_end_matches('/') {
                        self.navigate_active(&home);
                    }
                }
            }
            self.adblock_on.on.set(self.settings.adblock);
            *self.adblock_on.allow.borrow_mut() =
                self.settings.adblock_allow.iter().map(|h| blocker::site_key(h)).collect();
            self.idm_on.set(self.settings.idm);
            if proxy_changed {
                self.bridge.set(self.settings.proxy.clone());
            }
            if look_changed {
                apply_material(&self.window, &self.settings);
            }
            if layout_changed {
                self.layout();
            }
        }
    }

    fn push_state(&self) {
        let split_idx = self.split.and_then(|id| self.index_of(id));
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                #[cfg(windows)]
                let audio = t.view.as_ref().is_some_and(win::playing_audio);
                #[cfg(not(windows))]
                let audio = false;
                serde_json::json!({
                    "id": t.id,
                    "title": t.title,
                    "url": t.url,
                    "pinned": t.pinned,
                    "loading": t.loading && t.view.is_some(),
                    "active": i == self.active,
                    "split": Some(i) == split_idx,
                    "audio": audio,
                    "state": match t.state() {
                        TabState::Live => "live",
                        TabState::Frozen => "frozen",
                        TabState::Discarded => "discarded",
                    },
                })
            })
            .collect();
        let st = &self.bridge.stats;
        let state = serde_json::json!({
            "tabs": tabs,
            "settings": self.settings,
            "blocked": self.blocked.get(),
            "adblock": {
                "site": self.tabs.get(self.active).map(|t| blocker::site_key(&t.page_url.borrow())).unwrap_or_default(),
                "site_on": self.tabs.get(self.active).is_some_and(|t| {
                    !self.adblock_on.allow.borrow().contains(&blocker::site_key(&t.page_url.borrow()))
                }),
                "paused_until": match self.adblock_on.paused_until.get() {
                    u64::MAX => -1i64,
                    0 => 0,
                    u => if u > telemetry::now() { u as i64 } else { 0 },
                },
                "now": telemetry::now(),
            },
            "split": self.split.is_some(),
            "extensions": self.extensions,
            "idm_found": idm_path().is_some(),
            "bridge": {
                "port": self.bridge.port,
                "conns": st.conns.load(Ordering::Relaxed),
                "down": st.down.load(Ordering::Relaxed),
                "up": st.up.load(Ordering::Relaxed),
                "failures": st.failures.load(Ordering::Relaxed),
            },
        });
        let _ = self
            .ui
            .evaluate_script(&format!("window.__state&&window.__state({state})"));
    }

    fn save_session(&self) {
        Session {
            tabs: self
                .tabs
                .iter()
                .map(|t| SavedTab { url: t.url.clone(), title: t.title.clone(), pinned: t.pinned })
                .collect(),
            active: self.active.min(self.tabs.len().saturating_sub(1)),
        }
        .save();
    }
}

// ------------------------------------------------------------ Windows glue
#[cfg(windows)]
mod win {
    use super::UserEvent;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use tao::event_loop::EventLoopProxy;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{
        take_pwstr, BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
        GetProcessExtendedInfosCompletedHandler, ProfileAddBrowserExtensionCompletedHandler,
        ProfileGetBrowserExtensionsCompletedHandler, TrySuspendCompletedHandler,
        WebResourceRequestedEventHandler,
    };
    use windows_core::{BOOL, HSTRING, Interface, PWSTR, w};
    use wry::{MemoryUsageLevel, WebView, WebViewExtWindows};

    /// Stop timers and scripts and ask the renderer to drop what it can.
    pub fn freeze(view: &WebView) {
        let _ = view.set_memory_usage_level(MemoryUsageLevel::Low);
        unsafe {
            if let Ok(w3) = view.webview().cast::<ICoreWebView2_3>() {
                let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = w3.TrySuspend(&handler);
            }
        }
    }

    pub fn thaw(view: &WebView) {
        let _ = view.set_memory_usage_level(MemoryUsageLevel::Normal);
        unsafe {
            if let Ok(w3) = view.webview().cast::<ICoreWebView2_3>() {
                let _ = w3.Resume();
            }
        }
    }

    pub fn playing_audio(view: &WebView) -> bool {
        unsafe {
            if let Ok(w8) = view.webview().cast::<ICoreWebView2_8>() {
                let mut playing = BOOL::default();
                if w8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                    return playing.as_bool();
                }
            }
        }
        false
    }

    fn pwstr<F: FnOnce(&mut PWSTR) -> windows_core::Result<()>>(f: F) -> String {
        let mut p = PWSTR::null();
        if f(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
    }

    /// WebView2 runtimes before 159.0.4399 crash (access violation) inside
    /// ICoreWebView2FrameInfoCollectionIterator::GetCurrent when it is called
    /// from the GetProcessExtendedInfos callback: MicrosoftEdge/WebView2Feedback
    /// #5793, regression in 156.x, fixed in 159.0.4399.0. On those runtimes we
    /// read processes only and never touch frame infos.
    pub fn frame_infos_safe() -> bool {
        thread_local! {
            static SAFE: bool = {
                let v = wry::webview_version().unwrap_or_default();
                let n: Vec<u64> = v.split('.').map(|x| x.parse().unwrap_or(0)).collect();
                let ok = n.len() >= 3 && (n[0] > 159 || (n[0] == 159 && n[2] >= 4399));
                crate::log(&format!("WebView2 runtime {v}; per-tab attribution {}", if ok { "on" } else { "off (runtime bug #5793)" }));
                ok
            };
        }
        SAFE.with(|s| *s)
    }

    /// Every engine process with the main-frame pages it hosts.
    pub fn query_processes(env: &ICoreWebView2Environment, proxy: EventLoopProxy<UserEvent>) {
        let frames_ok = frame_infos_safe();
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
                        let renderer = kind == COREWEBVIEW2_PROCESS_KIND_RENDERER;
                        let mut urls = Vec::new();
                        let frames = if frames_ok && renderer {
                            info.AssociatedFrameInfos().and_then(|c| c.GetIterator()).ok()
                        } else {
                            None
                        };
                        if let Some(it) = frames {
                            let mut has = BOOL::default();
                            let _ = it.HasCurrent(&mut has);
                            let mut guard = 0;
                            while has.as_bool() && guard < 500 {
                                guard += 1;
                                if let Ok(f) = it.GetCurrent() {
                                    let main = f
                                        .cast::<ICoreWebView2FrameInfo2>()
                                        .ok()
                                        .map(|f2| {
                                            let mut k = COREWEBVIEW2_FRAME_KIND::default();
                                            let _ = f2.FrameKind(&mut k);
                                            k == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME
                                        })
                                        .unwrap_or(true);
                                    if main {
                                        urls.push(pwstr(|p| f.Source(p)));
                                    }
                                }
                                if it.MoveNext(&mut has).is_err() {
                                    break;
                                }
                            }
                        }
                        out.push((pid as u32, renderer, urls));
                    }
                }
                let _ = proxy.send_event(UserEvent::Procs(out));
                Ok(())
            }));
            let _ = env13.GetProcessExtendedInfos(&handler);
        }
    }

    fn profile(view: &WebView) -> Option<ICoreWebView2Profile7> {
        unsafe { view.webview().cast::<ICoreWebView2_13>().ok()?.Profile().ok()?.cast().ok() }
    }

    pub fn add_extension(ui: &WebView, folder: &std::path::Path, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else {
            let _ = proxy.send_event(UserEvent::ExtAdded(
                Err("this WebView2 runtime has no extension support; update Edge WebView2".into()),
                String::new(),
            ));
            return;
        };
        let folder_s = folder.to_string_lossy().to_string();
        let p2 = proxy.clone();
        let f2 = folder_s.clone();
        unsafe {
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |hr, ext| {
                let res = match (hr, ext) {
                    (Ok(()), Some(ext)) => {
                        let id = pwstr(|p| ext.Id(p));
                        let name = pwstr(|p| ext.Name(p));
                        Ok((id, name))
                    }
                    (Err(e), _) => Err(e.message().to_string()),
                    _ => Err("the engine refused this extension".into()),
                };
                let _ = p2.send_event(UserEvent::ExtAdded(res, f2));
                Ok(())
            }));
            if let Err(e) = profile.AddBrowserExtension(&HSTRING::from(folder_s.as_str()), &handler) {
                let _ = proxy.send_event(UserEvent::ExtAdded(Err(e.message().to_string()), folder_s));
            }
        }
    }

    pub fn list_extensions(ui: &WebView, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else { return };
        unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                let mut out = Vec::new();
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        let mut on = BOOL::default();
                        let _ = e.IsEnabled(&mut on);
                        out.push((pwstr(|p| e.Id(p)), pwstr(|p| e.Name(p)), on.as_bool()));
                    }
                }
                let _ = proxy.send_event(UserEvent::ExtList(out));
                Ok(())
            }));
            let _ = profile.GetBrowserExtensions(&handler);
        }
    }

    /// enable: Some(on/off); None removes the extension.
    pub fn extension_action(ui: &WebView, id: &str, enable: Option<bool>, proxy: EventLoopProxy<UserEvent>) {
        let Some(profile) = profile(ui) else { return };
        let id = id.to_string();
        let ui_proxy = proxy.clone();
        unsafe {
            let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |_hr, list| {
                if let Some(list) = list {
                    let mut n = 0u32;
                    list.Count(&mut n)?;
                    for i in 0..n {
                        let Ok(e) = list.GetValueAtIndex(i) else { continue };
                        if pwstr(|p| e.Id(p)) != id {
                            continue;
                        }
                        let p = ui_proxy.clone();
                        match enable {
                            Some(on) => {
                                let h = BrowserExtensionEnableCompletedHandler::create(Box::new(move |_| {
                                    let _ = p.send_event(UserEvent::Toast(
                                        if on { "Extension on" } else { "Extension off" }.into(),
                                    ));
                                    Ok(())
                                }));
                                let _ = e.Enable(on, &h);
                            }
                            None => {
                                let h = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                                    let _ = p.send_event(UserEvent::Toast("Extension removed".into()));
                                    Ok(())
                                }));
                                let _ = e.Remove(&h);
                            }
                        }
                    }
                }
                Ok(())
            }));
            let _ = profile.GetBrowserExtensions(&handler);
        }
        let _ = proxy;
    }

    /// Network-level blocking: every request of the tab (frames and workers
    /// included where the runtime allows) is checked against Brave's engine
    /// and answered with an empty 403 when it matches. Top-level documents
    /// are never blocked, so a page cannot go blank by mistake.
    pub fn attach_blocker(
        view: &WebView,
        engine: Rc<RefCell<Option<adblock::Engine>>>,
        page_url: Rc<RefCell<String>>,
        enabled: Rc<crate::blocker::Gate>,
        blocked: Rc<Cell<u64>>,
    ) {
        let webview = view.webview();
        let env = view.environment();
        unsafe {
            let added = webview
                .cast::<ICoreWebView2_22>()
                .and_then(|w22| {
                    w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                        w!("*"),
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                    )
                })
                .is_ok();
            if !added {
                let _ = webview
                    .AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
            }
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if !enabled.applies_to(&page_url.borrow()) {
                    return Ok(());
                }
                let guard = engine.borrow();
                let Some(engine) = guard.as_ref() else { return Ok(()) };
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;
                if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                    return Ok(());
                }
                let request = args.Request()?;
                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                let source = page_url.borrow();
                match crate::blocker::verdict(
                    engine,
                    &uri,
                    &source,
                    crate::blocker::request_type(ctx.0),
                ) {
                    crate::blocker::Verdict::Allow => {}
                    crate::blocker::Verdict::Block => {
                        let response =
                            env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                        args.SetResponse(&response)?;
                        blocked.set(blocked.get() + 1);
                    }
                    // a harmless stand-in keeps "disable your ad blocker" checks quiet
                    crate::blocker::Verdict::Redirect(mime, body) => {
                        use windows::Win32::UI::Shell::SHCreateMemStream;
                        let stream = SHCreateMemStream(Some(&body));
                        let headers = HSTRING::from(format!(
                            "Content-Type: {mime}\r\nAccess-Control-Allow-Origin: *"
                        ));
                        let response =
                            env.CreateWebResourceResponse(stream.as_ref(), 200, w!("OK"), &headers)?;
                        args.SetResponse(&response)?;
                        blocked.set(blocked.get() + 1);
                    }
                }
                Ok(())
            }));
            let mut token = 0i64;
            let _ = webview.add_WebResourceRequested(&handler, &mut token);
        }
    }
}

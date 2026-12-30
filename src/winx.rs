//! 0.4.3: Windows/WebView2 plumbing for downloads, zoom, find / print /
//! save as / developer tools, site permissions, clearing browsing data,
//! folder and file dialogs, opening files and default-browser registration.
//! Everything here runs on the window's thread (WebView2 calls back there).

use crate::UserEvent;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tao::event_loop::EventLoopProxy;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BytesReceivedChangedEventHandler, ClearBrowsingDataCompletedHandler, DownloadStartingEventHandler,
    FindStartCompletedHandler, GetNonDefaultPermissionSettingsCompletedHandler, SetPermissionStateCompletedHandler,
    ShowSaveAsUICompletedHandler, StateChangedEventHandler, ZoomFactorChangedEventHandler, take_pwstr,
};
use windows_core::{BOOL, HSTRING, Interface, PWSTR};
use wry::{WebView, WebViewExtWindows};

fn pwstr<F: FnOnce(&mut PWSTR) -> windows_core::Result<()>>(f: F) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_ok() { take_pwstr(p) } else { String::new() }
}

/// One download event for the App: start, progress or a state change.
#[derive(Debug, Clone, Default)]
pub struct DlMsg {
    pub id: u64,
    pub tab: u64,
    /// "start" | "progress" | "state"
    pub kind: &'static str,
    pub url: String,
    pub mime: String,
    pub path: String,
    pub total: i64,
    pub got: i64,
    /// "progress" | "done" | "failed" | "paused" | "cancelled"
    pub state: &'static str,
    pub reason: i32,
    pub can_resume: bool,
}

thread_local! {
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// downloads waiting for Lemon to choose where they go
    static PENDING: RefCell<HashMap<u64, (ICoreWebView2DownloadStartingEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
    /// running downloads, for pause / resume / cancel. Only the engine's
    /// handle is kept (never the data); dropped when the download ends.
    static OPS: RefCell<HashMap<u64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
}

thread_local! {
    static FA: Cell<bool> = const { Cell::new(false) };
}
/// Persian labels for Lemon's own entries in the page menu
pub fn set_fa(on: bool) {
    FA.with(|f| f.set(on));
}
pub fn fa() -> bool {
    FA.with(|f| f.get())
}

/// First download id of this run: unique across restarts so history rows
/// never collide.
pub fn seed_ids(first: u64) {
    NEXT.with(|n| n.set(first));
}

fn op_state(op: &ICoreWebView2DownloadOperation) -> (&'static str, i32, i64, i64, bool) {
    unsafe {
        let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
        let _ = op.State(&mut st);
        let mut got = 0i64;
        let _ = op.BytesReceived(&mut got);
        let mut total = 0i64;
        let _ = op.TotalBytesToReceive(&mut total);
        let mut r = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
        let _ = op.InterruptReason(&mut r);
        let mut can = BOOL::default();
        let _ = op.CanResume(&mut can);
        let s = if st == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
            "done"
        } else if st == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
            // Pause() reports INTERRUPTED with USER_PAUSED (28), resumable
            match r.0 {
                28 => "paused",
                26 => "cancelled",
                _ => "failed",
            }
        } else {
            "progress"
        };
        (s, r.0, got, total, can.as_bool())
    }
}

/// Downloads of one tab. IDM (when on and installed) takes http(s)
/// downloads as before. Every other download waits (deferral) until Lemon
/// has chosen its file: the default folder, the last folder, or a Save As
/// dialog. Lemon shows its own download list, so the engine's bubble is
/// hidden (Handled); blocked/dangerous files can still be reviewed in the
/// engine's own list from the Downloads page.
pub fn attach_downloads(view: &WebView, tab: u64, proxy: EventLoopProxy<UserEvent>, idm_on: Rc<Cell<bool>>) {
    let Ok(w4) = view.webview().cast::<ICoreWebView2_4>() else { return };
    unsafe {
        let h = DownloadStartingEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let Ok(op) = args.DownloadOperation() else { return Ok(()) };
            let uri = pwstr(|p| op.Uri(p));
            let mime = pwstr(|p| op.MimeType(p));
            let mut total = 0i64;
            let _ = op.TotalBytesToReceive(&mut total);
            let suggested = pwstr(|p| args.ResultFilePath(p));
            let origin = crate::forensics::origin(&uri);
            let kind = crate::forensics::file_kind(&suggested);
            let size = if total > 0 { format!("{:.1} MB", total as f64 / 1_048_576.0) } else { "size unknown".into() };
            let web = uri.starts_with("http://") || uri.starts_with("https://");
            // 0.4.10: an extension package. On the Chrome Web Store this is
            // the engine's own install, whose address WebView2 replaces with
            // https://permanently-removed.invalid (it can never download):
            // never IDM (0.4.9 sent these to IDM and cancelled them, which
            // the store showed as "Download error: Download canceled");
            // Lemon cancels it and installs the extension itself.
            if mime.eq_ignore_ascii_case("application/x-chrome-extension") || suggested.to_ascii_lowercase().ends_with(".crx") {
                let _ = args.SetCancel(true);
                let _ = proxy.send_event(UserEvent::Download(tab, format!("start {origin} {mime} {kind} {size} -> Lemon's extension installer (engine download cancelled)"), None));
                let _ = proxy.send_event(UserEvent::CrxSeen(tab, uri, mime));
                return Ok(());
            }
            if web && idm_on.get() {
                if let Some(idm) = crate::idm_path() {
                    let _ = args.SetCancel(true);
                    let p = proxy.clone();
                    let text = format!("start {origin} {mime} {kind} {size} -> IDM");
                    let _ = std::thread::Builder::new().name("lemon-idm".into()).spawn(move || {
                        let t = std::time::Instant::now();
                        let r = std::process::Command::new(idm).arg("/d").arg(&uri).spawn();
                        let ms = t.elapsed().as_millis();
                        let (line, toast) = match r {
                            Ok(_) => (format!("{text} (IDM started in {ms} ms)"), "Sent to IDM".to_string()),
                            Err(e) => (format!("{text} FAILED to start IDM: {e}"), "Could not start IDM; turn the IDM option off and download again".to_string()),
                        };
                        let _ = p.send_event(UserEvent::Download(tab, line, Some(toast)));
                    });
                    return Ok(());
                }
            }
            let id = NEXT.with(|n| {
                let v = n.get() + 1;
                n.set(v);
                v
            });
            let _ = args.SetHandled(true);
            if let Ok(d) = args.GetDeferral() {
                PENDING.with(|m| m.borrow_mut().insert(id, (args.clone(), d)));
            }
            let _ = proxy.send_event(UserEvent::Download(tab, format!("start {origin} {mime} {kind} {size} -> Lemon (#{id})"), None));
            // progress, at most 4 times a second
            let last = Rc::new(Cell::new(0u64));
            let p = proxy.clone();
            let l2 = last.clone();
            let bh = BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(op) = sender else { return Ok(()) };
                let now = crate::now_ms();
                if now.saturating_sub(l2.get()) < 250 {
                    return Ok(());
                }
                l2.set(now);
                let (state, reason, got, total, can) = op_state(&op);
                let _ = p.send_event(UserEvent::Dl(DlMsg { id, tab, kind: "progress", got, total, state, reason, can_resume: can, ..Default::default() }));
                Ok(())
            }));
            let mut t1 = 0i64;
            let _ = op.add_BytesReceivedChanged(&bh, &mut t1);
            let p = proxy.clone();
            let sc = StateChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(op) = sender else { return Ok(()) };
                let (state, reason, got, total, can) = op_state(&op);
                let path = pwstr(|x| op.ResultFilePath(x));
                if state == "done" || state == "cancelled" || (state == "failed" && !can) {
                    OPS.with(|m| m.borrow_mut().remove(&id));
                }
                let _ = p.send_event(UserEvent::Dl(DlMsg { id, tab, kind: "state", path, got, total, state, reason, can_resume: can, ..Default::default() }));
                Ok(())
            }));
            let mut t2 = 0i64;
            let _ = op.add_StateChanged(&sc, &mut t2);
            OPS.with(|m| m.borrow_mut().insert(id, op.clone()));
            let _ = proxy.send_event(UserEvent::Dl(DlMsg {
                id,
                tab,
                kind: "start",
                url: uri,
                mime,
                path: suggested,
                total,
                state: "progress",
                ..Default::default()
            }));
            Ok(())
        }));
        let mut t = 0i64;
        let _ = w4.add_DownloadStarting(&h, &mut t);
    }
}

/// Lemon chose: Some(path) saves there, None cancels the download.
pub fn finish_download(id: u64, path: Option<&str>) {
    let Some((args, d)) = PENDING.with(|m| m.borrow_mut().remove(&id)) else { return };
    unsafe {
        match path {
            Some(p) => {
                let _ = args.SetResultFilePath(&HSTRING::from(p));
            }
            None => {
                let _ = args.SetCancel(true);
                OPS.with(|m| m.borrow_mut().remove(&id));
            }
        }
        let _ = d.Complete();
    }
}

/// pause | resume | cancel
pub fn download_action(id: u64, act: &str) -> bool {
    let Some(op) = OPS.with(|m| m.borrow().get(&id).cloned()) else { return false };
    unsafe {
        let r = match act {
            "pause" => op.Pause(),
            "resume" => op.Resume(),
            "cancel" => {
                OPS.with(|m| m.borrow_mut().remove(&id));
                op.Cancel()
            }
            _ => return false,
        };
        r.is_ok()
    }
}

pub fn download_live(id: u64) -> bool {
    OPS.with(|m| m.borrow().contains_key(&id))
}

/// The engine's own download list (to keep a file SmartScreen blocked).
pub fn open_engine_downloads(view: &WebView) {
    unsafe {
        if let Ok(w9) = view.webview().cast::<ICoreWebView2_9>() {
            let _ = w9.OpenDefaultDownloadDialog();
        }
    }
}

fn profile(view: &WebView) -> Option<ICoreWebView2Profile> {
    unsafe { view.webview().cast::<ICoreWebView2_13>().ok()?.Profile().ok() }
}

/// The engine's own default folder (used when Lemon does not set a path).
pub fn set_download_folder(view: &WebView, dir: &str) {
    if dir.is_empty() {
        return;
    }
    if let Some(p) = profile(view) {
        unsafe {
            let _ = p.SetDefaultDownloadFolderPath(&HSTRING::from(dir));
        }
    }
}

/// Password saving and form autofill (engine profile settings).
pub fn set_autofill(view: &WebView, passwords: bool, autofill: bool) {
    if let Some(p6) = profile(view).and_then(|p| p.cast::<ICoreWebView2Profile6>().ok()) {
        unsafe {
            let _ = p6.SetIsPasswordAutosaveEnabled(passwords);
            let _ = p6.SetIsGeneralAutofillEnabled(autofill);
        }
    }
}

pub fn set_devtools(view: &WebView, on: bool) {
    unsafe {
        if let Ok(s) = view.webview().Settings() {
            let _ = s.SetAreDevToolsEnabled(on);
        }
    }
}

pub fn open_devtools(view: &WebView) {
    unsafe {
        let _ = view.webview().OpenDevToolsWindow();
    }
}

pub fn print(view: &WebView) -> bool {
    unsafe {
        match view.webview().cast::<ICoreWebView2_16>() {
            Ok(w) => w.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER).is_ok(),
            Err(_) => false,
        }
    }
}

pub fn save_as(view: &WebView) -> bool {
    unsafe {
        match view.webview().cast::<ICoreWebView2_25>() {
            Ok(w) => {
                let h = ShowSaveAsUICompletedHandler::create(Box::new(|_, _| Ok(())));
                w.ShowSaveAsUI(&h).is_ok()
            }
            Err(_) => false,
        }
    }
}

/// Open the engine's find bar from the chrome (Ctrl+F in a page opens it by itself).
pub fn find(view: &WebView) -> bool {
    unsafe {
        let Ok(w28) = view.webview().cast::<ICoreWebView2_28>() else { return false };
        let Ok(env15) = view.environment().cast::<ICoreWebView2Environment15>() else { return false };
        let (Ok(f), Ok(opts)) = (w28.Find(), env15.CreateFindOptions()) else { return false };
        let _ = opts.SetShouldHighlightAllMatches(true);
        let h = FindStartCompletedHandler::create(Box::new(|_| Ok(())));
        f.Start(&opts, &h).is_ok()
    }
}

pub fn zoom(view: &WebView) -> f64 {
    unsafe {
        let mut z = 1.0f64;
        let _ = view.controller().ZoomFactor(&mut z);
        z
    }
}

pub fn set_zoom(view: &WebView, z: f64) {
    unsafe {
        let _ = view.controller().SetZoomFactor(z);
    }
}

pub fn attach_zoom(view: &WebView, tab: u64, proxy: EventLoopProxy<UserEvent>) {
    unsafe {
        let h = ZoomFactorChangedEventHandler::create(Box::new(move |sender, _| {
            if let Some(c) = sender {
                let mut z = 1.0f64;
                let _ = c.ZoomFactor(&mut z);
                let _ = proxy.send_event(UserEvent::Zoom(tab, z));
            }
            Ok(())
        }));
        let mut t = 0i64;
        let _ = view.controller().add_ZoomFactorChanged(&h, &mut t);
    }
}

/// Every site permission the user answered (allow / block), sent back as UserEvent::Perms.
pub fn list_permissions(view: &WebView, proxy: EventLoopProxy<UserEvent>) {
    let Some(p4) = profile(view).and_then(|p| p.cast::<ICoreWebView2Profile4>().ok()) else {
        let _ = proxy.send_event(UserEvent::Perms(None));
        return;
    };
    unsafe {
        let p2 = proxy.clone();
        let h = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_hr, list| {
            let mut out = vec![];
            if let Some(list) = list {
                let mut n = 0u32;
                let _ = list.Count(&mut n);
                for i in 0..n.min(500) {
                    let Ok(s) = list.GetValueAtIndex(i) else { continue };
                    let mut k = COREWEBVIEW2_PERMISSION_KIND::default();
                    let _ = s.PermissionKind(&mut k);
                    let mut st = COREWEBVIEW2_PERMISSION_STATE::default();
                    let _ = s.PermissionState(&mut st);
                    out.push((pwstr(|x| s.PermissionOrigin(x)), k.0, st.0));
                }
            }
            let _ = p2.send_event(UserEvent::Perms(Some(out)));
            Ok(())
        }));
        if p4.GetNonDefaultPermissionSettings(&h).is_err() {
            let _ = proxy.send_event(UserEvent::Perms(None));
        }
    }
}

/// state: 0 default (ask again), 1 allow, 2 deny
pub fn set_permission(view: &WebView, origin: &str, kind: i32, state: i32, proxy: EventLoopProxy<UserEvent>) {
    let Some(p4) = profile(view).and_then(|p| p.cast::<ICoreWebView2Profile4>().ok()) else { return };
    unsafe {
        let h = SetPermissionStateCompletedHandler::create(Box::new(move |_| {
            let _ = proxy.send_event(UserEvent::Later("perms_reload"));
            Ok(())
        }));
        let _ = p4.SetPermissionState(
            COREWEBVIEW2_PERMISSION_KIND(kind),
            &HSTRING::from(origin),
            COREWEBVIEW2_PERMISSION_STATE(state),
            &h,
        );
    }
}

/// Clear the engine's data of the chosen kinds between two unix times (s).
/// what: cookies (cookies + site storage), cache, passwords, autofill,
/// downloads, history (the engine's own).
pub fn clear_data(view: &WebView, what: &[String], from: f64, to: f64, proxy: EventLoopProxy<UserEvent>) -> bool {
    let Some(p2) = profile(view).and_then(|p| p.cast::<ICoreWebView2Profile2>().ok()) else { return false };
    let mut k = 0i32;
    for w in what {
        k |= match w.as_str() {
            "cookies" => COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE.0,
            "cache" => COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0,
            // 0.4.9: Lemon's own cache-cap clear: the HTTP cache only (site
            // caches of service workers stay)
            "httpcache" => COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0,
            "passwords" => COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE.0,
            "autofill" => COREWEBVIEW2_BROWSING_DATA_KINDS_GENERAL_AUTOFILL.0,
            "downloads" => COREWEBVIEW2_BROWSING_DATA_KINDS_DOWNLOAD_HISTORY.0,
            "history" => COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0,
            _ => 0,
        };
    }
    if k == 0 {
        let _ = proxy.send_event(UserEvent::Cleared(true));
        return true;
    }
    unsafe {
        let p = proxy.clone();
        let h = ClearBrowsingDataCompletedHandler::create(Box::new(move |hr| {
            let _ = p.send_event(UserEvent::Cleared(hr.is_ok()));
            Ok(())
        }));
        p2.ClearBrowsingDataInTimeRange(COREWEBVIEW2_BROWSING_DATA_KINDS(k), from, to, &h).is_ok()
    }
}

// ------------------------------------------------------------ shell

fn hwnd_of(window: &tao::window::Window) -> windows::Win32::Foundation::HWND {
    use tao::platform::windows::WindowExtWindows;
    windows::Win32::Foundation::HWND(window.hwnd() as *mut core::ffi::c_void)
}

fn item_path(item: &windows::Win32::UI::Shell::IShellItem) -> Option<String> {
    use windows::Win32::UI::Shell::SIGDN_FILESYSPATH;
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
        s
    }
}

fn shell_item(path: &str) -> Option<windows::Win32::UI::Shell::IShellItem> {
    use windows::Win32::UI::Shell::SHCreateItemFromParsingName;
    if path.is_empty() || !std::path::Path::new(path).is_dir() {
        return None;
    }
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None).ok() }
}

/// The Windows folder picker. None when cancelled.
pub fn pick_folder(window: &tao::window::Window, start: &str, title: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog};
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()?;
        let _ = d.SetOptions(o | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        let _ = d.SetTitle(&HSTRING::from(title));
        if let Some(it) = shell_item(start) {
            let _ = d.SetFolder(&it);
        }
        d.Show(Some(hwnd_of(window))).ok()?;
        item_path(&d.GetResult().ok()?)
    }
}

/// The Windows Save As dialog, opened in `folder` with `name`. None when cancelled.
pub fn save_dialog(window: &tao::window::Window, folder: &str, name: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FileSaveDialog, IFileSaveDialog};
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()?;
        let _ = d.SetOptions(o | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        if let Some(it) = shell_item(folder) {
            let _ = d.SetFolder(&it);
        }
        let _ = d.SetFileName(&HSTRING::from(name));
        if let Some(ext) = std::path::Path::new(name).extension().and_then(|e| e.to_str()) {
            let _ = d.SetDefaultExtension(&HSTRING::from(ext));
        }
        d.Show(Some(hwnd_of(window))).ok()?;
        item_path(&d.GetResult().ok()?)
    }
}

/// 0.4.8: the Windows "Open" dialog for one file of a type. None when cancelled.
pub fn open_file_dialog(window: &tao::window::Window, folder: &str, kind: &str, pattern: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FileOpenDialog, IFileOpenDialog};
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let o = d.GetOptions().ok()?;
        let _ = d.SetOptions(o | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST);
        let (k, p) = (HSTRING::from(kind), HSTRING::from(pattern));
        let spec = [COMDLG_FILTERSPEC { pszName: windows_core::PCWSTR(k.as_ptr()), pszSpec: windows_core::PCWSTR(p.as_ptr()) }];
        let _ = d.SetFileTypes(&spec);
        if let Some(it) = shell_item(folder) {
            let _ = d.SetFolder(&it);
        }
        d.Show(Some(hwnd_of(window))).ok()?;
        item_path(&d.GetResult().ok()?)
    }
}

/// Open a file with its program (as a double-click in Explorer would).
pub fn open_path(path: &str) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    unsafe {
        let r = ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
        r.0 as isize > 32
    }
}

/// 0.4.8: "Show in folder". 0.4.3–0.4.7 ran `explorer /select,<path>` through
/// std::process::Command, which wraps an argument containing a space in
/// quotes as a whole (`"/select,E:\My files\a b.zip"`); Explorer does not
/// understand that form and opens its default folder (Documents / This PC
/// on C:) instead. Now the shell's own SHOpenFolderAndSelectItems selects the
/// file (any path: spaces, commas, Persian names, other drives); Explorer
/// with a correctly quoted raw argument is the fallback. A missing file
/// opens the nearest folder that still exists. Returns false when nothing
/// could be opened.
pub fn show_in_folder(path: &str) -> bool {
    use crate::browse::{ShowTarget, show_target};
    let target = show_target(path, |p| std::path::Path::new(p).exists(), |p| std::path::Path::new(p).is_dir());
    let (sel, folder) = match target {
        ShowTarget::Select(f) => (true, f),
        ShowTarget::Folder(d) => (false, d),
        ShowTarget::Missing => return false,
    };
    std::thread::spawn(move || {
        let ok = if sel { shell_select(&folder) } else { open_path(&folder) };
        if !ok {
            use std::os::windows::process::CommandExt;
            let mut c = std::process::Command::new("explorer.exe");
            if sel {
                c.raw_arg(crate::browse::explorer_select_arg(&folder));
            } else {
                c.raw_arg(format!("\"{folder}\""));
            }
            let _ = c.spawn();
        }
    });
    true
}

fn shell_select(file: &str) -> bool {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let pidl = ILCreateFromPathW(&HSTRING::from(file));
        let ok = if pidl.is_null() {
            false
        } else {
            let r = SHOpenFolderAndSelectItems(pidl, None, 0).is_ok();
            ILFree(Some(pidl));
            r
        };
        if init {
            CoUninitialize();
        }
        ok
    }
}

/// 0.4.8: open a folder in Explorer (the shell's "open" verb, no argument quoting).
pub fn open_folder(dir: &str) -> bool {
    show_in_folder(dir)
}

/// Windows display language is Persian
pub fn system_lang_fa() -> bool {
    unsafe { (windows::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff) == 0x29 }
}

fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg")
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Register Lemon as a browser for this Windows user (HKCU, no admin):
/// http/https/.htm/.html/.pdf/.svg/.webp handlers, Capabilities and
/// RegisteredApplications, so it shows in Settings > Default apps. Windows
/// 10/11 let only the user pick the default, so the Default apps page opens.
pub fn register_browser() -> bool {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if exe.is_empty() {
        return false;
    }
    let cmd = format!("\"{exe}\" \"%1\"");
    let icon = format!("{exe},0");
    let base = r"HKCU\Software\Clients\StartMenuInternet\Lemon";
    let caps = format!(r"{base}\Capabilities");
    let mut ok = true;
    let mut add = |key: &str, name: Option<&str>, val: &str| {
        let mut a = vec!["add", key];
        match name {
            Some(n) => {
                a.push("/v");
                a.push(n);
            }
            None => a.push("/ve"),
        }
        a.extend(["/t", "REG_SZ", "/d", val, "/f"]);
        ok &= reg(&a);
    };
    add(r"HKCU\Software\Classes\LemonHTML", None, "Lemon HTML Document");
    add(r"HKCU\Software\Classes\LemonHTML", Some("FriendlyTypeName"), "Lemon HTML Document");
    add(r"HKCU\Software\Classes\LemonHTML\DefaultIcon", None, &icon);
    add(r"HKCU\Software\Classes\LemonHTML\shell\open\command", None, &cmd);
    add(r"HKCU\Software\Classes\LemonURL", None, "Lemon URL");
    add(r"HKCU\Software\Classes\LemonURL", Some("URL Protocol"), "");
    add(r"HKCU\Software\Classes\LemonURL\DefaultIcon", None, &icon);
    add(r"HKCU\Software\Classes\LemonURL\shell\open\command", None, &cmd);
    add(base, None, "Lemon");
    add(&format!(r"{base}\DefaultIcon"), None, &icon);
    add(&format!(r"{base}\shell\open\command"), None, &format!("\"{exe}\""));
    add(&caps, Some("ApplicationName"), "Lemon");
    add(&caps, Some("ApplicationDescription"), "Lemon, a light browser");
    add(&caps, Some("ApplicationIcon"), &icon);
    for ext in [".htm", ".html", ".shtml", ".xhtml", ".pdf", ".svg", ".webp"] {
        add(&format!(r"{caps}\FileAssociations"), Some(ext), "LemonHTML");
        add(&format!(r"HKCU\Software\Classes\{ext}\OpenWithProgids"), Some("LemonHTML"), "");
    }
    for p in ["http", "https"] {
        add(&format!(r"{caps}\URLAssociations"), Some(p), "LemonURL");
    }
    add(r"HKCU\Software\RegisteredApplications", Some("Lemon"), r"Software\Clients\StartMenuInternet\Lemon\Capabilities");
    ok
}

pub fn open_default_apps() {
    let _ = std::process::Command::new("explorer").arg("ms-settings:defaultapps").spawn();
}

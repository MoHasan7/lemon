//! 0.4.4: where Lemon keeps its data, moving it, its size, and free space.
//!
//! His C: drive is always nearly full. In 0.4.3 that broke three things in
//! one evening: the updater's download to %TEMP% failed ("There is not
//! enough space on the disk", os error 112), "error 39" was Windows'
//! ERROR_HANDLE_DISK_FULL, and the WebView2 browser process died with
//! 0xE0000008 (Chromium out of memory) while RAM was only 76% used: the page
//! file on C: could not grow, so Windows ran out of commit.
//!
//! * Portable Lemon keeps everything next to lemon.exe in `<lemon>\data`
//!   (settings, profiles, session, history, bookmarks, ad-block cache, logs,
//!   reports, update downloads, temp files and each profile's WebView2 user
//!   data folder with its cache, cookies, service workers, GPU cache and
//!   Crashpad). `data-location.txt` next to lemon.exe points elsewhere when
//!   the user picked another folder.
//! * Installed Lemon keeps %LOCALAPPDATA%\Lemon unless
//!   %LOCALAPPDATA%\Lemon\data-location.txt points elsewhere.
//! * TEMP/TMP of Lemon and of the engine processes it starts point at
//!   `<data>\temp`, so Chromium's own temp files leave C: too.
//! * Moving: Settings › Storage › Change… writes move.json and starts
//!   `lemon.exe --move-data <pid>`; that process waits for this one and its
//!   engine to end, copies with the Windows progress window, verifies every
//!   file and byte, switches, and only then deletes the old folder. Any
//!   failure removes the partial copy and keeps the old folder in use.
//! * First start of a portable 0.4.4 with data still in %LOCALAPPDATA%\Lemon
//!   and none next to lemon.exe asks once (default Yes) and moves it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

static ROOT: OnceLock<PathBuf> = OnceLock::new();
static SYS_TEMP: OnceLock<PathBuf> = OnceLock::new();
static EARLY: Mutex<Vec<String>> = Mutex::new(Vec::new());
static REPORT_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
/// what the start-up move did, for a toast once the chrome is ready
static MOVED: Mutex<Option<String>> = Mutex::new(None);

pub const LOW_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const CRITICAL_BYTES: u64 = 500 * 1024 * 1024;

/// Folders under a WebView2 user data folder that are pure cache: safe to
/// delete whenever the engine is not running.
pub const CACHE_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "GrShaderCache",
    "ShaderCache",
    "DawnCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
];

fn early(s: String) {
    if let Ok(mut v) = EARLY.lock() {
        v.push(s);
    }
}

/// Lines written before the data folder was known go to its lemon.log now.
pub fn flush_early() {
    let lines: Vec<String> = EARLY.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default();
    for l in lines {
        crate::log(&format!("[storage] {l}"));
    }
}

pub fn take_moved_note() -> Option<String> {
    MOVED.lock().ok().and_then(|mut m| m.take())
}

pub fn legacy_dir() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("Lemon")
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))
}

pub fn portable() -> bool {
    crate::update::kind() == "portable"
}

fn pointer_file() -> PathBuf {
    if portable() {
        exe_dir().unwrap_or_else(legacy_dir).join("data-location.txt")
    } else {
        legacy_dir().join("data-location.txt")
    }
}

/// Where data goes when the user picked nothing.
pub fn default_dir() -> PathBuf {
    if portable() {
        if let Some(d) = exe_dir() {
            return d.join("data");
        }
    }
    legacy_dir()
}

fn read_pointer() -> Option<PathBuf> {
    let t = std::fs::read_to_string(pointer_file()).ok()?;
    let t = t.trim().trim_start_matches('\u{feff}').trim();
    let p = PathBuf::from(t);
    (!t.is_empty() && p.is_absolute()).then_some(p)
}

fn write_pointer(p: &Path) -> std::io::Result<()> {
    let f = pointer_file();
    if same_path(p, &default_dir()) {
        if f.exists() {
            std::fs::remove_file(&f)?;
        }
        return Ok(());
    }
    if let Some(parent) = f.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&f, p.display().to_string())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.display().to_string().trim_end_matches(['\\', '/']).to_lowercase();
    n(a) == n(b)
}

fn inside(child: &Path, parent: &Path) -> bool {
    let c = child.display().to_string().to_lowercase();
    let p = parent.display().to_string().trim_end_matches(['\\', '/']).to_lowercase();
    c.starts_with(&format!("{p}\\")) || c.starts_with(&format!("{p}/"))
}

pub fn has_data(d: &Path) -> bool {
    ["profiles.json", "settings.json", "session.json"].iter().any(|n| d.join(n).is_file())
}

/// Empty, or holding only the installed copy's pointer file.
fn is_empty_dir(d: &Path) -> bool {
    std::fs::read_dir(d)
        .map(|r| r.flatten().all(|e| e.file_name() == "data-location.txt" || e.file_name() == ".lemon-write-test"))
        .unwrap_or(true)
}

fn writable(d: &Path) -> bool {
    if std::fs::create_dir_all(d).is_err() {
        return false;
    }
    let probe = d.join(".lemon-write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// The data folder (set once at start by init).
pub fn root() -> PathBuf {
    ROOT.get_or_init(|| {
        // only reached when init did not run (tests)
        let d = read_pointer().unwrap_or_else(default_dir);
        if has_data(&d) || writable(&d) { d } else { legacy_dir() }
    })
    .clone()
}

/// %TEMP% as Windows had it before Lemon pointed it at its data folder.
pub fn sys_temp() -> PathBuf {
    SYS_TEMP.get().cloned().unwrap_or_else(std::env::temp_dir)
}

/// Where reports and exports go: the download folder chosen in Lemon, else
/// Windows' Downloads unless it is on the system drive, else <data>\reports.
pub fn reports_dir() -> PathBuf {
    if let Some(d) = REPORT_DIR.lock().ok().and_then(|g| g.clone()).filter(|d| d.is_dir()) {
        return d;
    }
    if let Some(d) = dirs::download_dir().filter(|d| d.is_dir()) {
        if !same_drive(&d, &system_drive()) {
            return d;
        }
    }
    let d = root().join("reports");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn set_report_dir(dir: &str) {
    if let Ok(mut g) = REPORT_DIR.lock() {
        *g = (!dir.is_empty()).then(|| PathBuf::from(dir));
    }
}

pub fn system_drive() -> PathBuf {
    let d = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    PathBuf::from(format!("{}\\", d.trim_end_matches('\\')))
}

pub fn drive_of(p: &Path) -> String {
    let s = p.display().to_string();
    if s.len() >= 2 && s.as_bytes()[1] == b':' {
        return s[..2].to_uppercase();
    }
    if s.starts_with("\\\\") {
        return "network".into();
    }
    s
}

pub fn same_drive(a: &Path, b: &Path) -> bool {
    drive_of(a) == drive_of(b)
}

fn arg_after(argv: &[String], name: &str) -> Option<String> {
    argv.iter().position(|a| a == name).and_then(|i| argv.get(i + 1)).cloned()
}

// ------------------------------------------------------------------ start

/// Decide the data folder, run a pending or first-start move, point TEMP at
/// the data folder. Called first thing in main, before anything is logged.
pub fn init(argv: &[String]) {
    let _ = SYS_TEMP.set(std::env::temp_dir());
    let wait_pid = ["--move-data", "--after-update", "--after-crash"]
        .iter()
        .find_map(|f| arg_after(argv, f))
        .and_then(|p| p.parse::<u32>().ok());
    let root = decide(argv, wait_pid);
    let _ = std::fs::create_dir_all(&root);
    let _ = ROOT.set(root.clone());
    let where_ = if same_path(&root, &legacy_dir()) {
        "%LOCALAPPDATA%\\Lemon".to_string()
    } else if exe_dir().is_some_and(|e| same_path(&root, &e.join("data"))) {
        "<lemon>\\data, next to lemon.exe".to_string()
    } else {
        "a folder the user chose".to_string()
    };
    early(format!(
        "data folder on drive {}: {where_} ({} copy; system drive {})",
        drive_of(&root),
        if portable() { "portable" } else { "installed" },
        drive_of(&system_drive())
    ));
    // Lemon's and the engine's temp files (Chromium uses TEMP/TMP) go to
    // the data folder; old leftovers there are cleared
    let t = root.join("temp");
    if std::fs::create_dir_all(&t).is_ok() {
        // SAFETY: called at start-up before any other thread exists
        unsafe {
            std::env::set_var("TEMP", &t);
            std::env::set_var("TMP", &t);
        }
        clean_old(&t, 24 * 3600);
    }
    // a cache that outgrew its limit last time is deleted before the engine
    // starts (its files are free now); only when no other Lemon runs
    // 0.4.9: moved aside (a rename on the same drive, instant) instead of
    // deleted here, so a big cache on a busy disk does not delay the start;
    // a background thread deletes it once Lemon runs
    if root.join("prune-cache.flag").exists() && other_lemons(wait_pid).is_empty() {
        let was = std::fs::read_to_string(root.join("prune-cache.flag")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
        let (deleted, n) = move_caches_aside(&root);
        let _ = std::fs::remove_file(root.join("prune-cache.flag"));
        early(format!(
            "[storage] cache cap: the engine cache was {} MB at the last check (over the cap); {n} cache folders moved aside before the engine started ({} MB deleted in place), the rest deleted in the background",
            was / 1_048_576,
            deleted / 1_048_576
        ));
    }
    start_trash_cleanup(&root);
    // an old folder that could not be deleted after a move
    if let Ok(old) = std::fs::read_to_string(root.join("cleanup.txt")) {
        let old = PathBuf::from(old.trim());
        if !old.as_os_str().is_empty() && !same_path(&old, &root) && other_lemons(wait_pid).is_empty() {
            if delete_old(&old) {
                let _ = std::fs::remove_file(root.join("cleanup.txt"));
                early("removed the leftovers of the old data folder".into());
            }
        } else if old.as_os_str().is_empty() || !old.exists() {
            let _ = std::fs::remove_file(root.join("cleanup.txt"));
        }
    }
}

fn decide(argv: &[String], wait_pid: Option<u32>) -> PathBuf {
    let pointer = read_pointer();
    let mut current = pointer.clone().unwrap_or_else(default_dir);
    // the chosen folder is on a drive that is not there (USB disk unplugged)
    if let Some(p) = &pointer {
        while !p.exists() && std::fs::create_dir_all(p).is_err() {
            let fa = format!(
                "پوشهٔ داده‌های لیمو پیدا نشد:\n{}\n\nاگر دیسک جدا شده، وصلش کنید و «Retry» بزنید.\n«Ignore»: شروع با پوشهٔ پیش‌فرض (بدون داده‌های قبلی).\n\nLemon's data folder is not available. Retry after connecting the drive, Ignore to start with the default folder, Abort to close.",
                p.display()
            );
            match ask(&fa, Kind::AbortRetryIgnore) {
                Answer::Retry => continue,
                Answer::Ignore => {
                    early(format!("chosen data folder {} missing; using the default this time", p.display()));
                    current = default_dir();
                    break;
                }
                _ => std::process::exit(0),
            }
        }
    }

    // a move asked for from Settings
    if argv.iter().any(|a| a == "--move-data") {
        if let Some(to) = read_move_request(&current) {
            let _ = std::fs::remove_file(current.join("move.json"));
            wait_previous(wait_pid, &current);
            loop {
                let others = other_lemons(wait_pid);
                if others.is_empty() {
                    break;
                }
                let msg = format!(
                    "پنجره‌های دیگر لیمو هنوز باز هستند ({} مورد). آن‌ها را ببندید و «Retry» بزنید.\n\nOther Lemon windows are still open. Close them and press Retry, or Cancel to keep the data where it is.",
                    others.len()
                );
                if ask(&msg, Kind::RetryCancel) != Answer::Retry {
                    early("move cancelled: other Lemon windows open".into());
                    return current;
                }
            }
            match move_data(&current, &to) {
                Ok(note) => {
                    early(format!("moved the data folder to {}: {note}", to.display()));
                    set_moved(format!("Lemon's data is now in {} · داده‌های لیمو اکنون در این پوشه است", to.display()));
                    return to;
                }
                Err(e) => {
                    early(format!("move to {} failed, kept {}: {e}", to.display(), current.display()));
                    ask(
                        &format!(
                            "انتقال داده‌ها انجام نشد و همه‌چیز در پوشهٔ قبلی ماند.\n{e}\n\nMoving Lemon's data failed; nothing changed, the old folder is still used.\n{e}"
                        ),
                        Kind::Ok,
                    );
                    return current;
                }
            }
        }
    }

    // first start of a portable 0.4.4: data still in %LOCALAPPDATA%\Lemon
    let legacy = legacy_dir();
    if portable() && pointer.is_none() && !has_data(&current) && has_data(&legacy) && !same_path(&current, &legacy) {
        if !writable(&current) {
            early(format!("cannot write next to lemon.exe ({}); keeping %LOCALAPPDATA%\\Lemon", current.display()));
            return legacy;
        }
        wait_previous(wait_pid, &legacy);
        if !other_lemons(wait_pid).is_empty() {
            early("data still in %LOCALAPPDATA%\\Lemon; another Lemon is running, asking at the next start".into());
            return legacy;
        }
        let used = tree_size(&legacy, true);
        let msg = format!(
            "لیمو اکنون می‌تواند همهٔ داده‌هایش (تنظیمات، نمایه‌ها، تاریخچه، کوکی‌ها، کش و گزارش‌ها) را کنار خودش نگه دارد:\n{}\n\nداده‌های فعلی ({} مگابایت بدون کش) روی درایو {} هستند. منتقل شوند؟ (پیشنهادی: Yes)\nکش قدیمی منتقل نمی‌شود و پاک می‌شود.\n\nMove Lemon's data off {} into the Lemon folder? (recommended)",
            current.display(),
            used / 1_048_576,
            drive_of(&legacy),
            drive_of(&legacy)
        );
        if ask(&msg, Kind::YesNo) != Answer::Yes {
            let _ = write_pointer(&legacy);
            early("user kept the data in %LOCALAPPDATA%\\Lemon (asked once; Settings › Storage can move it)".into());
            return legacy;
        }
        match move_data(&legacy, &current) {
            Ok(note) => {
                early(format!("first start of 0.4.4 portable: moved %LOCALAPPDATA%\\Lemon to {}: {note}", current.display()));
                set_moved(format!("Lemon's data moved off {}: {note} · داده‌ها از درایو {} منتقل شد", drive_of(&legacy), drive_of(&legacy)));
                return current;
            }
            Err(e) => {
                early(format!("first-start move failed, keeping %LOCALAPPDATA%\\Lemon: {e}"));
                ask(
                    &format!("انتقال داده‌ها انجام نشد؛ لیمو با پوشهٔ قبلی باز می‌شود و دفعهٔ بعد دوباره می‌پرسد.\n{e}\n\nMoving the data failed; Lemon opens with the old folder and asks again next time."),
                    Kind::Ok,
                );
                return legacy;
            }
        }
    }
    if !has_data(&current) && !writable(&current) {
        early(format!("{} is not writable; using %LOCALAPPDATA%\\Lemon", current.display()));
        return legacy;
    }
    current
}

fn set_moved(s: String) {
    if let Ok(mut m) = MOVED.lock() {
        *m = Some(s);
    }
}

fn read_move_request(root: &Path) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("move.json")).ok()?).ok()?;
    let to = PathBuf::from(v["to"].as_str()?);
    to.is_absolute().then_some(to)
}

/// Ask the next start to move the data to `to` (Settings › Storage).
pub fn request_move(to: &Path) -> std::io::Result<()> {
    std::fs::write(root().join("move.json"), serde_json::json!({ "to": to.display().to_string() }).to_string())
}

/// The folder a picked folder turns into: the folder itself when it is
/// empty, else a "Lemon" folder inside it.
pub fn target_for(picked: &Path) -> PathBuf {
    let empty = std::fs::read_dir(picked).map(|mut r| r.next().is_none()).unwrap_or(true);
    let name = picked.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if empty || name == "lemon" || name == "lemon data" {
        picked.to_path_buf()
    } else {
        picked.join("Lemon")
    }
}

/// Why `to` cannot take the data, or None.
pub fn check_target(to: &Path) -> Option<String> {
    let from = root();
    if same_path(&from, to) {
        return Some("Lemon's data is already there · داده‌ها همین‌جا هستند".into());
    }
    if inside(to, &from) || inside(&from, to) {
        return Some("Pick a folder outside the current data folder · پوشه‌ای بیرون از پوشهٔ فعلی انتخاب کنید".into());
    }
    if let Some(exe) = exe_dir() {
        if same_path(to, &exe) {
            return Some("Pick a folder, not the Lemon program folder itself · خود پوشهٔ برنامه را انتخاب نکنید".into());
        }
    }
    if to.exists() && !is_empty_dir(to) {
        return Some("That folder is not empty · آن پوشه خالی نیست".into());
    }
    if !writable(to) {
        let _ = std::fs::remove_dir(to);
        return Some("Lemon cannot write there · لیمو نمی‌تواند آنجا بنویسد".into());
    }
    let _ = std::fs::remove_dir(to);
    None
}

// ------------------------------------------------------------------ moving

/// Copy `from` to `to`, verify, switch, delete the old one. On Err nothing
/// changed: the partial copy is gone and `from` is still the data folder.
fn move_data(from: &Path, to: &Path) -> Result<String, String> {
    if same_path(from, to) || inside(to, from) || inside(from, to) {
        return Err("the new folder is inside the old one (or the other way round)".into());
    }
    let existed = to.exists();
    std::fs::create_dir_all(to).map_err(|e| format!("cannot create {}: {e}", to.display()))?;
    if !is_empty_dir(to) {
        return Err(format!("{} is not empty", to.display()));
    }
    let rollback = |why: String| -> Result<String, String> {
        if existed {
            for e in std::fs::read_dir(to).into_iter().flatten().flatten() {
                let p = e.path();
                if e.file_name() == "data-location.txt" {
                    continue;
                }
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        } else {
            let _ = std::fs::remove_dir_all(to);
        }
        Err(why)
    };
    // cache and temp are not worth copying; removing them also frees the
    // old drive at once even if the copy fails later
    let freed_cache = prune_caches(from);
    let _ = std::fs::remove_dir_all(from.join("temp"));
    let _ = std::fs::remove_dir_all(from.join("updates"));
    let (n, bytes) = tree_count(from);
    let free = free_space(to).map(|f| f.0).unwrap_or(u64::MAX);
    if free < bytes + 64 * 1_048_576 {
        return rollback(format!(
            "not enough free space on {} ({} MB free, {} MB needed)",
            drive_of(to),
            free / 1_048_576,
            bytes / 1_048_576 + 64
        ));
    }
    if let Err(e) = copy_tree(from, to) {
        return rollback(e);
    }
    // the installed copy's pointer lives in the old folder: not data
    let _ = std::fs::remove_file(to.join("data-location.txt"));
    let _ = std::fs::remove_file(to.join("move.json"));
    let (n2, bytes2) = tree_count(to);
    let (n_ptr, b_ptr) = {
        let p = from.join("data-location.txt");
        let m = from.join("move.json");
        let c = |q: &Path| q.metadata().map(|m| (1u64, m.len())).unwrap_or((0, 0));
        let (a, b) = (c(&p), c(&m));
        (a.0 + b.0, a.1 + b.1)
    };
    if n2 != n - n_ptr || bytes2 != bytes - b_ptr {
        return rollback(format!("the copy does not match: {n2} of {} files, {bytes2} of {} bytes", n - n_ptr, bytes - b_ptr));
    }
    if let Err(e) = write_pointer(to) {
        return rollback(format!("cannot save the new location: {e}"));
    }
    let deleted = delete_old(from);
    if !deleted {
        let _ = std::fs::write(to.join("cleanup.txt"), from.display().to_string());
    }
    Ok(format!(
        "{n2} files, {} MB copied and verified{}; {} MB of old cache deleted",
        bytes2 / 1_048_576,
        if deleted { ", old folder deleted" } else { ", some old files were in use (deleted at a later start)" },
        freed_cache / 1_048_576
    ))
}

/// Delete the old data folder; the installed copy's pointer file stays.
fn delete_old(from: &Path) -> bool {
    let mut ok = true;
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == "data-location.txt") {
            continue;
        }
        let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        if r.is_err() && p.exists() {
            ok = false;
        }
    }
    if ok && !from.join("data-location.txt").exists() {
        let _ = std::fs::remove_dir(from);
    }
    ok
}

#[cfg(windows)]
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    use windows::Win32::UI::Shell::{
        FO_COPY, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_SIMPLEPROGRESS, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    use windows_core::PCWSTR;
    // double-NUL-terminated lists
    let wide = |s: String| -> Vec<u16> { s.encode_utf16().chain([0u16, 0u16]).collect() };
    let src = wide(format!("{}\\*", from.display().to_string().trim_end_matches('\\')));
    let dst = wide(to.display().to_string());
    let title: Vec<u16> = "Lemon · انتقال داده‌ها (moving data)".encode_utf16().chain([0u16]).collect();
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_COPY,
        pFrom: PCWSTR(src.as_ptr()),
        pTo: PCWSTR(dst.as_ptr()),
        fFlags: (FOF_NOCONFIRMATION.0 | FOF_NOCONFIRMMKDIR.0 | FOF_NOERRORUI.0 | FOF_SIMPLEPROGRESS.0) as u16,
        lpszProgressTitle: PCWSTR(title.as_ptr()),
        ..Default::default()
    };
    let r = unsafe { SHFileOperationW(&mut op) };
    if op.fAnyOperationsAborted.as_bool() {
        return Err("the copy was cancelled".into());
    }
    if r != 0 {
        return Err(format!("Windows could not copy the files (code 0x{r:X})"));
    }
    Ok(())
}

#[cfg(not(windows))]
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let p = e.path();
        let d = to.join(e.file_name());
        if p.is_dir() {
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            copy_tree(&p, &d)?;
        } else {
            std::fs::copy(&p, &d).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Wait for the Lemon that started this one and for its engine to let go
/// of the profile folders.
fn wait_previous(pid: Option<u32>, dir: &Path) {
    #[cfg(windows)]
    if let Some(pid) = pid {
        unsafe {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
            if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let _ = WaitForSingleObject(h, 40_000);
                let _ = CloseHandle(h);
            }
        }
    }
    let _ = pid;
    let mut locks = vec![];
    let mut add = |d: &Path| {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("profile") && e.path().is_dir() {
                locks.push(e.path().join("EBWebView").join("lockfile"));
            }
        }
    };
    add(dir);
    for e in std::fs::read_dir(dir.join("profiles")).into_iter().flatten().flatten() {
        add(&e.path());
    }
    let t0 = std::time::Instant::now();
    while locks.iter().any(|l| l.exists()) && t0.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Other running lemon.exe processes (any profile, any copy), not counting
/// this one and the one it waits for.
pub fn other_lemons(except: Option<u32>) -> Vec<u32> {
    let mut out = vec![];
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
        };
        let me = std::process::id();
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let name = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
                let pid = e.th32ProcessID;
                if (name == "lemon.exe" || name == "lemon.old.exe") && pid != me && Some(pid) != except {
                    out.push(pid);
                }
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
        }
    }
    let _ = except;
    out
}

// ------------------------------------------------------------------ sizes

/// (files, bytes) under a folder, symlinks not followed.
pub fn tree_count(dir: &Path) -> (u64, u64) {
    let mut n = 0;
    let mut b = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if let Ok(m) = e.metadata() {
                n += 1;
                b += m.len();
            }
        }
    }
    (n, b)
}

fn is_cache_dir(p: &Path) -> bool {
    p.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| CACHE_DIRS.iter().any(|c| n.eq_ignore_ascii_case(c)))
}

/// Bytes under a folder; without_cache skips the engine's cache folders.
pub fn tree_size(dir: &Path, without_cache: bool) -> u64 {
    let mut b = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !(without_cache && is_cache_dir(&e.path())) {
                    stack.push(e.path());
                }
            } else if let Ok(m) = e.metadata() {
                b += m.len();
            }
        }
    }
    b
}

/// Every WebView2 user data folder under the data folder (profile, profile1…
/// of the first profile and of profiles\<id>).
pub fn engine_dirs(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    let mut add = |d: &Path| {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("profile") && e.path().is_dir() && e.file_name() != "profiles" {
                v.push(e.path());
            }
        }
    };
    add(root);
    for e in std::fs::read_dir(root.join("profiles")).into_iter().flatten().flatten() {
        add(&e.path());
    }
    v
}

/// The cache folders inside the engine folders (any depth).
fn cache_dirs_under(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for ed in engine_dirs(root) {
        let mut stack = vec![ed];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let Ok(ft) = e.file_type() else { continue };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let p = e.path();
                if is_cache_dir(&p) {
                    out.push(p);
                } else {
                    stack.push(p);
                }
            }
        }
    }
    out
}

/// Size of the engine's caches (all profiles).
pub fn cache_size(root: &Path) -> u64 {
    cache_dirs_under(root).iter().map(|d| tree_size(d, false)).sum()
}

/// Delete the engine's caches (engine not running). Returns bytes freed.
pub fn prune_caches(root: &Path) -> u64 {
    let mut freed = 0;
    for d in cache_dirs_under(root) {
        let s = tree_size(&d, false);
        if std::fs::remove_dir_all(&d).is_ok() {
            freed += s;
        } else {
            freed += s.saturating_sub(tree_size(&d, false));
        }
    }
    freed
}

/// Move the engine's cache folders into `<data>\temp\cache-trash-*`
/// (engine not running). Returns (bytes, folders).
pub fn move_caches_aside(root: &Path) -> (u64, usize) {
    let trash = root.join("temp");
    let _ = std::fs::create_dir_all(&trash);
    let stamp = crate::now_ms();
    let (mut bytes, mut n) = (0u64, 0usize);
    for (k, d) in cache_dirs_under(root).into_iter().enumerate() {
        let to = trash.join(format!("cache-trash-{stamp}-{k}"));
        // sizes are not walked here (that is the slow part); the log line
        // gives the size of the last check instead
        if std::fs::rename(&d, &to).is_ok() {
            n += 1;
        } else {
            // locked or another drive: delete in place (rare)
            let s = tree_size(&d, false);
            if std::fs::remove_dir_all(&d).is_ok() {
                bytes += s;
                n += 1;
            }
        }
    }
    (bytes, n)
}

/// Delete moved-aside caches on a low-priority thread, 30 s after start.
pub fn start_trash_cleanup(root: &Path) {
    let trash = root.join("temp");
    let has = std::fs::read_dir(&trash).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().starts_with("cache-trash-"));
    if !has {
        return;
    }
    let _ = std::thread::Builder::new().name("lemon-trash".into()).spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        #[cfg(windows)]
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
        let mut freed = 0u64;
        for e in std::fs::read_dir(&trash).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("cache-trash-") {
                let p = e.path();
                let s = tree_size(&p, false);
                let _ = std::fs::remove_dir_all(&p);
                freed += s.saturating_sub(tree_size(&p, false));
            }
        }
        crate::log(&format!("[storage] cache cap: {} MB of old cache deleted in the background", freed / 1_048_576));
    });
}

/// (total, "Cache 210 MB, Code Cache 190 MB, ...") of the engine's caches.
pub fn cache_breakdown(root: &Path) -> (u64, String) {
    let mut by: Vec<(String, u64)> = vec![];
    for d in cache_dirs_under(root) {
        let name = d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let s = tree_size(&d, false);
        match by.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
            Some(x) => x.1 += s,
            None => by.push((name, s)),
        }
    }
    by.sort_by(|a, b| b.1.cmp(&a.1));
    let total = by.iter().map(|x| x.1).sum();
    let text = by.iter().filter(|x| x.1 >= 1_048_576).map(|(n, s)| format!("{n} {} MB", s / 1_048_576)).collect::<Vec<_>>().join(", ");
    (total, text)
}

/// 0.4.9: the cap is enforced: past the limit (was: past twice the limit,
/// so his 440 MB cache with a 256 MB cap was never trimmed) the caches are
/// moved aside at the next start. The engine's --disk-cache-size covers the
/// HTTP cache only; the code cache (compiled scripts: big for AI Studio),
/// GPU and shader caches grow on their own. Returns (total, breakdown).
pub fn check_cache_limit(limit_mb: u32) -> (u64, String) {
    let r = root();
    let (size, text) = cache_breakdown(&r);
    if limit_mb > 0 && size > limit_mb as u64 * 1_048_576 {
        let _ = std::fs::write(r.join("prune-cache.flag"), size.to_string());
    }
    (size, text)
}

/// Delete files and folders in `dir` older than `secs`.
pub fn clean_old(dir: &Path, secs: u64) {
    let now = std::time::SystemTime::now();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // 0.4.9: moved-aside caches are deleted by a background thread
        if e.file_name().to_string_lossy().starts_with("cache-trash-") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|d| d.as_secs() > secs);
        if old {
            let p = e.path();
            let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
}

/// Size breakdown of the data folder for Settings › Storage.
pub fn breakdown() -> serde_json::Value {
    let r = root();
    let mut cache = 0u64;
    let mut engine = 0u64;
    let mut adblock = 0u64;
    let mut logs = 0u64;
    let mut temp = 0u64;
    let mut other = 0u64;
    let engine_set = engine_dirs(&r);
    for ed in &engine_set {
        let all = tree_size(ed, false);
        let without = tree_size(ed, true);
        cache += all - without;
        engine += without;
    }
    let mut stack = vec![r.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() || engine_set.iter().any(|x| same_path(x, &p)) {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            if ft.is_dir() {
                if d == r && (name == "temp" || name == "updates") {
                    temp += tree_size(&p, false);
                } else if d == r && name == "reports" {
                    logs += tree_size(&p, false);
                } else {
                    stack.push(p);
                }
                continue;
            }
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if name.starts_with("adblock") || name.starts_with("lists") || name.ends_with(".dat") {
                adblock += len;
            } else if name.ends_with(".log") || name.starts_with("telemetry") || name.starts_with("lemon-diag") {
                logs += len;
            } else {
                other += len;
            }
        }
    }
    let sp = space();
    serde_json::json!({
        "path": r.display().to_string(),
        "portable": portable(),
        "default": same_path(&r, &default_dir()),
        "default_path": default_dir().display().to_string(),
        "drive": drive_of(&r),
        "sys_drive": drive_of(&system_drive()),
        "total": cache + engine + adblock + logs + temp + other,
        "cache": cache,
        "engine": engine,
        "profiles": other,
        "adblock": adblock,
        "logs": logs,
        "temp": temp,
        "space": sp.json(),
    })
}

// ------------------------------------------------------------------ free space

#[derive(Clone, Debug, Default)]
pub struct Space {
    pub data_drive: String,
    pub data_free: u64,
    pub data_total: u64,
    pub sys_drive: String,
    pub sys_free: u64,
    pub sys_total: u64,
    /// available commit (RAM + page file) and the current commit limit
    pub commit_free: u64,
    pub commit_limit: u64,
}

/// (free to this user, total) bytes on the drive holding `p`.
pub fn free_space(p: &Path) -> Option<(u64, u64)> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut q = p.to_path_buf();
        while !q.exists() {
            q = q.parent()?.to_path_buf();
        }
        let mut free = 0u64;
        let mut total = 0u64;
        GetDiskFreeSpaceExW(&windows_core::HSTRING::from(q.as_os_str()), Some(&mut free), Some(&mut total), None).ok()?;
        return Some((free, total));
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        None
    }
}

pub fn space() -> Space {
    let r = root();
    let sys = system_drive();
    let (df, dt) = free_space(&r).unwrap_or((u64::MAX, 0));
    let (sf, st) = free_space(&sys).unwrap_or((u64::MAX, 0));
    let mut s = Space {
        data_drive: drive_of(&r),
        data_free: df,
        data_total: dt,
        sys_drive: drive_of(&sys),
        sys_free: sf,
        sys_total: st,
        commit_free: u64::MAX,
        commit_limit: 0,
    };
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        if GlobalMemoryStatusEx(&mut m).is_ok() {
            s.commit_free = m.ullAvailPageFile;
            s.commit_limit = m.ullTotalPageFile;
        }
    }
    s
}

impl Space {
    /// 0 fine, 1 low (below 2 GB free / commit tight), 2 critical (below 500 MB / commit nearly gone)
    pub fn level(&self) -> u8 {
        // 0.4.5: only the data drive (engine profile, cache, blob files,
        // TEMP) and commit can make it critical. A full system drive alone
        // is level 1: what it breaks (a page file that cannot grow) shows
        // up in the commit numbers. 0.4.4 counted a full C: as critical,
        // so with Lemon's data already on E: every engine crash still
        // stopped at a MessageBox.
        let disk = self.data_free;
        if self.sys_free < LOW_BYTES && !(disk < CRITICAL_BYTES) {
            let commit_crit = self.commit_limit > 0 && (self.commit_free < 400 * 1_048_576 || self.commit_free * 100 < self.commit_limit * 4);
            return if commit_crit { 2 } else { 1 };
        }
        let commit_crit = self.commit_limit > 0 && (self.commit_free < 400 * 1_048_576 || self.commit_free * 100 < self.commit_limit * 4);
        let commit_low = self.commit_limit > 0 && (self.commit_free < 1024 * 1_048_576 || self.commit_free * 100 < self.commit_limit * 10);
        if disk < CRITICAL_BYTES || commit_crit {
            2
        } else if disk < LOW_BYTES || commit_low {
            1
        } else {
            0
        }
    }

    /// For lemon.log: drive letters and sizes only.
    pub fn summary(&self) -> String {
        let gb = |b: u64| b as f64 / 1_073_741_824.0;
        let mut s = format!("free disk {} {:.2} of {:.0} GB (system, page file)", self.sys_drive, gb(self.sys_free), gb(self.sys_total));
        if self.data_drive != self.sys_drive {
            s.push_str(&format!(", data {} {:.2} of {:.0} GB", self.data_drive, gb(self.data_free), gb(self.data_total)));
        } else {
            s.push_str(" (data on the same drive)");
        }
        if self.commit_limit > 0 {
            s.push_str(&format!(", commit {:.2} of {:.1} GB free", gb(self.commit_free), gb(self.commit_limit)));
        }
        let lvl = self.level();
        if lvl > 0 {
            s.push_str(if lvl == 2 { " [CRITICAL]" } else { " [LOW]" });
        }
        s
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "level": self.level(),
            "data_drive": self.data_drive,
            "data_free": self.data_free,
            "data_total": self.data_total,
            "sys_drive": self.sys_drive,
            "sys_free": self.sys_free,
            "sys_total": self.sys_total,
            "commit_free": self.commit_free,
            "commit_limit": self.commit_limit,
            "same": self.data_drive == self.sys_drive,
        })
    }
}

/// One line on the free space for logs (cheap: two disk queries).
pub fn space_line() -> String {
    space().summary()
}

/// The disk-full Windows errors: 112 ERROR_DISK_FULL, 39 ERROR_HANDLE_DISK_FULL.
pub fn is_disk_full(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(112) | Some(39))
}

/// Windows' Performance Options (Advanced tab has Virtual memory › Change).
pub fn open_virtual_memory() {
    let _ = std::process::Command::new("SystemPropertiesPerformance.exe").spawn();
}

pub fn open_disk_cleanup() {
    let _ = std::process::Command::new("cleanmgr.exe").spawn();
}

pub fn open_storage_settings() {
    let _ = std::process::Command::new("explorer").arg("ms-settings:storagesense").spawn();
}

/// The low-disk explanation for message boxes (fa first, then en).
pub fn low_disk_text(s: &Space) -> String {
    let gb = |b: u64| b as f64 / 1_073_741_824.0;
    format!(
        "درایو {} فقط {:.1} گیگابایت جای خالی دارد (حافظهٔ commit آزاد: {:.1} گیگابایت).\n\
         ویندوز فایل صفحه‌بندی (حافظهٔ مجازی) را روی {} نگه می‌دارد؛ وقتی جا برای بزرگ شدنش نباشد، صفحه‌ها و موتور مرورگر با خطای «کمبود حافظه» بسته می‌شوند، حتی اگر RAM پر نباشد.\n\n\
         راه‌حل: روی {} جا خالی کنید (Disk Cleanup)، یا فایل صفحه‌بندی را به درایو دیگر ببرید:\n\
         ۱. تنظیمات حافظهٔ مجازی ← زبانهٔ Advanced ← دکمهٔ Change\n\
         ۲. تیک «Automatically manage…» را بردارید\n\
         ۳. درایو دیگر (مثلاً E:) ← System managed size ← Set\n\
         ۴. درایو {} ← No paging file ← Set ← OK و ویندوز را ری‌استارت کنید\n\n\
         Drive {} has only {:.1} GB free. Windows keeps its page file there; when it cannot grow, pages and the engine crash with \"out of memory\" even with RAM left. Free space on {} or move the page file to another drive.",
        s.sys_drive,
        gb(s.sys_free),
        gb(s.commit_free.min(s.commit_limit.max(1))),
        s.sys_drive,
        s.sys_drive,
        s.sys_drive,
        s.sys_drive,
        gb(s.sys_free),
        s.sys_drive
    )
}

// ------------------------------------------------------------------ dialogs

#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Ok,
    YesNo,
    RetryCancel,
    AbortRetryIgnore,
}

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Answer {
    Yes,
    No,
    Retry,
    Ignore,
    Other,
}

/// A Windows message box (no window needed). Without Windows: Other.
pub fn ask(text: &str, kind: Kind) -> Answer {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let style = match kind {
            Kind::Ok => MB_OK | MB_ICONINFORMATION,
            Kind::YesNo => MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON1,
            Kind::RetryCancel => MB_RETRYCANCEL | MB_ICONWARNING,
            Kind::AbortRetryIgnore => MB_ABORTRETRYIGNORE | MB_ICONWARNING,
        } | MB_SETFOREGROUND
            | MB_TOPMOST;
        let r = MessageBoxW(None, &windows_core::HSTRING::from(text), windows_core::w!("Lemon · لیمو"), style);
        return match r {
            IDYES => Answer::Yes,
            IDNO => Answer::No,
            IDRETRY => Answer::Retry,
            IDIGNORE => Answer::Ignore,
            _ => Answer::Other,
        };
    }
    #[cfg(not(windows))]
    {
        let _ = (text, kind);
        Answer::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths() {
        assert!(same_path(Path::new("E:\\a\\b\\"), Path::new("e:\\A\\b")));
        assert!(inside(Path::new("E:\\a\\b\\c"), Path::new("E:\\a\\b")));
        assert!(!inside(Path::new("E:\\a\\bc"), Path::new("E:\\a\\b")));
        assert_eq!(drive_of(Path::new("e:\\x")), "E:");
    }
    #[test]
    fn move_roundtrip() {
        let base = std::env::temp_dir().join(format!("lemon-mv-{}", std::process::id()));
        let from = base.join("from");
        let to = base.join("to");
        std::fs::create_dir_all(from.join("profile/EBWebView/Default/Cache")).unwrap();
        std::fs::write(from.join("settings.json"), b"{}").unwrap();
        std::fs::write(from.join("profile/EBWebView/Default/Cookies"), b"c").unwrap();
        std::fs::write(from.join("profile/EBWebView/Default/Cache/x"), vec![0u8; 1000]).unwrap();
        let (n, b) = tree_count(&from);
        assert_eq!((n, b), (3, 1003));
        assert_eq!(cache_size(&from), 1000);
        let r = move_data(&from, &to);
        assert!(r.is_ok(), "{r:?}");
        assert!(to.join("profile/EBWebView/Default/Cookies").is_file());
        assert!(!to.join("profile/EBWebView/Default/Cache").exists());
        assert!(!from.exists());
        let _ = std::fs::remove_file(pointer_file());
        let _ = std::fs::remove_dir_all(&base);
    }
}

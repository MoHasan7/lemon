//! In-app updates from GitHub Releases (MoHasan7/lemon).
//!
//! * Check: api.github.com/repos/MoHasan7/lemon/releases/latest, at start at
//!   most once a day (main window only) and from Settings > Check for update.
//!   The request goes through Lemon's proxy bridge like every page.
//! * Download: the asset for this copy of Lemon (portable zip or installer),
//!   to <data>\updates (0.4.4; before: %TEMP%\lemon-update on C:), checked
//!   against the SHA-256 in the release's lemon-update.json manifest. A
//!   disk-full error (os error 112/39) moves on to the next folder (the
//!   Lemon folder itself for the portable copy) and ends with a clear message.
//! * Portable copy: the zip is unpacked next to lemon.exe in .lemon-update,
//!   the running lemon.exe is renamed to lemon.old.exe (Windows allows that),
//!   the new files are moved in, and the new lemon.exe is started with
//!   --after-update <pid>: it waits for this process to end, removes the old
//!   files and opens normally. User data (<lemon>\data, data-location.txt or
//!   %LOCALAPPDATA%\Lemon) and the bundled "webview2" folder are never touched.
//! * Installed copy: the installer runs silently (/VERYSILENT) once Lemon has
//!   closed, then Lemon is started again.
//! Every step is written to lemon.log with the [update] tag.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const REPO: &str = "MoHasan7/lemon";
pub const MANIFEST: &str = "lemon-update.json";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub fn log(s: &str) {
    crate::log(&format!("[update] {s}"));
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub url: String,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub page: String,
    pub published: String,
    pub portable: Option<Asset>,
    pub setup: Option<Asset>,
    pub manifest: Option<Asset>,
}

impl Release {
    /// the file this copy of Lemon updates from
    pub fn asset(&self) -> Option<&Asset> {
        if kind() == "installed" { self.setup.as_ref() } else { self.portable.as_ref() }
    }
}

#[derive(Debug)]
pub enum Msg {
    Checked(Result<Release, String>, bool),
    Progress(u64, u64),
    Downloaded(Result<PathBuf, String>),
    /// 0.4.9: the update was unpacked and the new Lemon started (worker thread)
    Applied(Result<(), String>),
}

/// When the last automatic check ran and the version the user skipped.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Memo {
    pub last_check: u64,
    pub skip: String,
}

fn memo_path() -> PathBuf {
    crate::settings::root_dir().join("update.json")
}

impl Memo {
    pub fn load() -> Self {
        std::fs::read(memo_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(memo_path(), b);
        }
    }
}

/// "0.4.10" > "0.4.9"; a leading "v" and anything after "-" or "+" are ignored
pub fn newer(candidate: &str, than: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("")
            .split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect()
    };
    let (a, b) = (parse(candidate), parse(than));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// An installed copy has Inno Setup's uninstaller next to it; a portable
/// copy has portable.txt (the marker wins when both are there).
pub fn is_installed() -> bool {
    let Some(dir) = exe_dir() else { return false };
    if dir.join("portable.txt").exists() {
        return false;
    }
    if dir.join("unins000.exe").exists() {
        return true;
    }
    let d = dir.to_string_lossy().to_lowercase();
    let under = |var: &str| std::env::var(var).ok().is_some_and(|v| !v.is_empty() && d.starts_with(&v.to_lowercase()));
    under("ProgramFiles") || under("ProgramFiles(x86)")
        || std::env::var("LOCALAPPDATA").ok().is_some_and(|v| d.starts_with(&format!("{}\\programs\\", v.to_lowercase())))
}

/// "installed" or "portable", worked out once
pub fn kind() -> &'static str {
    static KIND: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    KIND.get_or_init(|| if is_installed() { "installed" } else { "portable" })
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))
}

fn agent(bridge_port: u16, secs: u64) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let proxy = ureq::Proxy::new(&format!("socks5://127.0.0.1:{bridge_port}")).ok();
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build())
        .proxy(proxy)
        .user_agent(format!("Lemon/{CURRENT}"))
        .timeout_connect(Some(std::time::Duration::from_secs(20)))
        .timeout_global(Some(std::time::Duration::from_secs(secs)))
        .build()
        .into()
}

pub fn check(bridge_port: u16) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut r = agent(bridge_port, 30)
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    let v: serde_json::Value = r
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
    let tag = v["tag_name"].as_str().unwrap_or("").to_string();
    if tag.is_empty() {
        return Err("no release found".into());
    }
    let mut rel = Release {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        tag,
        notes: v["body"].as_str().unwrap_or("").chars().take(20_000).collect(),
        page: v["html_url"].as_str().unwrap_or("").to_string(),
        published: v["published_at"].as_str().unwrap_or("").to_string(),
        ..Default::default()
    };
    for a in v["assets"].as_array().into_iter().flatten() {
        let asset = Asset {
            name: a["name"].as_str().unwrap_or("").to_string(),
            size: a["size"].as_u64().unwrap_or(0),
            url: a["browser_download_url"].as_str().unwrap_or("").to_string(),
        };
        let n = asset.name.to_lowercase();
        if n.ends_with("-portable-x64.zip") {
            rel.portable = Some(asset);
        } else if n.ends_with("-setup-x64.exe") {
            rel.setup = Some(asset);
        } else if n == MANIFEST {
            rel.manifest = Some(asset);
        }
    }
    Ok(rel)
}

pub fn temp_dir() -> PathBuf {
    let d = crate::storage::root().join("updates");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Folders tried for the download, in order: <data>\updates, then (portable)
/// .lemon-download next to lemon.exe when that is another drive.
fn download_dirs() -> Vec<PathBuf> {
    let mut v = vec![temp_dir()];
    if kind() == "portable" {
        if let Some(d) = exe_dir() {
            let d = d.join(".lemon-download");
            if !crate::storage::same_drive(&d, &v[0]) {
                v.push(d);
            }
        }
    }
    v
}

enum DlErr {
    DiskFull(PathBuf, String),
    Other(String),
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download the asset for this copy, report progress, verify it.
pub fn download(bridge_port: u16, rel: &Release, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, String> {
    let asset = rel.asset().ok_or_else(|| format!("this release has no {} file", kind()))?.clone();
    let ag = agent(bridge_port, 60 * 60);
    // the expected checksum first: no point downloading what cannot be checked
    let want = match &rel.manifest {
        Some(m) => {
            let mut r = ag.get(&m.url).call().map_err(|e| format!("manifest: {e}"))?;
            let j: serde_json::Value = r.body_mut().with_config().limit(1024 * 1024).read_to_string().map_err(|e| format!("manifest: {e}"))
                .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("manifest: {e}")))?;
            j["assets"][&asset.name]["sha256"].as_str().map(|s| s.to_lowercase())
        }
        None => None,
    };
    let Some(want) = want else {
        return Err("the release has no checksum for this file".into());
    };
    let mut last_full = None;
    for dir in download_dirs() {
        let _ = std::fs::create_dir_all(&dir);
        if let Some((free, _)) = crate::storage::free_space(&dir) {
            if free < asset.size + 16 * 1_048_576 {
                log(&format!("{} has {} MB free; {} MB needed, trying the next folder", crate::storage::drive_of(&dir), free / 1_048_576, asset.size / 1_048_576 + 16));
                last_full = Some((dir.clone(), format!("{} MB free", free / 1_048_576)));
                continue;
            }
        }
        match fetch(&ag, &asset, &want, &dir, progress) {
            Ok(p) => return Ok(p),
            Err(DlErr::DiskFull(d, e)) => {
                log(&format!("download failed, disk full on {}: {e}; trying the next folder", crate::storage::drive_of(&d)));
                last_full = Some((d, e));
            }
            Err(DlErr::Other(e)) => return Err(e),
        }
    }
    let (d, _) = last_full.unwrap_or((temp_dir(), String::new()));
    let drive = crate::storage::drive_of(&d);
    let free = crate::storage::free_space(&d).map(|f| f.0 / 1_048_576).unwrap_or(0);
    Err(format!(
        "Not enough free space on {drive} for the update ({} MB needed, {free} MB free). Free some space or move Lemon's data in Settings › Storage, then try again · جای خالی درایو {drive} برای به‌روزرسانی کافی نیست",
        asset.size / 1_048_576 + 16
    ))
}

fn fetch(ag: &ureq::Agent, asset: &Asset, want: &str, dir: &Path, progress: &dyn Fn(u64, u64)) -> Result<PathBuf, DlErr> {
    use sha2::{Digest, Sha256};
    let io = |e: std::io::Error| if crate::storage::is_disk_full(&e) { DlErr::DiskFull(dir.to_path_buf(), e.to_string()) } else { DlErr::Other(e.to_string()) };
    log(&format!("downloading {} ({} bytes) to {}", asset.name, asset.size, dir.display()));
    let path = dir.join(&asset.name);
    let part = path.with_extension("part");
    let mut r = ag.get(&asset.url).call().map_err(|e| DlErr::Other(e.to_string()))?;
    let total = r
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(asset.size);
    let mut reader = r.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(&part).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    progress(0, total);
    let res: Result<(), DlErr> = (|| {
        loop {
            let n = reader.read(&mut buf).map_err(|e| DlErr::Other(e.to_string()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            file.write_all(&buf[..n]).map_err(io)?;
            done += n as u64;
            if last.elapsed().as_millis() >= 200 {
                last = std::time::Instant::now();
                progress(done, total);
            }
        }
        file.flush().map_err(io)?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    progress(done, total);
    let got = hex(&hasher.finalize());
    if got != want {
        let _ = std::fs::remove_file(&part);
        log(&format!("checksum mismatch: got {got}, want {want}"));
        return Err(DlErr::Other("the download is damaged (checksum does not match)".into()));
    }
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&part, &path).map_err(io)?;
    log(&format!("downloaded and verified {} (sha256 {got})", path.display()));
    Ok(path)
}

/// Swap in the update and start the new Lemon. On Ok the caller ends this
/// process right away.
pub fn apply(file: &Path, profile: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let pid = std::process::id().to_string();
    if kind() == "installed" {
        return run_installer(file, &exe, &pid);
    }
    let dir = exe.parent().ok_or("no folder")?.to_path_buf();
    let staging = dir.join(".lemon-update");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("cannot write next to lemon.exe: {e}"))?;
    log(&format!("unpacking {} to {}", file.display(), staging.display()));
    let f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = staging.join(&rel);
        if entry.is_dir() {
            let _ = std::fs::create_dir_all(&out);
            continue;
        }
        if let Some(p) = out.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut w).map_err(|e| e.to_string())?;
    }
    // a zip with everything inside one folder
    let mut root = staging.clone();
    if !root.join("lemon.exe").exists() {
        if let Some(sub) = std::fs::read_dir(&staging).ok().and_then(|rd| {
            rd.flatten().map(|e| e.path()).find(|p| p.is_dir() && p.join("lemon.exe").exists())
        }) {
            root = sub;
        }
    }
    if !root.join("lemon.exe").exists() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("the update has no lemon.exe".into());
    }
    let old = dir.join("lemon.old.exe");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("cannot replace lemon.exe: {e}"))?;
    log("renamed the running lemon.exe to lemon.old.exe");
    let mut files = vec![];
    collect(&root, &root, &mut files);
    for rel in &files {
        let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default();
        // never touch the bundled engine or the user's things
        if first == "webview2" || first == ".lemon-update" || first == "lemon.old.exe" || first == "data" || first == "data-location.txt" || first == ".lemon-download" {
            continue;
        }
        let src = root.join(rel);
        let dst = dir.join(rel);
        if let Some(p) = dst.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let res = std::fs::rename(&src, &dst).or_else(|_| std::fs::copy(&src, &dst).map(|_| ()));
        if let Err(e) = res {
            if dst == exe {
                // put the old one back so Lemon still opens
                let _ = std::fs::rename(&old, &exe);
                let _ = std::fs::remove_dir_all(&staging);
                return Err(format!("cannot write lemon.exe: {e}"));
            }
            log(&format!("could not replace {}: {e}", rel.display()));
        } else {
            log(&format!("replaced {}", rel.display()));
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("--after-update").arg(&pid).arg("--profile").arg(profile).current_dir(&dir);
    cmd.spawn().map_err(|e| {
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old, &exe);
        format!("cannot start the new lemon.exe: {e}")
    })?;
    log("started the new lemon.exe; closing this one");
    Ok(())
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(root, &p, out);
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_path_buf());
        }
    }
}

fn run_installer(setup: &Path, exe: &Path, pid: &str) -> Result<(), String> {
    let q = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Wait-Process -Id {pid} -Timeout 40 -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 1500; \
         Start-Process -FilePath '{}' -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-','/NOCANCEL' -Wait; \
         Start-Process -FilePath '{}'",
        q(setup),
        q(exe)
    );
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-Command", &script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.spawn().map_err(|e| format!("cannot start the installer: {e}"))?;
    log(&format!("installer {} will run silently after Lemon closes", setup.display()));
    Ok(())
}

/// lemon.exe --after-update <pid>: wait for the old Lemon to end, then tidy up.
pub fn after_update(argv: &[String]) -> bool {
    // 0.4.2: also after an engine crash (--after-crash <pid>, see recovery.rs)
    let crash = argv.iter().any(|a| a == "--after-crash");
    let flag = if crash { "--after-crash" } else { "--after-update" };
    let Some(pid) = argv.iter().position(|a| a == flag).and_then(|i| argv.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) else {
        return false;
    };
    log(&format!("v{CURRENT} started {}; waiting for process {pid} to end", if crash { "after an engine crash" } else { "by the updater" }));
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 40_000);
            let _ = CloseHandle(h);
        }
    }
    // the old engine processes end a moment after their window; wait until
    // they let go of the profile folders (Chromium's lockfile), at most 12 s
    let root = crate::settings::root_dir();
    let mut locks = vec![];
    let mut add = |d: &Path| {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("profile") && e.path().is_dir() {
                locks.push(e.path().join("EBWebView").join("lockfile"));
            }
        }
    };
    add(&root);
    for e in std::fs::read_dir(root.join("profiles")).into_iter().flatten().flatten() {
        add(&e.path());
    }
    // 0.4.2: no fixed 800 ms sleep any more; the lock files are polled
    // every 50 ms (Chromium deletes them when its browser process ends)
    let t0 = std::time::Instant::now();
    while locks.iter().any(|l| l.exists()) && t0.elapsed() < std::time::Duration::from_secs(12) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    log(&format!("old engine gone after {} ms", t0.elapsed().as_millis()));
    if crash {
        return false;
    }
    // tidying up is not needed for the first paint: a worker does it
    std::thread::spawn(tidy_after_update);
    log(&format!("now running v{CURRENT}"));
    true
}

fn tidy_after_update() {
    if let Some(dir) = exe_dir() {
        for _ in 0..10 {
            let old = dir.join("lemon.old.exe");
            if !old.exists() || std::fs::remove_file(&old).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        let _ = std::fs::remove_dir_all(dir.join(".lemon-update"));
        let _ = std::fs::remove_dir_all(dir.join(".lemon-download"));
    }
    // 0.4.4: the data folder's downloads, and what 0.4.3 and older left in
    // Windows' %TEMP% on C:
    let _ = std::fs::remove_dir_all(temp_dir());
    let _ = std::fs::remove_dir_all(crate::storage::sys_temp().join("lemon-update"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("0.4.0", "0.3.10"));
        assert!(super::newer("v0.4.10", "0.4.9"));
        assert!(!super::newer("0.4.0", "0.4.0"));
        assert!(!super::newer("0.3.9", "0.4.0"));
        assert!(super::newer("1.0", "0.9.9"));
    }
}

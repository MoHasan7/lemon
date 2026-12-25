//! Per-profile data: bookmarks, history, profiles and their passwords, and
//! the small file that lets a second window join a running profile.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::settings::{data_dir, root_dir};

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: PathBuf) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(path: PathBuf, value: &T) {
    if let Ok(bytes) = serde_json::to_vec(value) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

pub fn now() -> u64 {
    crate::telemetry::now()
}

// ------------------------------------------------------------- bookmarks

/// Folder ids 1 and 2 always exist: the bookmarks bar and "Other bookmarks".
pub const BAR: u64 = 1;
pub const OTHER: u64 = 2;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Node {
    pub id: u64,
    pub parent: u64,
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub folder: bool,
    #[serde(default)]
    pub added: u64,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Bookmarks {
    /// siblings keep the order they have in this list
    pub nodes: Vec<Node>,
    pub next: u64,
}

impl Bookmarks {
    pub fn load() -> Self {
        let mut b: Self = read_json(data_dir().join("bookmarks.json"));
        if b.next < 10 {
            b.next = 10;
        }
        b
    }
    pub fn save(&self) {
        write_json(data_dir().join("bookmarks.json"), self)
    }
    fn alloc(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn is_folder(&self, id: u64) -> bool {
        id == BAR || id == OTHER || self.nodes.iter().any(|n| n.id == id && n.folder)
    }
    pub fn find_url(&self, url: &str) -> Option<u64> {
        let u = url.trim_end_matches('/');
        self.nodes.iter().find(|n| !n.folder && n.url.trim_end_matches('/') == u).map(|n| n.id)
    }
    pub fn add(&mut self, parent: u64, title: &str, url: &str, folder: bool) -> u64 {
        let parent = if self.is_folder(parent) { parent } else { BAR };
        let id = self.alloc();
        self.nodes.push(Node {
            id,
            parent,
            title: title.trim().chars().take(300).collect(),
            url: if folder { String::new() } else { url.trim().to_string() },
            folder,
            added: now(),
        });
        id
    }
    pub fn edit(&mut self, id: u64, title: &str, url: Option<&str>) {
        if let Some(n) = self.nodes.iter_mut().find(|n| n.id == id) {
            n.title = title.trim().chars().take(300).collect();
            if let (false, Some(u)) = (n.folder, url) {
                if !u.trim().is_empty() {
                    n.url = u.trim().to_string();
                }
            }
        }
    }
    fn descendants(&self, id: u64) -> Vec<u64> {
        let mut out = vec![id];
        let mut i = 0;
        while i < out.len() {
            let p = out[i];
            out.extend(self.nodes.iter().filter(|n| n.parent == p).map(|n| n.id));
            i += 1;
        }
        out
    }
    pub fn delete(&mut self, id: u64) {
        if id == BAR || id == OTHER {
            return;
        }
        let gone = self.descendants(id);
        self.nodes.retain(|n| !gone.contains(&n.id));
    }
    /// Move `id` into `parent` at `index` among its new siblings.
    pub fn move_to(&mut self, id: u64, parent: u64, index: usize) {
        if !self.is_folder(parent) || self.descendants(id).contains(&parent) {
            return;
        }
        let Some(pos) = self.nodes.iter().position(|n| n.id == id) else { return };
        let mut node = self.nodes.remove(pos);
        node.parent = parent;
        let sib: Vec<usize> =
            self.nodes.iter().enumerate().filter(|(_, n)| n.parent == parent).map(|(i, _)| i).collect();
        let at = match sib.get(index) {
            Some(&i) => i,
            None => sib.last().map(|i| i + 1).unwrap_or(self.nodes.len()),
        };
        self.nodes.insert(at, node);
    }

    /// Bookmarks from Chrome, Edge or Brave on this PC. Bar items go to the
    /// bar, everything else into an "Imported" folder; known addresses are
    /// skipped so importing twice adds nothing.
    pub fn import_chromium(&mut self) -> Result<(usize, &'static str), String> {
        let local = dirs::data_local_dir().ok_or("no local app data folder")?;
        let sources = [
            ("Chrome", local.join(r"Google\Chrome\User Data\Default\Bookmarks")),
            ("Edge", local.join(r"Microsoft\Edge\User Data\Default\Bookmarks")),
            ("Brave", local.join(r"BraveSoftware\Brave-Browser\User Data\Default\Bookmarks")),
            ("Vivaldi", local.join(r"Vivaldi\User Data\Default\Bookmarks")),
        ];
        let (name, text) = sources
            .iter()
            .find_map(|(n, p)| std::fs::read_to_string(p).ok().map(|t| (*n, t)))
            .ok_or("Chrome, Edge, Brave or Vivaldi bookmarks were not found on this PC")?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let mut added = 0;
        let folder = self.add(OTHER, &format!("Imported from {name}"), "", true);
        fn walk(b: &mut Bookmarks, node: &serde_json::Value, parent: u64, added: &mut usize) {
            for c in node["children"].as_array().into_iter().flatten() {
                let title = c["name"].as_str().unwrap_or("");
                if c["type"] == "folder" {
                    let f = b.add(parent, title, "", true);
                    walk(b, c, f, added);
                } else if let Some(url) = c["url"].as_str() {
                    if b.find_url(url).is_none() {
                        b.add(parent, title, url, false);
                        *added += 1;
                    }
                }
            }
        }
        walk(self, &v["roots"]["bookmark_bar"], BAR, &mut added);
        walk(self, &v["roots"]["other"], folder, &mut added);
        walk(self, &v["roots"]["synced"], folder, &mut added);
        // drop empty folders the import made
        loop {
            let empty: Vec<u64> = self
                .nodes
                .iter()
                .filter(|n| n.folder && n.added >= now().saturating_sub(5))
                .filter(|n| !self.nodes.iter().any(|c| c.parent == n.id))
                .map(|n| n.id)
                .collect();
            if empty.is_empty() {
                break;
            }
            self.nodes.retain(|n| !empty.contains(&n.id));
        }
        Ok((added, name))
    }

    /// Netscape bookmark file, which every browser can import.
    pub fn export_html(&self) -> Option<PathBuf> {
        fn esc(s: &str) -> String {
            s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
        }
        fn write(b: &Bookmarks, parent: u64, out: &mut String, depth: usize) {
            let pad = "    ".repeat(depth);
            for n in b.nodes.iter().filter(|n| n.parent == parent) {
                if n.folder {
                    out.push_str(&format!("{pad}<DT><H3 ADD_DATE=\"{}\">{}</H3>\n{pad}<DL><p>\n", n.added, esc(&n.title)));
                    write(b, n.id, out, depth + 1);
                    out.push_str(&format!("{pad}</DL><p>\n"));
                } else {
                    out.push_str(&format!("{pad}<DT><A HREF=\"{}\" ADD_DATE=\"{}\">{}</A>\n", esc(&n.url), n.added, esc(&n.title)));
                }
            }
        }
        let mut out = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n");
        out.push_str("    <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks bar</H3>\n    <DL><p>\n");
        write(self, BAR, &mut out, 2);
        out.push_str("    </DL><p>\n");
        write(self, OTHER, &mut out, 1);
        out.push_str("</DL><p>\n");
        let dir = dirs::download_dir().unwrap_or_else(data_dir);
        let path = dir.join("lemon-bookmarks.html");
        std::fs::write(&path, out).ok()?;
        Some(path)
    }
}

// --------------------------------------------------------------- history

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub t: u64,
}

#[derive(Serialize, Deserialize, Default)]
pub struct History {
    /// oldest first, one entry per address (its latest visit)
    pub items: Vec<Visit>,
    #[serde(skip)]
    pub dirty: bool,
}

const HISTORY_MAX: usize = 20_000;

impl History {
    pub fn load() -> Self {
        read_json(data_dir().join("history.json"))
    }
    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        // another window of the profile may have written since: keep both
        let disk: History = read_json(data_dir().join("history.json"));
        if !disk.items.is_empty() {
            let mut by_url: std::collections::HashMap<String, Visit> = std::collections::HashMap::new();
            for v in disk.items.into_iter().chain(self.items.drain(..)) {
                match by_url.get(&v.url) {
                    Some(old) if old.t > v.t => {}
                    _ => {
                        by_url.insert(v.url.clone(), v);
                    }
                }
            }
            let mut all: Vec<Visit> = by_url.into_values().collect();
            all.sort_by_key(|v| v.t);
            if all.len() > HISTORY_MAX {
                let cut = all.len() - HISTORY_MAX;
                all.drain(..cut);
            }
            self.items = all;
        }
        write_json(data_dir().join("history.json"), self);
        self.dirty = false;
    }
    pub fn record(&mut self, url: &str, title: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        let title = if title.is_empty() {
            self.items.iter().rev().find(|v| v.url == url).map(|v| v.title.clone()).unwrap_or_default()
        } else {
            title.to_string()
        };
        if let Some(last) = self.items.last_mut() {
            if last.url == url {
                last.t = now();
                if !title.is_empty() {
                    last.title = title;
                }
                self.dirty = true;
                return;
            }
        }
        self.items.retain(|v| v.url != url);
        self.items.push(Visit { url: url.to_string(), title, t: now() });
        if self.items.len() > HISTORY_MAX {
            let cut = self.items.len() - HISTORY_MAX;
            self.items.drain(..cut);
        }
        self.dirty = true;
    }
    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(v) = self.items.iter_mut().rev().take(50).find(|v| v.url == url) {
            if v.title != title {
                v.title = title.to_string();
                self.dirty = true;
            }
        }
    }
    pub fn delete(&mut self, urls: &[String]) {
        self.items.retain(|v| !urls.contains(&v.url));
        self.dirty = true;
    }
    /// 0 clears everything
    pub fn clear_since(&mut self, since: u64) {
        self.items.retain(|v| since != 0 && v.t < since);
        self.dirty = true;
    }
    /// newest first; every word has to appear in the title or address
    pub fn search(&self, q: &str, limit: usize) -> Vec<&Visit> {
        let words: Vec<String> = crate::store::norm(q).split_whitespace().map(String::from).collect();
        self.items
            .iter()
            .rev()
            .filter(|v| {
                if words.is_empty() {
                    return true;
                }
                let hay = norm(&format!("{} {}", v.title, v.url));
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .take(limit)
            .collect()
    }
}

/// lower case, Arabic ي/ك as Persian ی/ک, no zero-width joiners
pub fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| *c != '\u{200c}' && *c != '\u{200d}')
        .map(|c| match c {
            'ي' | 'ى' => 'ی',
            'ك' => 'ک',
            c => c,
        })
        .collect()
}

// -------------------------------------------------------------- profiles

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(default)]
    pub salt: String,
    #[serde(default)]
    pub hash: String,
    /// bookmarks and history ask for the password too
    #[serde(default)]
    pub lock_private: bool,
    // ---- picture on the profile button (0.3.1)
    /// one or two letters; empty = first letter of the name
    #[serde(default)]
    pub initials: String,
    #[serde(default)]
    pub font: String,
    /// letter colour; empty = automatic
    #[serde(default)]
    pub fg: String,
    /// small JPEG or PNG as a data: URL
    #[serde(default)]
    pub image: String,
}

impl Profile {
    pub fn has_password(&self) -> bool {
        !self.hash.is_empty()
    }
    pub fn verify(&self, pw: &str) -> bool {
        if !self.has_password() {
            return true;
        }
        let h = hash_pw(pw, &self.salt);
        // compare every byte so timing says nothing
        h.len() == self.hash.len()
            && h.bytes().zip(self.hash.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }
    pub fn set_password(&mut self, pw: &str) {
        if pw.is_empty() {
            self.salt.clear();
            self.hash.clear();
            self.lock_private = false;
        } else {
            self.salt = random_hex(16);
            self.hash = hash_pw(pw, &self.salt);
        }
    }
}

pub fn load_profiles() -> Vec<Profile> {
    let mut list: Vec<Profile> = read_json(root_dir().join("profiles.json"));
    if !list.iter().any(|p| p.id == "default") {
        list.insert(
            0,
            Profile { id: "default".into(), name: "Main".into(), color: "#C7F24E".into(), ..Default::default() },
        );
    }
    list
}

pub fn save_profiles(list: &[Profile]) {
    write_json(root_dir().join("profiles.json"), &list)
}

/// PBKDF2-HMAC-SHA256, 120 000 rounds, hex
pub fn hash_pw(pw: &str, salt: &str) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pw.as_bytes(), salt.as_bytes(), 120_000, &mut out);
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Random hex from the OS-seeded hasher keys (good enough for salts and tokens).
pub fn random_hex(bytes: usize) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    while out.len() < bytes * 2 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out.truncate(bytes * 2);
    out
}

/// safe folder name for a new profile
pub fn new_profile_id(name: &str) -> String {
    let base: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(12)
        .collect::<String>()
        .to_lowercase();
    format!("{}-{}", if base.is_empty() { "p".into() } else { base }, &random_hex(3))
}

// ------------------------------------------------------ running instance

/// Written by the first window of a profile. Later windows of the same
/// profile must start the engine with exactly the same switches (WebView2
/// refuses two option sets on one data folder), so they copy them from here
/// and use this window's proxy bridge.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Instance {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub args: String,
    pub attempt: u32,
}

fn instance_path() -> PathBuf {
    data_dir().join("instance.json")
}

pub fn read_live_instance() -> Option<Instance> {
    let i: Instance = read_json(instance_path());
    if i.pid == 0 || i.pid == std::process::id() || !pid_alive(i.pid) {
        return None;
    }
    // the bridge has to answer too, or the pid was reused by something else
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], i.port));
    std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(400)).ok()?;
    Some(i)
}

pub fn write_instance(i: &Instance) {
    write_json(instance_path(), i)
}

fn windows_dir() -> PathBuf {
    let d = data_dir().join("windows");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn register_window() {
    let _ = std::fs::write(windows_dir().join(std::process::id().to_string()), b"");
}

pub fn unregister_window() {
    let _ = std::fs::remove_file(windows_dir().join(std::process::id().to_string()));
}

/// other windows of this profile that are still open
pub fn other_windows() -> usize {
    let me = std::process::id();
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(windows_dir()) {
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            if pid == me {
                continue;
            }
            if pid_alive(pid) {
                n += 1;
            } else {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    n
}

/// is a profile already open in some window?
pub fn profile_running(id: &str) -> bool {
    let dir = if id == "default" { root_dir() } else { root_dir().join("profiles").join(id) };
    let i: Instance = read_json(dir.join("instance.json"));
    i.pid != 0 && i.pid != std::process::id() && pid_alive(i.pid)
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
        let _ = CloseHandle(h);
        ok
    }
}

#[cfg(not(windows))]
pub fn pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

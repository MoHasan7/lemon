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
    /// `tagged`: 0.4.8 the Tagged branch (tags::export_html), may be empty
    pub fn export_html(&self, tagged: &str) -> Option<PathBuf> {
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
        out.push_str(tagged);
        out.push_str("</DL><p>\n");
        let dir = crate::storage::reports_dir();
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
    /// how many times the address was opened (0.4.1; older files read as 1)
    #[serde(default = "one")]
    pub n: u32,
}

fn one() -> u32 {
    1
}

#[derive(Serialize, Deserialize, Default)]
pub struct History {
    /// oldest first, one entry per address (its latest visit)
    pub items: Vec<Visit>,
    #[serde(skip)]
    pub dirty: bool,
    /// removed since the last save: kept out of the merge with the file
    /// (0.4.0 merged them straight back in, so deleting history or clearing
    /// it did not stick)
    #[serde(skip)]
    forget: std::collections::HashSet<String>,
    /// "clear since" asked for since the last save (unix s; 0 = everything)
    #[serde(skip)]
    cleared: Option<u64>,
}

const HISTORY_MAX: usize = 20_000;

/// The address without its #fragment (a player's #t=120 is the same page).
fn page_of(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

impl History {
    pub fn load() -> Self {
        read_json(data_dir().join("history.json"))
    }
    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        // another window of the profile may have written since: keep both
        let mut disk: History = read_json(data_dir().join("history.json"));
        if let Some(since) = self.cleared {
            disk.items.retain(|v| since != 0 && v.t < since);
        }
        if !self.forget.is_empty() {
            disk.items.retain(|v| !self.forget.contains(&v.url));
        }
        if !disk.items.is_empty() {
            let mut by_url: std::collections::HashMap<String, Visit> = std::collections::HashMap::new();
            for v in disk.items.into_iter().chain(self.items.drain(..)) {
                match by_url.get_mut(&v.url) {
                    Some(old) if old.t > v.t => old.n = old.n.max(v.n),
                    Some(old) => {
                        let n = old.n.max(v.n);
                        *old = v;
                        old.n = n;
                    }
                    None => {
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
        self.forget.clear();
        self.cleared = None;
    }
    /// A visit: the page was committed in a tab.
    pub fn record(&mut self, url: &str, title: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        let url = page_of(url);
        self.forget.remove(url);
        if let Some(last) = self.items.last_mut() {
            if last.url == url {
                last.t = now();
                if !title.is_empty() {
                    last.title = title.to_string();
                }
                self.dirty = true;
                return;
            }
        }
        let (n, old_title) = match self.items.iter().rposition(|v| v.url == url) {
            Some(i) => {
                let v = self.items.remove(i);
                (v.n.saturating_add(1), v.title)
            }
            None => (1, String::new()),
        };
        let title = if title.is_empty() { old_title } else { title.to_string() };
        self.items.push(Visit { url: url.to_string(), title, t: now(), n });
        if self.items.len() > HISTORY_MAX {
            let cut = self.items.len() - HISTORY_MAX;
            self.items.drain(..cut);
        }
        self.dirty = true;
    }
    /// The page finished loading: newest time and title, not a new visit.
    pub fn touch(&mut self, url: &str, title: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        let url = page_of(url);
        match self.items.iter_mut().rev().take(200).find(|v| v.url == url) {
            Some(v) => {
                if !title.is_empty() {
                    v.title = title.to_string();
                }
                self.dirty = true;
            }
            None => self.record(url, title),
        }
    }
    pub fn set_title(&mut self, url: &str, title: &str) {
        let url = page_of(url);
        if let Some(v) = self.items.iter_mut().rev().take(50).find(|v| v.url == url) {
            if v.title != title {
                v.title = title.to_string();
                self.dirty = true;
            }
        }
    }
    pub fn delete(&mut self, urls: &[String]) {
        self.items.retain(|v| !urls.contains(&v.url));
        self.forget.extend(urls.iter().cloned());
        self.dirty = true;
    }
    /// Remove every address of one site (address-bar suggestion deleted
    /// with Shift+Delete on a site row).
    pub fn delete_host(&mut self, host: &str) {
        let gone: Vec<String> = self.items.iter().filter(|v| host_part(&v.url) == host).map(|v| v.url.clone()).collect();
        self.delete(&gone);
    }
    /// 0 clears everything
    pub fn clear_since(&mut self, since: u64) {
        self.items.retain(|v| since != 0 && v.t < since);
        self.cleared = Some(match self.cleared {
            Some(c) => c.min(since),
            None => since,
        });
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

/// The host of an address, lower case, without www.
pub fn host_part(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let h = rest.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.rsplit('@').next().unwrap_or(h);
    h.to_ascii_lowercase().trim_start_matches("www.").to_string()
}

/// The address as typed: no scheme, no www.
pub fn bare(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.to_string()
}

/// Frecency like Firefox's: visits weighted by how recent they are.
pub fn frecency(n: u32, t: u64, now: u64) -> f64 {
    let age_days = now.saturating_sub(t) as f64 / 86400.0;
    let w = if age_days < 1.0 {
        100.0
    } else if age_days < 4.0 {
        70.0
    } else if age_days < 14.0 {
        50.0
    } else if age_days < 31.0 {
        30.0
    } else if age_days < 90.0 {
        10.0
    } else {
        3.0
    };
    (n.min(1000) as f64).sqrt().max(1.0) * w * (1.0 + (n.min(50) as f64) / 10.0)
}

#[derive(Serialize, Clone, Debug)]
pub struct Suggestion {
    /// history | site | tab | bookmark | search
    pub kind: &'static str,
    pub url: String,
    pub title: String,
    #[serde(skip)]
    pub score: f64,
}

impl History {
    /// Sites (hosts) by summed frecency of their pages: (host, score,
    /// origin as last visited, title of its root or most visited page, visits)
    pub fn sites(&self, now: u64) -> Vec<(String, f64, String, String, u32)> {
        let mut m: std::collections::HashMap<String, (f64, String, String, u32, u32)> = std::collections::HashMap::new();
        for v in &self.items {
            let h = host_part(&v.url);
            if h.is_empty() {
                continue;
            }
            let f = frecency(v.n, v.t, now);
            // newest visit decides the scheme and the host as written
            // (www.bbc.com stays www.bbc.com)
            let rest = v.url.split("://").nth(1).unwrap_or("");
            let raw = rest.split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let scheme = if v.url.starts_with("https://") { "https" } else { "http" };
            let origin = format!("{scheme}://{raw}");
            let e = m.entry(h).or_insert((0.0, origin.clone(), String::new(), 0, 0));
            e.0 += f;
            e.3 = e.3.saturating_add(v.n);
            // the root page's title wins
            e.1 = origin;
            let path = bare(&v.url);
            let root = path.trim_end_matches('/').find('/').is_none();
            if root || (e.2.is_empty() && v.n >= e.4) {
                if !v.title.is_empty() {
                    e.2 = v.title.clone();
                    e.4 = v.n;
                }
            }
        }
        m.into_iter().map(|(h, (f, sc, t, n, _))| (h, f, sc, t, n)).collect()
    }

    /// Address-bar suggestions from history: (inline completion, rows).
    /// The inline completion is what to add after what was typed, Chrome
    /// style: a site's host (with "/") or a whole address that starts with
    /// the typed text.
    pub fn suggest(&self, q: &str, limit: usize) -> (Option<(String, String)>, Vec<Suggestion>) {
        let now = now();
        let ql = norm(q.trim());
        if ql.is_empty() {
            return (None, vec![]);
        }
        let qb = bare(&ql);
        let words: Vec<&str> = ql.split_whitespace().collect();
        let mut rows: Vec<Suggestion> = Vec::new();
        let mut inline: Option<(String, String, f64)> = None;

        // sites: the typed text is the start of the host (or of a label in it)
        for (h, f, origin, title, _n) in self.sites(now) {
            let starts = h.starts_with(&qb);
            let label = !starts && h.split('.').any(|l| l.starts_with(&qb)) && qb.len() >= 2;
            if !(starts || label) {
                continue;
            }
            let url = format!("{origin}/");
            let score = f * if starts { 3.0 } else { 1.2 };
            if starts && !qb.contains('/') && inline.as_ref().is_none_or(|i| score > i.2) {
                inline = Some((format!("{h}/"), url.clone(), score));
            }
            rows.push(Suggestion { kind: "site", url, title, score });
        }
        // pages: the typed text starts the address, or every word is in
        // the title or address
        for v in self.items.iter().rev().take(20_000) {
            let b = norm(&bare(&v.url));
            let prefix = b.starts_with(&qb);
            let hay = norm(&format!("{} {}", v.title, v.url));
            if !(prefix || words.iter().all(|w| hay.contains(w))) {
                continue;
            }
            let f = frecency(v.n, v.t, now) * if prefix { 2.0 } else { 0.8 };
            if prefix && qb.contains('/') && inline.as_ref().is_none_or(|i| f > i.2) {
                inline = Some((bare(&v.url), v.url.clone(), f));
            }
            rows.push(Suggestion { kind: "history", url: v.url.clone(), title: v.title.clone(), score: f });
        }
        rows.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        let mut seen = std::collections::HashSet::new();
        rows.retain(|r| seen.insert(r.url.trim_end_matches('/').to_string()));
        rows.truncate(limit);
        (inline.map(|(c, u, _)| (c, u)), rows)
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

/// 0.4.7: which profile starts (and takes links from other apps), the
/// profile picker at start, and whether the first profile (the one whose
/// data sits in the data folder itself) was deleted. A separate file, so
/// profiles.json keeps the shape older Lemon versions read.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct ProfilePrefs {
    /// profile id; empty = the first in the list (what older versions used)
    pub default: String,
    /// show "Who's using Lemon?" when Lemon starts without a profile given
    /// (the user's choice once `picker_set`)
    pub picker: bool,
    /// 0.4.8: the user switched the picker on or off. Until then it is on
    /// whenever there is more than one profile (0.4.7 wrote `picker: false`
    /// without being asked, so that value alone means nothing).
    #[serde(default)]
    pub picker_set: bool,
    /// the first profile ("default" id) was deleted: do not bring it back
    pub main_removed: bool,
}

impl ProfilePrefs {
    /// 0.4.8: is the picker shown at a plain start with `profiles` profiles?
    pub fn picker_on(&self, profiles: usize) -> bool {
        profiles > 1 && (if self.picker_set { self.picker } else { true })
    }
}

pub fn profile_prefs() -> ProfilePrefs {
    read_json(root_dir().join("profile-prefs.json"))
}

pub fn save_profile_prefs(p: &ProfilePrefs) {
    write_json(root_dir().join("profile-prefs.json"), p)
}

/// The profile Lemon starts with when none is given: the one set as default,
/// else the first in the list (the order the user arranged).
pub fn default_profile_id(list: &[Profile], prefs: &ProfilePrefs) -> String {
    if !prefs.default.is_empty() && list.iter().any(|p| p.id == prefs.default) {
        return prefs.default.clone();
    }
    list.first().map(|p| p.id.clone()).unwrap_or_else(|| "default".into())
}

pub fn load_profiles() -> Vec<Profile> {
    let mut list: Vec<Profile> = read_json(root_dir().join("profiles.json"));
    // ids must be unique (a hand-edited file could repeat one)
    let mut seen = std::collections::HashSet::new();
    list.retain(|p| !p.id.is_empty() && seen.insert(p.id.clone()));
    let removed = !list.is_empty() && profile_prefs().main_removed;
    if !removed && !list.iter().any(|p| p.id == "default") {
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
    // 0.4.14: and it is a Lemon whose window answers within 2 s. A Lemon
    // that hangs or is stuck closing would otherwise take this start with
    // it (it joins that process's engine and waits on it); now this start
    // opens on its own instead.
    if !pid_is_lemon(i.pid) {
        crate::log(&format!("[startup] instance.json names process {} which is not Lemon; starting normally", i.pid));
        return None;
    }
    let t = std::time::Instant::now();
    if !window_responds(i.pid, 2000) {
        crate::log(&format!("[startup] the running Lemon (process {}) has no window that answers ({} ms); starting normally", i.pid, t.elapsed().as_millis()));
        return None;
    }
    Some(i)
}

/// 0.4.14: a top-level window of `pid` answers a WM_NULL within `ms`.
#[cfg(windows)]
pub fn window_responds(pid: u32, ms: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_BLOCK, WM_NULL};
    struct Find {
        pid: u32,
        wins: Vec<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows_core::BOOL {
        unsafe {
            let f = &mut *(l.0 as *mut Find);
            let mut p = 0u32;
            GetWindowThreadProcessId(h, Some(&mut p));
            if p == f.pid && f.wins.len() < 16 {
                f.wins.push(h);
            }
        }
        windows_core::BOOL(1)
    }
    let mut f = Find { pid, wins: vec![] };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
    }
    if f.wins.is_empty() {
        return false;
    }
    let t0 = std::time::Instant::now();
    for h in f.wins {
        let left = (ms as u128).saturating_sub(t0.elapsed().as_millis()) as u32;
        if left == 0 {
            return false;
        }
        let mut out = 0usize;
        let r = unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_BLOCK, left, Some(&mut out)) };
        if r.0 != 0 {
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn window_responds(_pid: u32, _ms: u32) -> bool {
    true
}

pub fn write_instance(i: &Instance) {
    write_json(instance_path(), i)
}

pub fn windows_dir() -> PathBuf {
    let d = data_dir().join("windows");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn register_window() {
    let _ = std::fs::write(windows_dir().join(std::process::id().to_string()), b"");
}

pub fn unregister_window() {
    let _ = std::fs::remove_file(windows_dir().join(std::process::id().to_string()));
    // 0.4.8: its tab list for the other windows' tab search
    let _ = std::fs::remove_file(windows_dir().join(format!("{}.json", std::process::id())));
    let _ = std::fs::remove_file(windows_dir().join(format!("{}.focus", std::process::id())));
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
            // 0.4.13: and it is a Lemon: after a crash the file stays and
            // Windows can give its number to another program; the main
            // window then waited forever, hidden, for a window that was not
            // there, and the next start joined that hidden window
            if pid_alive(pid) && pid_is_lemon(pid) {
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

/// 0.4.13: the process runs lemon.exe (any folder)
#[cfg(windows)]
pub fn pid_is_lemon(pid: u32) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows_core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if !ok {
            return true; // cannot tell: keep the old behaviour
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase();
        path.rsplit('\\').next().is_some_and(|f| f.contains("lemon") && f.ends_with(".exe"))
    }
}

#[cfg(not(windows))]
pub fn pid_is_lemon(_pid: u32) -> bool {
    true
}

#[cfg(not(windows))]
pub fn pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

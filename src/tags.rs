//! 0.4.8: #tags on tabs. A tab can carry one or more tags (Persian or any
//! script); every page a tagged tab shows is kept in this profile's
//! `tagged.json` as a history-like entry (title, host, address, first and
//! last time, visits) under those tags. The entries appear in the Library as
//! a branch of Bookmarks ("Tagged" / «برچسب‌ها»), grouped by tag and
//! searchable by tag and words, with an optional password for that section
//! (PBKDF2 like the profile password; only salt + hash are stored; it locks
//! again after 5 minutes without use, when the Library closes and when
//! Lemon closes). Tab search finds tabs by "#tag".

use crate::{log, settings, store, App};
use serde::{Deserialize, Serialize};

pub const MAX_TAGS_PER_TAB: usize = 12;
const MAX_ENTRIES: usize = 3000;
/// the Tagged section locks again after this long without use
pub const LOCK_IDLE_MS: u64 = 5 * 60 * 1000;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct TagEntry {
    pub url: String,
    pub title: String,
    pub host: String,
    pub tags: Vec<String>,
    /// unix ms first kept / last seen
    pub added: u64,
    pub seen: u64,
    pub visits: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TagStore {
    pub entries: Vec<TagEntry>,
    /// password for the Tagged section: PBKDF2-HMAC-SHA256 (store::hash_pw)
    pub salt: String,
    pub hash: String,
}

/// One tag as Lemon keeps it: no leading #, inner spaces become _, Arabic
/// letter forms become Persian (ي→ی, ك→ک), Latin letters lower case, at
/// most 40 characters. ZWNJ stays (Persian words need it).
pub fn norm_tag(t: &str) -> Option<String> {
    let t = t.trim().trim_start_matches(['#', '＃']).trim();
    let joined = t.split_whitespace().collect::<Vec<_>>().join("_");
    let out: String = joined
        .chars()
        .filter(|c| !matches!(c, ',' | '،' | '#' | '＃' | '"' | '<' | '>') && !c.is_control())
        .map(|c| match c {
            'ي' | 'ى' => 'ی',
            'ك' => 'ک',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .take(40)
        .collect();
    let out = out.trim_matches('_').to_string();
    if out.is_empty() { None } else { Some(out) }
}

/// Tags from typed text: split at commas (also Persian ،), # and new lines.
pub fn parse_tags(input: &str) -> Vec<String> {
    tidy(input.split([',', '،', '#', '＃', '\n']).filter_map(norm_tag))
}

/// Normalised, without repeats, at most MAX_TAGS_PER_TAB.
pub fn tidy<I: IntoIterator<Item = String>>(tags: I) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags.into_iter().filter_map(|t| norm_tag(&t)) {
        if !out.contains(&t) {
            out.push(t);
        }
        if out.len() >= MAX_TAGS_PER_TAB {
            break;
        }
    }
    out
}

/// "https://www.as.com/x" -> "as.com"
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let h = rest.split(['/', '?', '#']).next().unwrap_or("");
    let h = h.rsplit('@').next().unwrap_or(h);
    let h = h.split(':').next().unwrap_or(h);
    h.trim_start_matches("www.").to_lowercase()
}

fn file() -> std::path::PathBuf {
    settings::data_dir().join("tagged.json")
}

impl TagStore {
    pub fn load() -> Self {
        std::fs::read(file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(b) = serde_json::to_vec(self) {
            let p = file();
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    pub fn has_password(&self) -> bool {
        !self.hash.is_empty()
    }

    pub fn verify(&self, pw: &str) -> bool {
        if !self.has_password() {
            return true;
        }
        let h = store::hash_pw(pw, &self.salt);
        h.len() == self.hash.len() && h.bytes().zip(self.hash.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
    }

    pub fn set_password(&mut self, pw: &str) {
        if pw.is_empty() {
            self.salt.clear();
            self.hash.clear();
        } else {
            self.salt = store::random_hex(16);
            self.hash = store::hash_pw(pw, &self.salt);
        }
    }

    /// A tagged tab showed `url`: keep it under `tags` (added to what it had).
    pub fn note(&mut self, url: &str, title: &str, tags: &[String], now: u64) -> bool {
        if tags.is_empty() || !(url.starts_with("http://") || url.starts_with("https://")) {
            return false;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            for t in tags {
                if !e.tags.contains(t) {
                    e.tags.push(t.clone());
                }
            }
            if !title.is_empty() {
                e.title = title.chars().take(300).collect();
            }
            e.seen = now;
            e.visits = e.visits.saturating_add(1);
        } else {
            self.entries.push(TagEntry {
                url: url.chars().take(4000).collect(),
                title: title.chars().take(300).collect(),
                host: host_of(url),
                tags: tags.to_vec(),
                added: now,
                seen: now,
                visits: 1,
            });
        }
        self.trim();
        true
    }

    /// Only update the title of a kept page (the title arrives after the address).
    pub fn retitle(&mut self, url: &str, title: &str) -> bool {
        match self.entries.iter_mut().find(|e| e.url == url) {
            Some(e) if !title.is_empty() && e.title != title => {
                e.title = title.chars().take(300).collect();
                true
            }
            _ => false,
        }
    }

    /// The user changed a tab's tags while it shows `url`: that page now has
    /// exactly these tags (none: it leaves the Tagged section). Pages the
    /// tab showed before keep theirs.
    pub fn set_for(&mut self, url: &str, title: &str, tags: &[String], now: u64) {
        if tags.is_empty() {
            self.entries.retain(|e| e.url != url);
            return;
        }
        if let Some(e) = self.entries.iter_mut().find(|e| e.url == url) {
            e.tags = tags.to_vec();
            e.seen = now;
            if !title.is_empty() {
                e.title = title.chars().take(300).collect();
            }
        } else {
            self.note(url, title, tags, now);
        }
    }

    /// Remove one tag from a page, or the page (tag None).
    pub fn remove(&mut self, url: &str, tag: Option<&str>) {
        match tag {
            Some(t) => {
                for e in self.entries.iter_mut().filter(|e| e.url == url) {
                    e.tags.retain(|x| x != t);
                }
                self.entries.retain(|e| !e.tags.is_empty());
            }
            None => self.entries.retain(|e| e.url != url),
        }
    }

    /// Remove a tag everywhere.
    pub fn drop_tag(&mut self, tag: &str) {
        for e in &mut self.entries {
            e.tags.retain(|x| x != tag);
        }
        self.entries.retain(|e| !e.tags.is_empty());
    }

    fn trim(&mut self) {
        if self.entries.len() > MAX_ENTRIES {
            self.entries.sort_by(|a, b| b.seen.cmp(&a.seen));
            self.entries.truncate(MAX_ENTRIES);
        }
    }

    /// Every tag with how many pages carry it, most used first.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut m: Vec<(String, usize)> = Vec::new();
        for e in &self.entries {
            for t in &e.tags {
                match m.iter_mut().find(|(k, _)| k == t) {
                    Some(x) => x.1 += 1,
                    None => m.push((t.clone(), 1)),
                }
            }
        }
        m.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        m
    }

    /// Entries matching a query: "#tag" words must all be tags of the
    /// entry, other words must all be in its title, host or address.
    pub fn search(&self, q: &str) -> Vec<&TagEntry> {
        let (tags, words) = split_query(q);
        let mut v: Vec<&TagEntry> = self
            .entries
            .iter()
            .filter(|e| tags.iter().all(|t| e.tags.iter().any(|x| x == t || x.starts_with(t.as_str()))))
            .filter(|e| {
                let hay = fold(&format!("{} {} {}", e.title, e.host, e.url));
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect();
        v.sort_by(|a, b| b.seen.cmp(&a.seen));
        v
    }

    /// Merge another store's entries (import); the password is not imported.
    pub fn merge(&mut self, other: &TagStore) -> usize {
        let mut n = 0;
        for e in &other.entries {
            let tags = tidy(e.tags.iter().cloned());
            if tags.is_empty() || !(e.url.starts_with("http://") || e.url.starts_with("https://")) {
                continue;
            }
            match self.entries.iter_mut().find(|x| x.url == e.url) {
                Some(x) => {
                    for t in tags {
                        if !x.tags.contains(&t) {
                            x.tags.push(t);
                        }
                    }
                    x.seen = x.seen.max(e.seen);
                    x.added = if x.added == 0 { e.added } else { x.added.min(e.added.max(1)) };
                }
                None => {
                    self.entries.push(TagEntry { host: host_of(&e.url), tags, ..e.clone() });
                    n += 1;
                }
            }
        }
        self.trim();
        n
    }
}

/// lower case, Arabic letter forms as Persian, no ZWNJ (for matching words)
pub fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{200c}' | '\u{200d}'))
        .map(|c| match c {
            'ي' | 'ى' => 'ی',
            'ك' => 'ک',
            c => c.to_lowercase().next().unwrap_or(c),
        })
        .collect()
}

/// ("#a #b c d") -> ([a, b], [c, d])
pub fn split_query(q: &str) -> (Vec<String>, Vec<String>) {
    let mut tags = vec![];
    let mut words = vec![];
    for w in q.split_whitespace() {
        if w.starts_with(['#', '＃']) {
            if let Some(t) = norm_tag(w) {
                tags.push(t);
            }
        } else {
            words.push(fold(w));
        }
    }
    (tags, words)
}

/// Netscape bookmark lines for the Tagged branch of the bookmarks export
/// (one folder per tag; TAGS="..." as Firefox writes it).
pub fn export_html(store: &TagStore) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }
    if store.entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("    <DT><H3>Tagged</H3>\n    <DL><p>\n");
    for (tag, _) in store.tag_counts() {
        out.push_str(&format!("        <DT><H3>#{}</H3>\n        <DL><p>\n", esc(&tag)));
        for e in store.entries.iter().filter(|e| e.tags.contains(&tag)) {
            out.push_str(&format!(
                "            <DT><A HREF=\"{}\" ADD_DATE=\"{}\" LAST_VISIT=\"{}\" TAGS=\"{}\">{}</A>\n",
                esc(&e.url),
                e.added / 1000,
                e.seen / 1000,
                esc(&e.tags.join(",")),
                esc(if e.title.is_empty() { &e.url } else { &e.title })
            ));
        }
        out.push_str("        </DL><p>\n");
    }
    out.push_str("    </DL><p>\n");
    out
}

impl App {
    fn tag_store(&mut self) -> &mut TagStore {
        if self.tagged.is_none() {
            self.tagged = Some(TagStore::load());
        }
        self.tagged.as_mut().unwrap()
    }

    fn tags_save_soon(&mut self) {
        if !self.tags_dirty {
            self.tags_dirty = true;
            self.later("tags_save", 1500);
        }
    }

    pub(crate) fn tags_flush(&mut self) {
        if self.tags_dirty {
            self.tags_dirty = false;
            if let Some(s) = &self.tagged {
                s.save();
            }
        }
    }

    fn tags_open(&self) -> bool {
        let has_pw = self.tagged.as_ref().is_some_and(|s| s.has_password());
        !has_pw || crate::now_ms() < self.tags_open_until
    }

    /// A tagged tab committed a page (or got its title).
    pub(crate) fn tags_on_page(&mut self, idx: usize, title_only: bool) {
        let Some(t) = self.tabs.get(idx) else { return };
        if t.tags.is_empty() {
            return;
        }
        let (url, title, tags) = (t.url.clone(), t.title.clone(), t.tags.clone());
        let now = crate::now_ms();
        let changed = if title_only { self.tag_store().retitle(&url, &title) } else { self.tag_store().note(&url, &title, &tags, now) };
        if changed {
            self.tags_save_soon();
        }
    }

    pub(crate) fn tags_on_later(&mut self, what: &str) {
        match what {
            "tags_save" => self.tags_flush(),
            "tags_lock" => {
                if self.tags_open_until != 0 && crate::now_ms() >= self.tags_open_until {
                    self.tags_open_until = 0;
                    self.push_tagged("");
                }
            }
            _ => {}
        }
    }

    /// The Tagged section for the Library (or "locked").
    pub(crate) fn push_tagged(&mut self, q: &str) {
        let has_pw = self.tag_store().has_password();
        let open = self.tags_open();
        let v = if !open {
            serde_json::json!({ "open": false, "has_pw": true })
        } else {
            if has_pw {
                // using it keeps it open
                self.tags_open_until = crate::now_ms() + LOCK_IDLE_MS;
                self.later("tags_lock", LOCK_IDLE_MS + 500);
            }
            let s = self.tag_store();
            let items: Vec<_> = s
                .search(q)
                .into_iter()
                .take(1500)
                .map(|e| serde_json::json!({"url": e.url, "title": e.title, "host": e.host, "tags": e.tags, "added": e.added, "seen": e.seen, "visits": e.visits}))
                .collect();
            let tags: Vec<_> = s.tag_counts().into_iter().map(|(t, n)| serde_json::json!([t, n])).collect();
            serde_json::json!({ "open": true, "has_pw": has_pw, "items": items, "tags": tags, "total": s.entries.len() })
        };
        let _ = self.ui.evaluate_script(&format!("window.__tagged&&window.__tagged({v})"));
    }

    /// All tags in use (open tabs + the Tagged section), for suggestions.
    fn push_tag_names(&mut self) {
        let mut names: Vec<String> = self.tabs.iter().flat_map(|t| t.tags.clone()).collect();
        if self.tags_open() {
            names.extend(self.tag_store().tag_counts().into_iter().map(|(t, _)| t));
        }
        let names = tidy_all(names);
        let _ = self.ui.evaluate_script(&format!("window.__tagNames&&window.__tagNames({})", serde_json::Value::from(names)));
    }

    pub(crate) fn on_ui_tags(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        let str_of = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match cmd {
            "tabTags" => {
                let Some(i) = v["id"].as_u64().and_then(|id| self.index_of(id)) else { return true };
                let tags = match v["tags"].as_array() {
                    Some(a) => tidy(a.iter().filter_map(|x| x.as_str().map(String::from))),
                    None => parse_tags(&str_of("text")),
                };
                let (url, title) = (self.tabs[i].url.clone(), self.tabs[i].title.clone());
                let had = !self.tabs[i].tags.is_empty();
                self.tabs[i].tags = tags.clone();
                if url.starts_with("http://") || url.starts_with("https://") {
                    let now = crate::now_ms();
                    self.tag_store().set_for(&url, &title, &tags, now);
                    self.tags_save_soon();
                }
                log(&format!("[tags] tab {} {} tag(s)", if had { "now has" } else { "got" }, tags.len()));
                self.dirty = true;
                self.push_state();
                self.later("wintabs", 600);
            }
            "tagNames" => self.push_tag_names(),
            "tagged" => {
                let q = str_of("q");
                self.push_tagged(&q);
            }
            "taggedRemove" => {
                if !self.tags_open() {
                    return true;
                }
                let url = str_of("url");
                let tag = str_of("tag");
                self.tag_store().remove(&url, if tag.is_empty() { None } else { Some(&tag) });
                self.tags_save_soon();
                let q = str_of("q");
                self.push_tagged(&q);
            }
            "taggedDropTag" => {
                if !self.tags_open() {
                    return true;
                }
                let tag = str_of("tag");
                self.tag_store().drop_tag(&tag);
                self.tags_save_soon();
                self.push_tagged("");
            }
            "tagUnlock" => {
                let ok = self.tag_store().verify(&str_of("pw"));
                if ok {
                    self.tags_open_until = crate::now_ms() + LOCK_IDLE_MS;
                    self.later("tags_lock", LOCK_IDLE_MS + 500);
                    log("[tags] Tagged section unlocked");
                } else {
                    let m = if self.ui_fa() { "گذرواژه نادرست است" } else { "Wrong password" };
                    self.toast(m);
                }
                let q = str_of("q");
                self.push_tagged(&q);
            }
            "tagLockNow" => {
                if self.tags_open_until != 0 {
                    self.tags_open_until = 0;
                    self.push_tagged("");
                }
            }
            "tagPassword" => {
                // set, change or remove (empty "new"); the old one is needed
                // when there is one
                let fa = self.ui_fa();
                if !self.tag_store().verify(&str_of("old")) {
                    self.toast(if fa { "گذرواژهٔ فعلی نادرست است" } else { "The current password is wrong" });
                    return true;
                }
                let new = str_of("new");
                if !new.is_empty() && new.chars().count() < 4 {
                    self.toast(if fa { "دست‌کم ۴ نویسه" } else { "Use at least 4 characters" });
                    return true;
                }
                self.tag_store().set_password(&new);
                let s = self.tagged.as_ref().unwrap();
                s.save();
                self.tags_dirty = false;
                self.tags_open_until = if new.is_empty() { 0 } else { crate::now_ms() + LOCK_IDLE_MS };
                log(&format!("[tags] Tagged section password {}", if new.is_empty() { "removed" } else { "set" }));
                self.toast(match (fa, new.is_empty()) {
                    (true, true) => "قفل برچسب‌ها برداشته شد",
                    (true, false) => "برچسب‌ها با گذرواژه قفل می‌شوند",
                    (false, true) => "Tagged pages are no longer locked",
                    (false, false) => "Tagged pages now need the password",
                });
                self.push_tagged("");
            }
            #[cfg(windows)]
            "taggedExport" => {
                if !self.tags_open() {
                    return true;
                }
                let out = TagStore { entries: self.tag_store().entries.clone(), ..Default::default() };
                let dir = crate::storage::reports_dir();
                let Some(path) = crate::winx::save_dialog(&self.window, &dir.display().to_string(), "lemon-tagged.json") else { return true };
                let ok = serde_json::to_vec_pretty(&out).ok().is_some_and(|b| std::fs::write(&path, b).is_ok());
                log(&format!("[tags] export {}", if ok { "saved" } else { "failed" }));
                let fa = self.ui_fa();
                self.toast(match (fa, ok) {
                    (true, true) => "برچسب‌ها ذخیره شدند",
                    (true, false) => "فایل ذخیره نشد",
                    (false, true) => "Tagged pages saved",
                    (false, false) => "Could not save the file",
                });
            }
            #[cfg(windows)]
            "taggedImport" => {
                if !self.tags_open() {
                    return true;
                }
                let dir = crate::storage::reports_dir();
                let Some(path) = crate::winx::open_file_dialog(&self.window, &dir.display().to_string(), "JSON", "*.json") else { return true };
                let other: Option<TagStore> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok());
                let fa = self.ui_fa();
                match other {
                    Some(o) => {
                        let n = self.tag_store().merge(&o);
                        self.tags_save_soon();
                        log(&format!("[tags] imported {n} new page(s)"));
                        self.toast(&if fa { format!("{n} صفحهٔ تازه وارد شد") } else { format!("Imported {n} new pages") });
                        self.push_tagged("");
                    }
                    None => self.toast(if fa { "این فایل برچسب‌های لیمو نیست" } else { "That is not a Lemon tags file" }),
                }
            }
            _ => return false,
        }
        true
    }

    /// For the bookmarks export: the Tagged branch, unless it is locked.
    pub(crate) fn tags_export_html(&mut self) -> String {
        if !self.tags_open() {
            return String::new();
        }
        export_html(self.tag_store())
    }
}

fn tidy_all(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in v.into_iter().filter_map(|t| norm_tag(&t)) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out.truncate(200);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags_normalise() {
        assert_eq!(norm_tag("#Real Madrid").as_deref(), Some("real_madrid"));
        assert_eq!(norm_tag("  ＃رئال مادريد ").as_deref(), Some("رئال_مادرید"));
        assert_eq!(norm_tag("کار‌ها").as_deref(), Some("کار‌ها")); // ZWNJ kept
        assert_eq!(norm_tag("#"), None);
        assert_eq!(parse_tags("#news, کار،  #News #ورزش\nx"), vec!["news", "کار", "ورزش", "x"]);
        assert_eq!(host_of("https://www.AS.com:443/x?y"), "as.com");
        let (t, w) = split_query("#ورزش  Madrid يك");
        assert_eq!(t, vec!["ورزش"]);
        assert_eq!(w, vec!["madrid", "یک"]);
    }
    #[test]
    fn store_note_search_lock() {
        let mut s = TagStore::default();
        let tags = vec!["ورزش".to_string(), "news".to_string()];
        assert!(s.note("https://as.com/a", "AS", &tags, 10));
        assert!(!s.note("lemon://settings", "x", &tags, 11));
        assert!(s.note("https://as.com/a", "AS 2", &["x".to_string()], 20));
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].tags, vec!["ورزش", "news", "x"]);
        assert_eq!(s.entries[0].visits, 2);
        s.note("https://marca.com/", "Marca", &["news".to_string()], 30);
        assert_eq!(s.search("#news").len(), 2);
        assert_eq!(s.search("#ورزش").len(), 1);
        assert_eq!(s.search("#news marca").len(), 1);
        assert_eq!(s.search("#nope").len(), 0);
        assert_eq!(s.tag_counts()[0], ("news".to_string(), 2));
        s.set_for("https://as.com/a", "", &[], 40);
        assert_eq!(s.entries.len(), 1);
        s.set_password("secret");
        assert!(s.has_password() && !s.hash.contains("secret"));
        assert!(s.verify("secret") && !s.verify("nope"));
        let html = export_html(&s);
        assert!(html.contains("TAGS=\"news\"") && html.contains("<H3>#news</H3>"));
        let mut t = TagStore::default();
        assert_eq!(t.merge(&s), 1);
        assert!(!t.has_password());
    }
}

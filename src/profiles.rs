//! 0.4.7: profiles like Chrome / Edge. Default profile (used at start and for
//! links from other apps), order (drag or up / down; used by the profile
//! list and the picker), duplicate, delete with confirmation (never the last
//! one; deleting the default picks the next one), "Who's using Lemon?" at
//! start, and a desktop shortcut per profile. Rename, colour, letters /
//! emoji / photo and password stay on the current profile (each window owns
//! its own profile's entry and writes it back).
//!
//! Data stays where it was: the first profile ("default") in the data folder
//! itself, others in <data>\profiles\<id> (installed: %LOCALAPPDATA%\Lemon,
//! portable: <lemon>\data). The new choices live in profile-prefs.json, so
//! profiles.json keeps the shape older versions read; only its order changes.

use crate::{log, settings, store, App, UserEvent};

/// Files and folders of a profile's own data inside its folder. For the
/// first profile that folder is the data folder itself, shared with the
/// profile list, the ad-block cache, logs and the other profiles, so only
/// these names are ever deleted there.
const OWN_FILES: &[&str] = &[
    "settings.json", "session.json", "history.json", "bookmarks.json", "downloads.json",
    "telemetry.jsonl", "extensions.json", "instance.json",
];
const OWN_DIRS: &[&str] = &["extensions", "windows", "inbox"];

fn profile_dir(id: &str) -> std::path::PathBuf {
    if id == "default" {
        settings::root_dir()
    } else {
        settings::root_dir().join("profiles").join(id)
    }
}

/// 0.4.8: settings a brand-new profile takes over from the profile it was
/// made in: where downloads go and the UI language.
pub fn seed_settings(from: &settings::Settings) -> serde_json::Value {
    serde_json::json!({
        "download_dir": from.download_dir,
        "download_ask": from.download_ask,
        "download_remember": from.download_remember,
        "download_last_dir": from.download_last_dir,
        "lang": from.lang,
    })
}

pub fn seed_new_profile(id: &str, from: &settings::Settings) {
    let dir = profile_dir(id);
    let _ = std::fs::create_dir_all(&dir);
    let f = dir.join("settings.json");
    if !f.exists() {
        if let Ok(b) = serde_json::to_vec_pretty(&seed_settings(from)) {
            let _ = std::fs::write(f, b);
        }
    }
}

/// Move `id` to position `to` (clamped). Returns the new order.
pub fn reorder(list: &mut Vec<store::Profile>, id: &str, to: usize) -> bool {
    let Some(from) = list.iter().position(|p| p.id == id) else { return false };
    let to = to.min(list.len().saturating_sub(1));
    if from == to {
        return false;
    }
    let p = list.remove(from);
    list.insert(to, p);
    true
}

/// Put the list in the order of `ids`; ids not named keep their relative
/// order after the named ones (a profile made in another window meanwhile).
pub fn apply_order(list: &mut Vec<store::Profile>, ids: &[String]) {
    let mut out: Vec<store::Profile> = Vec::with_capacity(list.len());
    for id in ids {
        if let Some(i) = list.iter().position(|p| &p.id == id) {
            out.push(list.remove(i));
        }
    }
    out.append(list);
    *list = out;
}

/// After `removed` is gone: the default it leaves behind.
pub fn next_default(list: &[store::Profile], prefs: &store::ProfilePrefs, removed: &str) -> String {
    let rest: Vec<&store::Profile> = list.iter().filter(|p| p.id != removed).collect();
    if !prefs.default.is_empty() && prefs.default != removed && rest.iter().any(|p| p.id == prefs.default) {
        return prefs.default.clone();
    }
    rest.first().map(|p| p.id.clone()).unwrap_or_default()
}

fn safe_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { ' ' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() { "Lemon".into() } else { s }
}

impl App {
    fn pin_order_default(&self) {
        // the start profile was "first in the list" until now: keep it when
        // the order changes
        let mut prefs = store::profile_prefs();
        if prefs.default.is_empty() {
            prefs.default = store::default_profile_id(&store::load_profiles(), &prefs);
            store::save_profile_prefs(&prefs);
        }
    }

    pub fn on_ui_profiles(&mut self, cmd: &str, v: &serde_json::Value) -> bool {
        let str_of = |k: &str| v[k].as_str().unwrap_or("").to_string();
        match cmd {
            "profileDefault" => {
                let id = str_of("id");
                let list = store::load_profiles();
                let Some(p) = list.iter().find(|p| p.id == id) else { return true };
                let mut prefs = store::profile_prefs();
                prefs.default = id.clone();
                store::save_profile_prefs(&prefs);
                log("[profiles] default profile changed");
                self.toast(&format!("{} opens when Lemon starts", p.name));
                self.push_profiles();
            }
            "profileMove" => {
                let id = str_of("id");
                let mut list = store::load_profiles();
                let Some(from) = list.iter().position(|p| p.id == id) else { return true };
                let to = match v["dir"].as_i64() {
                    Some(d) => (from as i64 + d).max(0) as usize,
                    None => v["to"].as_u64().unwrap_or(from as u64) as usize,
                };
                self.pin_order_default();
                if reorder(&mut list, &id, to) {
                    store::save_profiles(&list);
                }
                self.push_profiles();
            }
            "profileOrder" => {
                let ids: Vec<String> = v["ids"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                self.pin_order_default();
                let mut list = store::load_profiles();
                apply_order(&mut list, &ids);
                store::save_profiles(&list);
                self.push_profiles();
            }
            "profilePicker" => {
                let mut prefs = store::profile_prefs();
                prefs.picker = v["on"].as_bool().unwrap_or(false);
                prefs.picker_set = true;
                store::save_profile_prefs(&prefs);
                log(&format!("[profiles] picker at start turned {}", if prefs.picker { "on" } else { "off" }));
                self.push_profiles();
            }
            "profileDuplicate" => {
                let id = str_of("id");
                let mut list = store::load_profiles();
                let Some(src) = list.iter().find(|p| p.id == id).cloned() else { return true };
                let name: String = format!("{} (copy)", src.name).chars().take(40).collect();
                let p = store::Profile {
                    id: store::new_profile_id(&name),
                    name,
                    color: src.color.clone(),
                    initials: src.initials.clone(),
                    font: src.font.clone(),
                    fg: src.fg.clone(),
                    image: src.image.clone(),
                    ..Default::default()
                };
                // settings and bookmarks come along; cookies, logins,
                // history and the password do not (like a fresh profile)
                let (from, to) = (profile_dir(&id), profile_dir(&p.id));
                let _ = std::fs::create_dir_all(&to);
                for f in ["settings.json", "bookmarks.json"] {
                    if from.join(f).is_file() {
                        let _ = std::fs::copy(from.join(f), to.join(f));
                    }
                }
                let at = list.iter().position(|x| x.id == id).map(|i| i + 1).unwrap_or(list.len());
                let new_id = p.id.clone();
                let new_name = p.name.clone();
                list.insert(at, p);
                self.pin_order_default();
                store::save_profiles(&list);
                log("[profiles] profile duplicated");
                self.toast(&format!("Made {new_name}"));
                self.push_profiles();
                if v["open"].as_bool().unwrap_or(false) {
                    self.open_profile(&new_id);
                }
            }
            "profileDelete" => {
                let id = str_of("id");
                if id == self.profile.id {
                    self.toast("This profile is open here and cannot be deleted");
                    return true;
                }
                if store::profile_running(&id) {
                    self.toast("Close that profile's window first");
                    return true;
                }
                let list = store::load_profiles();
                if list.len() <= 1 {
                    self.toast("Lemon needs at least one profile");
                    return true;
                }
                let Some(p) = list.iter().find(|p| p.id == id).cloned() else { return true };
                if !p.verify(&str_of("pw")) {
                    self.toast("Wrong password for that profile");
                    return true;
                }
                let mut prefs = store::profile_prefs();
                let was_default = store::default_profile_id(&list, &prefs) == id;
                prefs.default = next_default(&list, &prefs, &id);
                if id == "default" {
                    prefs.main_removed = true;
                }
                store::save_profile_prefs(&prefs);
                let rest: Vec<store::Profile> = list.into_iter().filter(|x| x.id != id).collect();
                store::save_profiles(&rest);
                if id == "default" {
                    // the first profile's data is mixed into the data folder:
                    // only its own files and engine folders go
                    let root = settings::root_dir();
                    for f in OWN_FILES {
                        let _ = std::fs::remove_file(root.join(f));
                    }
                    for d in OWN_DIRS {
                        let _ = std::fs::remove_dir_all(root.join(d));
                    }
                    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                        let n = e.file_name().to_string_lossy().to_string();
                        let engine_dir = n == "profile"
                            || (n.starts_with("profile") && n[7..].chars().all(|c| c.is_ascii_digit()) && n.len() > 7);
                        if engine_dir && e.path().is_dir() {
                            let _ = std::fs::remove_dir_all(e.path());
                        }
                    }
                } else {
                    let _ = std::fs::remove_dir_all(profile_dir(&id));
                }
                log(&format!("[profiles] profile deleted{}", if was_default { " (was default; new default chosen)" } else { "" }));
                let new_def = rest.iter().find(|x| x.id == prefs.default).map(|x| x.name.clone()).unwrap_or_default();
                if was_default && !new_def.is_empty() {
                    self.toast(&format!("Deleted {}. {} now opens when Lemon starts", p.name, new_def));
                } else {
                    self.toast(&format!("Deleted {}", p.name));
                }
                self.push_profiles();
            }
            "profileShortcut" => {
                let id = str_of("id");
                let Some(p) = store::load_profiles().into_iter().find(|p| p.id == id) else { return true };
                let Ok(exe) = std::env::current_exe() else { return true };
                let name = safe_file_name(&format!("Lemon - {}", p.name));
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    let ok = make_shortcut(&exe, &id, &name);
                    log(&format!("[profiles] desktop shortcut {}", if ok { "made" } else { "failed" }));
                    let _ = proxy.send_event(UserEvent::Toast(
                        if ok { format!("Shortcut \"{name}\" is on the desktop") } else { "Could not make the shortcut".into() },
                    ));
                });
            }
            // "Who's using Lemon?" at start
            "profilePick" => {
                if !self.picking {
                    return true;
                }
                let id = str_of("id");
                if id.is_empty() || id == self.profile.id {
                    self.picking = false;
                    log("[profiles] picker: continued with this profile");
                    if !self.locked {
                        let session = self.pending.take().unwrap_or(settings::Session::default());
                        self.restore(session);
                        self.layout();
                    }
                    self.push_state();
                    return true;
                }
                let Ok(exe) = std::env::current_exe() else { return true };
                if std::process::Command::new(exe).arg("--profile").arg(&id).spawn().is_err() {
                    self.toast("Could not open that profile");
                    return true;
                }
                log("[profiles] picker: opened another profile; this window closes");
                // nothing was opened here: close without touching its session
                if self.on_close() {
                    { crate::log_flush(300); std::process::exit(0); }
                }
            }
            _ => return false,
        }
        true
    }
}

/// A .lnk on the desktop that starts `exe --profile <id>`, made by Windows
/// Script Host (paths go in environment variables, never into the script).
#[cfg(windows)]
fn make_shortcut(exe: &std::path::Path, id: &str, name: &str) -> bool {
    use std::os::windows::process::CommandExt;
    let script = "$d=[Environment]::GetFolderPath('Desktop');\
        $l=Join-Path $d ($env:LEMON_LNK_NAME + '.lnk');\
        $s=(New-Object -ComObject WScript.Shell).CreateShortcut($l);\
        $s.TargetPath=$env:LEMON_LNK_EXE;\
        $s.Arguments='--profile ' + $env:LEMON_LNK_ID;\
        $s.WorkingDirectory=$env:LEMON_LNK_DIR;\
        $s.IconLocation=$env:LEMON_LNK_EXE + ',0';\
        $s.Description=$env:LEMON_LNK_NAME;\
        $s.Save(); if(Test-Path $l){exit 0}else{exit 1}";
    // the id is the folder name Lemon made: letters, digits and '-'
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return false;
    }
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .env("LEMON_LNK_NAME", name)
        .env("LEMON_LNK_EXE", exe)
        .env("LEMON_LNK_ID", id)
        .env("LEMON_LNK_DIR", exe.parent().unwrap_or(std::path::Path::new(".")))
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn make_shortcut(_exe: &std::path::Path, _id: &str, _name: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(id: &str) -> store::Profile {
        store::Profile { id: id.into(), name: id.into(), ..Default::default() }
    }
    fn ids(l: &[store::Profile]) -> Vec<&str> {
        l.iter().map(|p| p.id.as_str()).collect()
    }
    #[test]
    fn order_and_default() {
        let mut l = vec![p("default"), p("a"), p("b")];
        assert!(reorder(&mut l, "b", 0));
        assert_eq!(ids(&l), ["b", "default", "a"]);
        assert!(reorder(&mut l, "b", 99));
        assert_eq!(ids(&l), ["default", "a", "b"]);
        apply_order(&mut l, &["a".into(), "zzz".into()]);
        assert_eq!(ids(&l), ["a", "default", "b"]);
        let mut prefs = store::ProfilePrefs::default();
        assert_eq!(store::default_profile_id(&l, &prefs), "a");
        prefs.default = "b".into();
        assert_eq!(store::default_profile_id(&l, &prefs), "b");
        assert_eq!(next_default(&l, &prefs, "b"), "a");
        assert_eq!(next_default(&l, &prefs, "a"), "b");
        prefs.default = "gone".into();
        assert_eq!(store::default_profile_id(&l, &prefs), "a");
        assert_eq!(safe_file_name("Lemon - A/B:C?"), "Lemon - A B C");
        // 0.4.8: picker on by default with 2+ profiles until the user chooses
        let mut pp = store::ProfilePrefs::default();
        assert!(!pp.picker_on(1) && pp.picker_on(2));
        pp.picker_set = true;
        assert!(!pp.picker_on(3));
        pp.picker = true;
        assert!(pp.picker_on(3) && !pp.picker_on(1));
    }
}

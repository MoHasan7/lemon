//! Keyboard shortcuts: one table for every action, with the user's own
//! bindings from Settings > Keyboard shortcuts on top of the defaults.
//!
//! A binding is a combo like "Ctrl+Shift+T" or a two-step chord like
//! "Ctrl+K X" (press Ctrl+K, let go, press X). One action may have more than
//! one binding, separated by ", " ("F5, Ctrl+R"). Keys are named after the
//! physical key (KeyboardEvent.code), so shortcuts work the same with a
//! Persian or any other keyboard layout.

use std::collections::BTreeMap;

/// (action id, label shown in Settings, default binding; "" = none)
pub const ACTIONS: &[(&str, &str, &str)] = &[
    ("new_tab", "New tab", "Ctrl+T"),
    ("close_tab", "Close tab", "Ctrl+W"),
    ("reopen_tab", "Reopen closed tab", "Ctrl+Shift+T"),
    ("next_tab", "Next tab", "Ctrl+Tab, Ctrl+PageDown"),
    ("prev_tab", "Previous tab", "Ctrl+Shift+Tab, Ctrl+PageUp"),
    ("tab_1", "Go to tab 1", "Ctrl+1"),
    ("tab_2", "Go to tab 2", "Ctrl+2"),
    ("tab_3", "Go to tab 3", "Ctrl+3"),
    ("tab_4", "Go to tab 4", "Ctrl+4"),
    ("tab_5", "Go to tab 5", "Ctrl+5"),
    ("tab_6", "Go to tab 6", "Ctrl+6"),
    ("tab_7", "Go to tab 7", "Ctrl+7"),
    ("tab_8", "Go to tab 8", "Ctrl+8"),
    ("last_tab", "Go to the last tab", "Ctrl+9"),
    ("duplicate_tab", "Duplicate tab", ""),
    ("pin_tab", "Pin or unpin tab", ""),
    ("mute_tab", "Mute or unmute site", ""),
    ("close_other_tabs", "Close other tabs", ""),
    ("new_window", "New window", "Ctrl+N"),
    ("focus_address", "Go to the address bar", "Ctrl+L, Alt+D"),
    ("reload", "Reload", "F5, Ctrl+R"),
    ("back", "Back", "Alt+Left"),
    ("forward", "Forward", "Alt+Right"),
    ("bookmark", "Bookmark this page", "Ctrl+D"),
    ("bookmarks_bar", "Show or hide the bookmarks bar", "Ctrl+Shift+B"),
    ("library_bookmarks", "All bookmarks", "Ctrl+Shift+O"),
    ("history", "History", "Ctrl+H"),
    ("search_tabs", "Search tabs", "Ctrl+Shift+A"),
    ("split", "Split view", "Ctrl+Shift+S"),
    ("fullscreen", "Full screen", "F11"),
    ("monitor", "Monitor", "Shift+Esc"),
    ("settings", "Settings", "Ctrl+Comma"),
    // 0.4.3
    ("downloads", "Downloads", "Ctrl+J"),
    ("find", "Find in page", "Ctrl+F, F3"),
    ("print", "Print", "Ctrl+P"),
    ("save_page", "Save page as", "Ctrl+S"),
    ("zoom_in", "Zoom in", "Ctrl+Equal, Ctrl+Shift+Equal, Ctrl+NumAdd"),
    ("zoom_out", "Zoom out", "Ctrl+Minus, Ctrl+NumSubtract"),
    ("zoom_reset", "Reset zoom", "Ctrl+0, Ctrl+Num0"),
    ("devtools", "Developer tools", "F12, Ctrl+Shift+I"),
    ("view_source", "View page source", "Ctrl+U"),
    ("clear_data", "Clear browsing data", "Ctrl+Shift+Delete"),
    // 0.4.11
    ("float_panel", "Floating panel on or off", "Alt+Shift+P"),
    // 0.4.12
    ("simpmusic_signin", "Sign in for SimpMusic", ""),
];

/// Bindings the page engine already handles by itself; pages do not forward
/// them, so the action never runs twice. The chrome still handles them.
/// 0.4.3: find, print, zoom and the developer tools are the engine's own
/// inside pages (zoom is then remembered per site from its ZoomFactorChanged).
pub const NATIVE_IN_PAGES: &[&str] = &[
    "Alt+Left", "Alt+Right", "F5", "Ctrl+R", "Ctrl+F", "F3", "Ctrl+P", "Ctrl+Equal", "Ctrl+Shift+Equal",
    "Ctrl+NumAdd", "Ctrl+Minus", "Ctrl+NumSubtract", "Ctrl+0", "Ctrl+Num0", "F12", "Ctrl+Shift+I",
];

/// 0.4.11: extension shortcuts (Chrome's chrome://extensions/shortcuts):
/// ("ext:<id>", label, default = the manifest's suggested key for
/// _execute_action unless Lemon already uses it). They open the popup.
static EXT: std::sync::RwLock<Vec<(String, String, String)>> = std::sync::RwLock::new(Vec::new());

/// Returns true when the list changed.
pub fn set_ext_actions(list: Vec<(String, String, String)>) -> bool {
    let builtin: Vec<String> = ACTIONS.iter().flat_map(|(_, _, d)| split(d).map(|x| x.to_ascii_lowercase()).collect::<Vec<_>>()).collect();
    let list = list
        .into_iter()
        .map(|(id, l, d)| {
            let d = if split(&d).any(|x| builtin.contains(&x.to_ascii_lowercase())) { String::new() } else { d };
            (id, l, d)
        })
        .collect();
    match EXT.write() {
        Ok(mut g) if *g != list => {
            *g = list;
            true
        }
        _ => false,
    }
}

fn ext_actions() -> Vec<(String, String, String)> {
    EXT.read().map(|g| g.clone()).unwrap_or_default()
}

/// The binding text of every action: the user's own where set ("" = none),
/// the default otherwise.
pub fn effective(user: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut m: BTreeMap<String, String> = ACTIONS
        .iter()
        .map(|(id, _, def)| (id.to_string(), user.get(*id).cloned().unwrap_or_else(|| def.to_string())))
        .collect();
    for (id, _, def) in ext_actions() {
        let b = user.get(&id).cloned().unwrap_or(def);
        m.insert(id, b);
    }
    m
}

pub fn split(binding: &str) -> impl Iterator<Item = &str> {
    binding.split(',').map(str::trim).filter(|b| !b.is_empty())
}

/// combo or chord -> action id (Lemon's own actions win over an
/// extension's shortcut)
pub fn lookup(user: &BTreeMap<String, String>, combo: &str) -> Option<String> {
    let combo = combo.trim();
    let mut hits: Vec<String> = effective(user)
        .into_iter()
        .filter(|(_, b)| split(b).any(|x| x.eq_ignore_ascii_case(combo)))
        .map(|(id, _)| id)
        .collect();
    hits.sort_by_key(|id| id.starts_with("ext:"));
    hits.into_iter().next()
}

/// The list pages watch for (JSON array of combos and chords).
pub fn page_json(user: &BTreeMap<String, String>) -> String {
    let list: Vec<String> = effective(user)
        .values()
        .flat_map(|b| split(b).map(String::from).collect::<Vec<_>>())
        .filter(|b| !NATIVE_IN_PAGES.iter().any(|n| n.eq_ignore_ascii_case(b)))
        .collect();
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
}

/// Everything the Settings page needs.
pub fn ui_json(user: &BTreeMap<String, String>) -> serde_json::Value {
    let eff = effective(user);
    let mut v: Vec<serde_json::Value> = ACTIONS
        .iter()
        .map(|(id, label, def)| {
            serde_json::json!({
                "id": id,
                "label": label,
                "def": def,
                "keys": eff.get(*id).cloned().unwrap_or_default(),
                "custom": user.contains_key(*id),
            })
        })
        .collect();
    for (id, label, def) in ext_actions() {
        v.push(serde_json::json!({
            "id": id, "label": label, "def": def, "ext": true,
            "keys": eff.get(&id).cloned().unwrap_or_default(),
            "custom": user.contains_key(&id),
        }));
    }
    serde_json::Value::Array(v)
}

/// Same normalisation in pages and in the chrome: physical key names.
pub const COMBO_JS: &str = r#"const __lemonCombo = e => {
  const c = e.code || '';
  if (/^(Control|Shift|Alt|Meta|OS)(Left|Right)?$/.test(c) || ['Control','Shift','Alt','Meta'].includes(e.key)) return '';
  let k = '';
  let m;
  if ((m = c.match(/^Key([A-Z])$/))) k = m[1];
  else if ((m = c.match(/^Digit(\d)$/))) k = m[1];
  else if ((m = c.match(/^Numpad(\d)$/))) k = 'Num' + m[1];
  else if (/^F\d{1,2}$/.test(c)) k = c;
  else k = ({ArrowLeft:'Left',ArrowRight:'Right',ArrowUp:'Up',ArrowDown:'Down',Escape:'Esc',Space:'Space',Enter:'Enter',Tab:'Tab',
    Backspace:'Backspace',Delete:'Delete',Insert:'Insert',Home:'Home',End:'End',PageUp:'PageUp',PageDown:'PageDown',
    Minus:'Minus',Equal:'Equal',Comma:'Comma',Period:'Period',Slash:'Slash',Backslash:'Backslash',BracketLeft:'BracketLeft',
    BracketRight:'BracketRight',Semicolon:'Semicolon',Quote:'Quote',Backquote:'Backquote',NumpadAdd:'NumAdd',
    NumpadSubtract:'NumSubtract',NumpadMultiply:'NumMultiply',NumpadDivide:'NumDivide',NumpadEnter:'Enter'})[c] || '';
  if (!k) { const x = (e.key || '').toUpperCase(); if (/^[A-Z0-9]$/.test(x)) k = x; else return ''; }
  return (e.ctrlKey ? 'Ctrl+' : '') + (e.altKey ? 'Alt+' : '') + (e.shiftKey ? 'Shift+' : '') + (e.metaKey ? 'Win+' : '') + k;
};"#;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lookups() {
        let mut u = BTreeMap::new();
        assert_eq!(lookup(&u, "Ctrl+T").as_deref(), Some("new_tab"));
        assert_eq!(lookup(&u, "ctrl+r").as_deref(), Some("reload"));
        u.insert("new_tab".into(), "Ctrl+K T".into());
        assert_eq!(lookup(&u, "Ctrl+T"), None);
        assert_eq!(lookup(&u, "Ctrl+K T").as_deref(), Some("new_tab"));
        assert!(!page_json(&u).contains("\"F5\""));
        // extension shortcuts: suggested key kept unless Lemon uses it
        set_ext_actions(vec![("ext:a".into(), "A: open".into(), "Ctrl+Shift+Y".into()), ("ext:b".into(), "B".into(), "Ctrl+T".into())]);
        let u = BTreeMap::new();
        assert_eq!(lookup(&u, "Ctrl+Shift+Y").as_deref(), Some("ext:a"));
        assert_eq!(lookup(&u, "Ctrl+T").as_deref(), Some("new_tab"));
        set_ext_actions(vec![]);
    }
}

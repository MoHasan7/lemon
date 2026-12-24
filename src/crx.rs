//! Chrome extensions: unpack a .crx (or take an unpacked folder) into
//! %LOCALAPPDATA%\Lemon\extensions\<name>, where the engine loads it from.

use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ExtInfo {
    pub id: String,
    pub name: String,
    pub folder: String,
    /// popup page inside the extension (action.default_popup), if any
    pub popup: String,
    pub options: String,
    pub enabled: bool,
}

pub fn ext_dir() -> PathBuf {
    let d = crate::settings::data_dir().join("extensions");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn registry_path() -> PathBuf {
    crate::settings::data_dir().join("extensions.json")
}

pub fn load_registry() -> Vec<ExtInfo> {
    std::fs::read(registry_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_registry(list: &[ExtInfo]) {
    if let Ok(b) = serde_json::to_vec_pretty(list) {
        let _ = std::fs::write(registry_path(), b);
    }
}

fn zip_start(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < 16 || &bytes[..4] != b"Cr24" {
        // some sites serve the plain zip
        if bytes.starts_with(b"PK") {
            return Ok(0);
        }
        return Err("Not a .crx file".into());
    }
    let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
    match u32_at(4) {
        3 => Ok(12 + u32_at(8)),
        2 => Ok(16 + u32_at(8) + u32_at(12)),
        v => Err(format!("Unknown .crx version {v}")),
    }
}

fn safe_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let n = n.trim_matches('_').to_string();
    if n.is_empty() { "extension".into() } else { n }
}

/// Unpack a .crx into the extensions folder and return the folder.
pub fn unpack_crx(file: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let start = zip_start(&bytes)?;
    if start >= bytes.len() {
        return Err("Broken .crx file".into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes[start..])).map_err(|e| e.to_string())?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("extension");
    let dest = ext_dir().join(safe_name(stem));
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        // enclosed_name() rejects "../" and absolute paths
        let Some(rel) = f.enclosed_name() else { continue };
        let out = dest.join(rel);
        if f.is_dir() {
            let _ = std::fs::create_dir_all(&out);
            continue;
        }
        if let Some(p) = out.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        std::fs::write(&out, buf).map_err(|e| e.to_string())?;
    }
    // Chrome refuses folders that still carry the store's signature folder
    let _ = std::fs::remove_dir_all(dest.join("_metadata"));
    if !dest.join("manifest.json").exists() {
        return Err("No manifest.json inside".into());
    }
    Ok(dest)
}

/// Copy an unpacked extension folder in, so the original can be moved.
pub fn import_folder(src: &Path) -> Result<PathBuf, String> {
    if !src.join("manifest.json").exists() {
        return Err("This folder has no manifest.json".into());
    }
    let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("extension");
    let dest = ext_dir().join(safe_name(name));
    if dest == src {
        return Ok(dest);
    }
    let _ = std::fs::remove_dir_all(&dest);
    copy_dir(src, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

fn copy_dir(src: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dest.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// popup and options pages from manifest.json (MV2 and MV3)
pub fn manifest_pages(folder: &Path) -> (String, String) {
    let Ok(text) = std::fs::read_to_string(folder.join("manifest.json")) else {
        return (String::new(), String::new());
    };
    let Ok(m) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else {
        return (String::new(), String::new());
    };
    let popup = ["action", "browser_action", "page_action"]
        .iter()
        .find_map(|k| m[*k]["default_popup"].as_str())
        .unwrap_or("")
        .to_string();
    let options = m["options_ui"]["page"]
        .as_str()
        .or(m["options_page"].as_str())
        .unwrap_or("")
        .to_string();
    (popup, options)
}

#[cfg(test)]
mod tests {
    #[test]
    fn crx3_offset() {
        let mut b = b"Cr24".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend(4u32.to_le_bytes());
        b.extend([0u8; 4]);
        b.extend(b"PK..");
        assert_eq!(super::zip_start(&b).unwrap(), 16);
    }
}

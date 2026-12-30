//! Chrome extensions: unpack a .crx (or take an unpacked folder) into the
//! profile's `extensions` folder, where the engine loads it from.
//!
//! 0.4.10: Chrome Web Store installs (see webstore.rs). A store .crx is a
//! CRX3 file: "Cr24", version 3, header length, a protobuf CrxFileHeader
//! (the publisher's and the store's public keys + signatures, and the
//! signed extension id), then the zip. WebView2 can only load an unpacked
//! folder (Profile7.AddBrowserExtension), and an unpacked extension's id
//! comes from the manifest's "key" or, without one, from the folder path.
//! The store's manifest has no "key", so Lemon writes the CRX's own public
//! key into manifest.json: the extension then has its real store id
//! (nngceckbapebfimnlniiiahkandclblb for Bitwarden) whatever folder it sits
//! in, so its saved data survives a move of Lemon's data folder, a
//! reinstall or an update, and the store page recognises it as installed.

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
    /// 0.4.10: version from manifest.json
    #[serde(default)]
    pub version: String,
    /// 0.4.10: installed from the Chrome Web Store (id is the store id)
    #[serde(default)]
    pub store: bool,
    /// 0.4.10: toolbar icon as a data: URL (small PNG)
    #[serde(default)]
    pub icon: String,
    /// 0.4.10: what may not work in this engine (English | Persian)
    #[serde(default)]
    pub warnings: Vec<(String, String)>,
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

/// 0.4.11: side_panel.default_path from manifest.json ("" = none)
pub fn side_panel(folder: &Path) -> String {
    let t = std::fs::read_to_string(folder.join("manifest.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}'))
        .ok()
        .and_then(|m| m["side_panel"]["default_path"].as_str().map(String::from))
        .unwrap_or_default()
}

/// side_panel() remembered per folder (push_state asks often)
pub fn side_panel_cached(folder: &str) -> String {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static MEMO: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    if let Ok(g) = MEMO.lock() {
        if let Some(k) = g.as_ref().and_then(|m| m.get(folder)) {
            return k.clone();
        }
    }
    let v = side_panel(Path::new(folder));
    if let Ok(mut g) = MEMO.lock() {
        g.get_or_insert_with(HashMap::new).insert(folder.to_string(), v.clone());
    }
    v
}

/// 0.4.11: the manifest's suggested key for opening the popup
/// (commands._execute_action, or _execute_browser_action in MV2) in
/// Lemon's form ("Ctrl+Shift+Y"); remembered per folder.
pub fn action_key(folder: &str) -> String {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static MEMO: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    if let Ok(g) = MEMO.lock() {
        if let Some(k) = g.as_ref().and_then(|m| m.get(folder)) {
            return k.clone();
        }
    }
    let t = std::fs::read_to_string(Path::new(folder).join("manifest.json")).unwrap_or_default();
    let m: serde_json::Value = serde_json::from_str(t.trim_start_matches('\u{feff}')).unwrap_or_default();
    let c = &m["commands"];
    let sk = [&c["_execute_action"], &c["_execute_browser_action"]]
        .iter()
        .find_map(|x| x["suggested_key"]["windows"].as_str().or(x["suggested_key"]["default"].as_str()).map(String::from))
        .unwrap_or_default();
    let k = key_from_manifest(&sk);
    if let Ok(mut g) = MEMO.lock() {
        g.get_or_insert_with(HashMap::new).insert(folder.to_string(), k.clone());
    }
    k
}

/// "Ctrl+Shift+Y" / "Alt+Shift+K" / "Ctrl+Comma" -> Lemon's names; "" when
/// it uses keys Lemon does not have (Command, MacCtrl, Search)
pub fn key_from_manifest(s: &str) -> String {
    let mut mods = (false, false, false);
    let mut key = String::new();
    for p in s.split('+').map(str::trim) {
        match p {
            "Ctrl" => mods.0 = true,
            "Alt" => mods.1 = true,
            "Shift" => mods.2 = true,
            "Command" | "MacCtrl" | "Search" => return String::new(),
            k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => key = k.to_ascii_uppercase(),
            "Comma" | "Period" | "Home" | "End" | "PageUp" | "PageDown" | "Space" | "Insert" | "Delete" | "Up" | "Down" | "Left" | "Right" => key = p.to_string(),
            _ => return String::new(),
        }
    }
    if key.is_empty() || !(mods.0 || mods.1) {
        return String::new();
    }
    format!("{}{}{}{key}", if mods.0 { "Ctrl+" } else { "" }, if mods.1 { "Alt+" } else { "" }, if mods.2 { "Shift+" } else { "" })
}

/// What the CRX header says.
#[derive(Debug, Default, Clone)]
pub struct CrxHead {
    pub version: u32,
    /// where the zip starts
    pub zip_start: usize,
    /// the public key (DER, SubjectPublicKeyInfo) whose hash is the id
    pub key: Vec<u8>,
    /// extension id (a-p letters) from the key, or "" for a plain zip
    pub id: String,
}

/// Chrome's extension id: first 16 bytes of SHA-256 of the public key,
/// each nibble as a letter a..p.
pub fn id_from_key(der: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(der);
    let mut s = String::with_capacity(32);
    for b in &h[..16] {
        s.push((b'a' + (b >> 4)) as char);
        s.push((b'a' + (b & 15)) as char);
    }
    s
}

fn id_from_raw(raw: &[u8]) -> String {
    let mut s = String::with_capacity(32);
    for b in raw.iter().take(16) {
        s.push((b'a' + (b >> 4)) as char);
        s.push((b'a' + (b & 15)) as char);
    }
    s
}

/// Minimal protobuf reader: (field number, wire type, bytes for type 2).
fn pb_fields(mut b: &[u8]) -> Result<Vec<(u64, u8, &[u8])>, String> {
    fn varint(b: &mut &[u8]) -> Result<u64, String> {
        let mut v = 0u64;
        for i in 0..10 {
            let Some((&x, rest)) = b.split_first() else { return Err("truncated header".into()) };
            *b = rest;
            v |= ((x & 0x7f) as u64) << (7 * i);
            if x & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("bad varint".into())
    }
    let mut out = vec![];
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        let (field, wt) = (tag >> 3, (tag & 7) as u8);
        match wt {
            0 => {
                varint(&mut b)?;
            }
            1 => b = b.get(8..).ok_or("truncated header")?,
            5 => b = b.get(4..).ok_or("truncated header")?,
            2 => {
                let n = varint(&mut b)? as usize;
                let v = b.get(..n).ok_or("truncated header")?;
                out.push((field, 2, v));
                b = &b[n..];
            }
            _ => return Err(format!("unsupported wire type {wt}")),
        }
    }
    Ok(out)
}

/// Read a .crx header (CRX3, old CRX2, or a plain zip some sites serve).
pub fn parse(bytes: &[u8]) -> Result<CrxHead, String> {
    if bytes.starts_with(b"PK") {
        return Ok(CrxHead { version: 0, zip_start: 0, ..Default::default() });
    }
    if bytes.len() < 16 || &bytes[..4] != b"Cr24" {
        return Err("Not a .crx file".into());
    }
    let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
    match u32_at(4) {
        3 => {
            let hl = u32_at(8);
            let start = 12usize.checked_add(hl).ok_or("Broken .crx file")?;
            if start > bytes.len() {
                return Err("Broken .crx file".into());
            }
            let header = &bytes[12..start];
            // CrxFileHeader: 2 = sha256_with_rsa, 3 = sha256_with_ecdsa
            // (AsymmetricKeyProof { 1 public_key, 2 signature }),
            // 10000 = signed_header_data (SignedData { 1 crx_id })
            let mut keys: Vec<Vec<u8>> = vec![];
            let mut crx_id = String::new();
            for (f, _, v) in pb_fields(header)? {
                match f {
                    2 | 3 => {
                        for (f2, _, k) in pb_fields(v)? {
                            if f2 == 1 {
                                keys.push(k.to_vec());
                            }
                        }
                    }
                    10000 => {
                        for (f2, _, id) in pb_fields(v)? {
                            if f2 == 1 {
                                crx_id = id_from_raw(id);
                            }
                        }
                    }
                    _ => {}
                }
            }
            // the key whose hash is the signed id (the publisher's key; the
            // store's own key is in the list as well)
            let key = keys.iter().find(|k| !crx_id.is_empty() && id_from_key(k) == crx_id).cloned();
            let (key, id) = match key {
                Some(k) => (k, crx_id),
                None if crx_id.is_empty() && !keys.is_empty() => {
                    let k = keys[0].clone();
                    let id = id_from_key(&k);
                    (k, id)
                }
                None => return Err("The .crx file's key does not match its id (damaged file?)".into()),
            };
            Ok(CrxHead { version: 3, zip_start: start, key, id })
        }
        2 => {
            let kl = u32_at(8);
            let sl = u32_at(12);
            let start = 16 + kl + sl;
            if start > bytes.len() {
                return Err("Broken .crx file".into());
            }
            let key = bytes[16..16 + kl].to_vec();
            let id = id_from_key(&key);
            Ok(CrxHead { version: 2, zip_start: start, key, id })
        }
        v => Err(format!("Unknown .crx version {v}")),
    }
}

/// 0.4.11: CRX3 signature check, as Chromium's crx_verifier.cc does it.
/// Every proof in the header (sha256_with_rsa = PKCS#1 v1.5 / SHA-256,
/// sha256_with_ecdsa = ECDSA P-256 / SHA-256, DER signature) must verify over
/// "CRX3 SignedData\0" + le32(len(signed_header_data)) + signed_header_data +
/// the zip; one of the keys must hash to the signed crx_id (the developer's
/// key), and with `require_store` one must be the Web Store's publisher key
/// ("ecdsa_2017_public", SHA-256 below from crx_verifier.cc).
pub const STORE_KEY_SHA256: [u8; 32] = [
    0x61, 0xf7, 0xf2, 0xa6, 0xbf, 0xcf, 0x74, 0xcd, 0x0b, 0xc1, 0xfe, 0x24, 0x97, 0xcc, 0x9b, 0x04, 0x25, 0x4c, 0x65, 0x8f, 0x79, 0xf2,
    0x14, 0x53, 0x92, 0x86, 0x7e, 0xa8, 0x36, 0x63, 0x67, 0xcf,
];

#[derive(Debug, Clone, Default)]
pub struct Verified {
    pub rsa: usize,
    pub ecdsa: usize,
    pub store_signed: bool,
}

pub fn verify3(bytes: &[u8], require_store: bool) -> Result<Verified, String> {
    use rsa::pkcs8::DecodePublicKey;
    use sha2::{Digest, Sha256};
    if bytes.len() < 12 || &bytes[..4] != b"Cr24" || bytes[4..8] != [3, 0, 0, 0] {
        return Err("not a CRX3 file".into());
    }
    let hl = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let start = 12usize.checked_add(hl).filter(|s| *s <= bytes.len()).ok_or("Broken .crx file")?;
    let header = &bytes[12..start];
    // Chromium refuses headers that contain zip end-of-directory markers
    if header.windows(4).any(|w| w == b"PK\x05\x06" || w == b"PK\x06\x07" || w == b"PK\x06\x06") {
        return Err("The .crx header is not valid".into());
    }
    let mut proofs: Vec<(bool, &[u8], &[u8])> = vec![]; // (is_rsa, key, sig)
    let mut signed: &[u8] = &[];
    for (f, _, v) in pb_fields(header)? {
        match f {
            2 | 3 => {
                let (mut k, mut s): (&[u8], &[u8]) = (&[], &[]);
                for (f2, _, x) in pb_fields(v)? {
                    match f2 {
                        1 => k = x,
                        2 => s = x,
                        _ => {}
                    }
                }
                proofs.push((f == 2, k, s));
            }
            10000 => signed = v,
            _ => {}
        }
    }
    let mut crx_id = String::new();
    for (f2, _, id) in pb_fields(signed)? {
        if f2 == 1 {
            crx_id = id_from_raw(id);
        }
    }
    if crx_id.is_empty() || proofs.is_empty() {
        return Err("The .crx file is not signed".into());
    }
    if !proofs.iter().any(|(_, k, _)| id_from_key(k) == crx_id) {
        return Err("The .crx file has no signature from the extension's own key".into());
    }
    let store_signed = proofs.iter().any(|(_, k, _)| Sha256::digest(k).as_slice() == STORE_KEY_SHA256);
    if require_store && !store_signed {
        return Err("The .crx file is not signed by the Chrome Web Store".into());
    }
    // the message is hashed once and checked against every key
    let mut h = Sha256::new();
    h.update(b"CRX3 SignedData\x00");
    h.update((signed.len() as u32).to_le_bytes());
    h.update(signed);
    h.update(&bytes[start..]);
    let digest = h.finalize();
    let mut out = Verified { store_signed, ..Default::default() };
    for (is_rsa, key, sig) in &proofs {
        if *is_rsa {
            let pk = rsa::RsaPublicKey::from_public_key_der(key).map_err(|_| "The .crx file has a key that cannot be read".to_string())?;
            pk.verify(rsa::Pkcs1v15Sign::new::<Sha256>(), &digest, sig)
                .map_err(|_| "A signature of the .crx file is wrong (the file was changed or damaged)".to_string())?;
            out.rsa += 1;
        } else {
            use p256::ecdsa::signature::hazmat::PrehashVerifier;
            let vk = p256::ecdsa::VerifyingKey::from_public_key_der(key).map_err(|_| "The .crx file has a key that cannot be read".to_string())?;
            let s = p256::ecdsa::Signature::from_der(sig).map_err(|_| "A signature of the .crx file cannot be read".to_string())?;
            vk.verify_prehash(&digest, &s).map_err(|_| "A signature of the .crx file is wrong (the file was changed or damaged)".to_string())?;
            out.ecdsa += 1;
        }
    }
    Ok(out)
}

fn safe_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    let n = n.trim_matches(|c| c == '_' || c == '.').to_string();
    if n.is_empty() { "extension".into() } else { n }
}

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Put `"key": "<base64 DER>"` into manifest text, keeping everything else
/// byte for byte (an existing key is left alone).
pub fn add_key(manifest: &str, key: &[u8]) -> String {
    let m = manifest.trim_start_matches('\u{feff}');
    if key.is_empty() {
        return m.to_string();
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(m) {
        if v.get("key").and_then(|k| k.as_str()).is_some_and(|k| !k.is_empty()) {
            return m.to_string();
        }
    }
    match m.find('{') {
        Some(i) => format!("{}{{\"key\": \"{}\",{}", &m[..i], b64(key), &m[i + 1..]),
        None => m.to_string(),
    }
}

/// The result of unpacking: folder, id (from the key; "" = path-based),
/// manifest version string.
#[derive(Debug, Clone)]
pub struct Unpacked {
    pub folder: PathBuf,
    pub id: String,
    pub version: String,
    /// 3 = CRX3, 2 = old CRX2, 0 = plain zip
    pub crx: u32,
    /// 0.4.11: what the signature check found ("" = not a CRX3)
    pub signed: String,
}

/// Unpack .crx bytes into `<extensions>\<id>-<version>` (a new folder for
/// every version: WebView2 drops an installed extension whose files change
/// under it). `want_id`: the id the store promised (checked).
pub fn unpack_bytes(bytes: &[u8], name_hint: &str, want_id: Option<&str>) -> Result<Unpacked, String> {
    let head = parse(bytes)?;
    // 0.4.11: CRX3 signatures are checked; a store download must also carry
    // the store's own signature
    let signed = if head.version == 3 {
        let v = verify3(bytes, want_id.is_some())?;
        format!("{} RSA + {} ECDSA signatures ok{}", v.rsa, v.ecdsa, if v.store_signed { ", signed by the Chrome Web Store" } else { "" })
    } else {
        String::new()
    };
    if let Some(w) = want_id {
        if !head.id.is_empty() && head.id != w {
            return Err(format!("The downloaded package is for another extension ({} instead of {w})", head.id));
        }
    }
    let start = head.zip_start;
    if start >= bytes.len() {
        return Err("Broken .crx file".into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes[start..])).map_err(|e| format!("Broken .crx file: {e}"))?;
    let manifest_text = {
        let mut f = zip.by_name("manifest.json").map_err(|_| "No manifest.json inside".to_string())?;
        let mut s = String::new();
        f.read_to_string(&mut s).map_err(|e| format!("manifest.json: {e}"))?;
        s
    };
    let mv: serde_json::Value = serde_json::from_str(manifest_text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("manifest.json is not valid: {e}"))?;
    let version = mv["version"].as_str().unwrap_or("0").to_string();
    let base = if head.id.is_empty() { safe_name(name_hint) } else { head.id.clone() };
    let dest = ext_dir().join(safe_name(&format!("{base}-{version}")));
    let tmp = ext_dir().join(format!("{}.part", safe_name(&format!("{base}-{version}"))));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let res: Result<(), String> = (|| {
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
            // enclosed_name() rejects "../" and absolute paths
            let Some(rel) = f.enclosed_name() else { continue };
            // the store's signature folder: WebView2 refuses names starting
            // with "_" other than _locales (E_ACCESSDENIED)
            let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_default();
            if first == "_metadata" || first == "__MACOSX" {
                continue;
            }
            let out = tmp.join(&rel);
            if f.is_dir() {
                let _ = std::fs::create_dir_all(&out);
                continue;
            }
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut buf = Vec::with_capacity(f.size() as usize);
            f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            if rel == Path::new("manifest.json") {
                buf = add_key(&String::from_utf8_lossy(&buf), &head.key).into_bytes();
            }
            std::fs::write(&out, buf).map_err(|e| if crate::storage::is_disk_full(&e) { format!("The disk is full: {e}") } else { e.to_string() })?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if let Some(bad) = reserved_names(&tmp) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!("The extension has a file or folder named \"{bad}\"; the engine refuses names that start with _"));
    }
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(Unpacked { folder: dest, id: head.id, version, crx: head.version, signed })
}

/// A name starting with "_" anywhere except _locales (WebView2 refuses it).
fn reserved_names(dir: &Path) -> Option<String> {
    let rd = std::fs::read_dir(dir).ok()?;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with('_') && n != "_locales" {
            return Some(n);
        }
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) && n != "_locales" {
            if let Some(b) = reserved_names(&e.path()) {
                return Some(b);
            }
        }
    }
    None
}

/// Unpack a .crx file dropped on the window.
pub fn unpack_crx(file: &Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("extension");
    unpack_bytes(&bytes, stem, None).map(|u| u.folder)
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
    let _ = std::fs::remove_dir_all(dest.join("_metadata"));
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

fn read_manifest(folder: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(folder.join("manifest.json")).ok()?;
    serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')).ok()
}

/// popup and options pages from manifest.json (MV2 and MV3)
pub fn manifest_pages(folder: &Path) -> (String, String) {
    let Some(m) = read_manifest(folder) else {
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

/// version, toolbar icon (data: URL, ≤ 64 KB file) and warnings
pub fn manifest_extras(folder: &Path) -> (String, String, Vec<(String, String)>) {
    let Some(m) = read_manifest(folder) else {
        return (String::new(), String::new(), vec![]);
    };
    let version = m["version"].as_str().unwrap_or("").to_string();
    let icon = icon_path(&m)
        .and_then(|rel| {
            let p = folder.join(rel.trim_start_matches('/'));
            let b = std::fs::read(&p).ok()?;
            if b.len() > 64 * 1024 {
                return None;
            }
            let mime = if rel.to_ascii_lowercase().ends_with(".svg") { "image/svg+xml" } else { "image/png" };
            Some(format!("data:{mime};base64,{}", b64(&b)))
        })
        .unwrap_or_default();
    let warnings = crate::webstore::analyze(&m).warnings;
    (version, icon, warnings)
}

/// The icon closest to 32 px: action icon first, then the extension's icons.
fn icon_path(m: &serde_json::Value) -> Option<String> {
    let pick = |v: &serde_json::Value| -> Option<String> {
        if let Some(s) = v.as_str() {
            return Some(s.to_string());
        }
        let o = v.as_object()?;
        let mut best: Option<(i64, String)> = None;
        for (k, p) in o {
            let Some(p) = p.as_str() else { continue };
            let n: i64 = k.parse().unwrap_or(0);
            let score = if n >= 32 { n - 32 } else { (32 - n) * 3 };
            if best.as_ref().is_none_or(|(s, _)| score < *s) {
                best = Some((score, p.to_string()));
            }
        }
        best.map(|b| b.1)
    };
    ["action", "browser_action", "page_action"]
        .iter()
        .find_map(|k| pick(&m[*k]["default_icon"]))
        .or_else(|| pick(&m["icons"]))
}

/// Display name: resolves "__MSG_x__" from _locales (Persian, then the
/// default locale, then English).
pub fn display_name(folder: &Path, engine_name: &str) -> String {
    let Some(m) = read_manifest(folder) else { return engine_name.to_string() };
    let raw = m["name"].as_str().unwrap_or(engine_name);
    if !raw.starts_with("__MSG_") {
        return raw.to_string();
    }
    let key = raw.trim_start_matches("__MSG_").trim_end_matches("__").to_ascii_lowercase();
    let def = m["default_locale"].as_str().unwrap_or("en").to_string();
    for loc in ["fa", def.as_str(), "en", "en_US"] {
        let Ok(t) = std::fs::read_to_string(folder.join("_locales").join(loc).join("messages.json")) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')) else { continue };
        if let Some(o) = v.as_object() {
            for (k, e) in o {
                if k.to_ascii_lowercase() == key {
                    if let Some(s) = e["message"].as_str() {
                        return s.to_string();
                    }
                }
            }
        }
    }
    m["short_name"].as_str().unwrap_or(engine_name).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pb_len(field: u64, data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        let mut tag = field << 3 | 2;
        loop {
            let b = (tag & 0x7f) as u8;
            tag >>= 7;
            if tag == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
        let mut n = data.len() as u64;
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
        out.extend_from_slice(data);
        out
    }

    fn fake_crx3(key: &[u8], other_key: &[u8], zip: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        let raw_id = Sha256::digest(key)[..16].to_vec();
        let mut header = vec![];
        header.extend(pb_len(2, &[pb_len(1, other_key), pb_len(2, b"sig")].concat()));
        header.extend(pb_len(2, &[pb_len(1, key), pb_len(2, b"sig")].concat()));
        header.extend(pb_len(10000, &pb_len(1, &raw_id)));
        let mut b = b"Cr24".to_vec();
        b.extend(3u32.to_le_bytes());
        b.extend((header.len() as u32).to_le_bytes());
        b.extend(header);
        b.extend_from_slice(zip);
        b
    }

    #[test]
    fn crx3_header_and_id() {
        let b = fake_crx3(b"publisher-key-der", b"store-key-der", b"PK\x03\x04rest");
        let h = parse(&b).unwrap();
        assert_eq!(h.version, 3);
        assert_eq!(h.key, b"publisher-key-der");
        assert_eq!(h.id, id_from_key(b"publisher-key-der"));
        assert_eq!(&b[h.zip_start..h.zip_start + 2], b"PK");
        assert!(h.id.chars().all(|c| ('a'..='p').contains(&c)) && h.id.len() == 32);
    }

    #[test]
    fn crx3_wrong_id_refused() {
        let mut b = fake_crx3(b"k1", b"k2", b"PK");
        // corrupt the signed id (last bytes of the header)
        let hl = u32::from_le_bytes([b[8], b[9], b[10], b[11]]) as usize;
        b[12 + hl - 1] ^= 0xff;
        assert!(parse(&b).is_err());
    }

    #[test]
    fn plain_zip_and_garbage() {
        assert_eq!(parse(b"PK\x03\x04").unwrap().zip_start, 0);
        assert!(parse(b"hello world, not a crx").is_err());
        assert!(parse(b"Cr24\x03\0\0\0\xff\xff\0\0").is_err());
    }

    #[test]
    fn key_added_once() {
        let m = "\u{feff}{\n  \"name\": \"x\"\n}";
        let out = add_key(m, b"\x01\x02\x03");
        assert!(out.starts_with("{\"key\": \"AQID\","));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["key"], "AQID");
        assert_eq!(v["name"], "x");
        assert_eq!(add_key(&out, b"\x09"), out);
    }

    #[test]
    fn known_store_id() {
        // Chrome's documented example: the id is derived from the key's
        // SHA-256 as letters a-p
        assert_eq!(id_from_raw(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0, 0, 0, 0, 0, 0, 0, 0xff]), "abcdefghijklmnopaaaaaaaaaaaaaapp");
    }
}

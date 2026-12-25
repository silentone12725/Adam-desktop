//! `identity_bundle.go`: export and import of an identity as a `.zip`: a plain `manifest.json` (so anyone can see what
//! the file is) and `identity.enc`, an AES-256-GCM encrypted inner zip of the identity files. The key comes from a
//! passphrase through PBKDF2-SHA256; the exact manifest bytes are the authenticated data, so editing the manifest
//! breaks decryption.
//!
//! Import treats the file as hostile: it is size-checked, parsed only by the strict zip reader, held to exactly the
//! expected entries, bounded in every dimension, and authenticated before anything is unpacked. Nothing in the zip
//! chooses a path, a name or a permission.

use std::collections::HashMap;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use bad_apple_core::jsontree::{self, Json};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::deviceid::{DEVICE_ID_FILE, android_id_ok, trim_space};
use crate::identity::{
    IDENTITY_FILE_NAMES, IdentityError, IdentityFiles, IdentityInfo, IdentityStore, MAX_IDENTITY_FILE,
    is_identity_file_name, profile_info, validate_identity_label,
};
use crate::strictzip::{read_strict_zip, write_zip};

pub const BUNDLE_MANIFEST_NAME: &str = "manifest.json";
pub const BUNDLE_CIPHER_NAME: &str = "identity.enc";
const MAX_MANIFEST_BYTES: u64 = 16 << 10;
const MAX_CIPHER_BYTES: u64 = 192 << 10;
/// The shortest accepted export passphrase.
pub const MIN_PASSPHRASE_RUNES: usize = 10;
const MAX_PASSPHRASE_BYTES: usize = 256;
pub const KDF_ITERATIONS: u32 = 600_000;
const MIN_KDF_ITERATIONS: i64 = 200_000;
const MAX_KDF_ITERATIONS: i64 = 2_000_000;
const SALT_BYTES: usize = 16;
const NONCE_BYTES: usize = 12;

fn check_passphrase(p: &str) -> Result<(), IdentityError> {
    if p.chars().count() < MIN_PASSPHRASE_RUNES || p.len() > MAX_PASSPHRASE_BYTES {
        return Err(IdentityError::Passphrase);
    }
    Ok(())
}

fn derive_key(pass: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(pass.as_bytes(), salt, iterations, &mut key);
    key
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Everything a bundle's author chooses, so a test can fix the random parts.
pub struct BundleParams<'a> {
    pub salt: [u8; SALT_BYTES],
    pub nonce: [u8; NONCE_BYTES],
    pub created: &'a str,
    pub iterations: u32,
}

fn build_bundle(
    label: &str,
    profile: &str,
    files: &IdentityFiles,
    pass: &str,
    params: Option<BundleParams<'_>>,
) -> Result<Vec<u8>, IdentityError> {
    check_passphrase(pass)?;
    let Some((p, model, release)) = profile_info(profile) else {
        return Err(IdentityError::Invalid);
    };
    let inner_entries: Vec<(&str, &[u8])> = IDENTITY_FILE_NAMES
        .iter()
        .filter_map(|n| files.get(*n).map(|b| (*n, b.as_slice())))
        .collect();
    let inner = write_zip(&inner_entries);
    let hashes: std::collections::BTreeMap<&String, String> =
        files.iter().map(|(n, b)| (n, hex(&Sha256::digest(b)))).collect();
    let (salt, nonce, created, iterations) = match params {
        Some(p) => (p.salt, p.nonce, p.created.to_string(), p.iterations),
        None => {
            let (mut s, mut n) = ([0u8; SALT_BYTES], [0u8; NONCE_BYTES]);
            getrandom::fill(&mut s).map_err(|e| IdentityError::Other(e.to_string()))?;
            getrandom::fill(&mut n).map_err(|e| IdentityError::Other(e.to_string()))?;
            (s, n, crate::identity::rfc3339_now(), KDF_ITERATIONS)
        }
    };
    let manifest = json!({
        "format": 1, "label": label, "profile": p, "model": model, "release": release, "created": created,
        "files": hashes,
        "kdf": {"name": "pbkdf2-sha256", "iterations": iterations, "salt": STANDARD.encode(salt)},
        "cipher": {"name": "aes-256-gcm", "nonce": STANDARD.encode(nonce)},
    });
    let manifest = serde_json::to_string_pretty(&manifest)
        .map_err(|e| IdentityError::Other(e.to_string()))?
        .into_bytes();
    let key = derive_key(pass, &salt, iterations);
    let aead = Aes256Gcm::new_from_slice(&key).map_err(|e| IdentityError::Other(e.to_string()))?;
    // the manifest bytes are the authenticated data
    let sealed = aead
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &inner,
                aad: &manifest,
            },
        )
        .map_err(|e| IdentityError::Other(e.to_string()))?;
    Ok(write_zip(&[
        (BUNDLE_MANIFEST_NAME, &manifest),
        (BUNDLE_CIPHER_NAME, &sealed),
    ]))
}

/// What a parsed manifest holds that import uses.
pub(crate) struct Manifest {
    pub label: String,
    pub profile: String,
    files: HashMap<String, String>,
    nonce: Vec<u8>,
    salt: Vec<u8>,
    iterations: u32,
}

/// `rejectDuplicateKeys`: fails when any JSON object repeats a key (two parsers could otherwise read different values
/// from the same bytes).
fn has_duplicate_keys(j: &Json) -> bool {
    match j {
        Json::Obj(m) => {
            let mut seen = std::collections::HashSet::new();
            m.iter().any(|(k, v)| !seen.insert(k.as_str()) || has_duplicate_keys(v))
        }
        Json::Arr(a) => a.iter().any(has_duplicate_keys),
        _ => false,
    }
}

/// Go's `base64.StdEncoding.Strict().DecodeString`: padded, no spare bits, and it ignores carriage returns and newlines.
fn strict_b64(s: &str) -> Option<Vec<u8>> {
    let cleaned: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    STANDARD.decode(cleaned).ok()
}

/// `time.Parse(time.RFC3339, s)` as a yes or no: `YYYY-MM-DDTHH:MM:SS`, optional fraction, then `Z` or `+hh:mm`.
fn rfc3339_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |from: usize, n: usize| -> Option<u32> {
        let part = b.get(from..from + n)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |a, d| a * 10 + u32::from(d - b'0')))
    };
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) = (
        digits(0, 4),
        digits(5, 2),
        digits(8, 2),
        digits(11, 2),
        digits(14, 2),
        digits(17, 2),
    ) else {
        return false;
    };
    if b.get(4) != Some(&b'-')
        || b.get(7) != Some(&b'-')
        || b.get(10) != Some(&b'T')
        || b.get(13) != Some(&b':')
        || b.get(16) != Some(&b':')
    {
        return false;
    }
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let dim = match mo {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return false,
    };
    if d < 1 || d > dim || h >= 24 || mi >= 60 || se >= 60 {
        return false;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') || b.get(i) == Some(&b',') {
        let n = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if n == 0 {
            return false;
        }
        i += 1 + n;
    }
    match b.get(i) {
        Some(b'Z') => i + 1 == b.len(),
        Some(b'+' | b'-') => {
            let (Some(oh), Some(om)) = (digits(i + 1, 2), digits(i + 4, 2)) else {
                return false;
            };
            b.get(i + 3) == Some(&b':') && i + 6 == b.len() && oh <= 24 && om <= 60
        }
        _ => false,
    }
}

fn parse_manifest(raw: &[u8]) -> Result<Manifest, IdentityError> {
    let bad = IdentityError::Bundle;
    if raw.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(bad);
    }
    let doc = jsontree::parse(raw).map_err(|_| IdentityError::Bundle)?;
    if has_duplicate_keys(&doc) {
        return Err(bad);
    }
    // the strict decode: unknown fields and wrong types are refused; a missing field is empty
    let Json::Obj(top) = &doc else { return Err(bad) };
    let mut m = Manifest {
        label: String::new(),
        profile: String::new(),
        files: HashMap::new(),
        nonce: Vec::new(),
        salt: Vec::new(),
        iterations: 0,
    };
    let (mut format, mut model, mut release, mut created) = (0i64, String::new(), String::new(), String::new());
    let (mut kdf_name, mut iters, mut salt_s, mut cipher_name, mut nonce_s) =
        (String::new(), 0i64, String::new(), String::new(), String::new());
    let string = |v: &Json, out: &mut String| -> bool {
        match v {
            Json::Str(s) => {
                *out = s.clone();
                true
            }
            Json::Null => true,
            _ => false,
        }
    };
    for (k, v) in top {
        let ok = if jsontree::key_is(k, "format") {
            match v {
                Json::Number(n) => n.parse().map(|i| format = i).is_ok(),
                Json::Null => true,
                _ => false,
            }
        } else if jsontree::key_is(k, "label") {
            string(v, &mut m.label)
        } else if jsontree::key_is(k, "profile") {
            string(v, &mut m.profile)
        } else if jsontree::key_is(k, "model") {
            string(v, &mut model)
        } else if jsontree::key_is(k, "release") {
            string(v, &mut release)
        } else if jsontree::key_is(k, "created") {
            string(v, &mut created)
        } else if jsontree::key_is(k, "files") {
            match v {
                Json::Obj(fm) => {
                    fm.iter().all(|(_, h)| matches!(h, Json::Str(_) | Json::Null)) && {
                        m.files = fm
                            .iter()
                            .map(|(n, h)| (n.clone(), if let Json::Str(s) = h { s.clone() } else { String::new() }))
                            .collect();
                        true
                    }
                }
                Json::Null => true,
                _ => false,
            }
        } else if jsontree::key_is(k, "kdf") {
            match v {
                Json::Obj(o) => o.iter().all(|(kk, vv)| {
                    if jsontree::key_is(kk, "name") {
                        string(vv, &mut kdf_name)
                    } else if jsontree::key_is(kk, "iterations") {
                        match vv {
                            Json::Number(n) => n.parse().map(|i| iters = i).is_ok(),
                            Json::Null => true,
                            _ => false,
                        }
                    } else if jsontree::key_is(kk, "salt") {
                        string(vv, &mut salt_s)
                    } else {
                        false
                    }
                }),
                Json::Null => true,
                _ => false,
            }
        } else if jsontree::key_is(k, "cipher") {
            match v {
                Json::Obj(o) => o.iter().all(|(kk, vv)| {
                    if jsontree::key_is(kk, "name") {
                        string(vv, &mut cipher_name)
                    } else if jsontree::key_is(kk, "nonce") {
                        string(vv, &mut nonce_s)
                    } else {
                        false
                    }
                }),
                Json::Null => true,
                _ => false,
            }
        } else {
            false // an unknown field
        };
        if !ok {
            return Err(bad);
        }
    }
    if format != 1 {
        return Err(bad);
    }
    match validate_identity_label(&m.label) {
        Ok(l) if l == m.label => {}
        _ => return Err(bad),
    }
    let release_ok = !release.is_empty() && release.len() <= 2 && release.bytes().all(|c| c.is_ascii_digit());
    match profile_info(&m.profile) {
        Some((p, mo, r)) if p == m.profile && mo == model && r == release && release_ok => {}
        _ => return Err(bad),
    }
    if !rfc3339_ok(&created) {
        return Err(bad);
    }
    if kdf_name != "pbkdf2-sha256"
        || !(MIN_KDF_ITERATIONS..=MAX_KDF_ITERATIONS).contains(&iters)
        || cipher_name != "aes-256-gcm"
    {
        return Err(bad);
    }
    m.salt = strict_b64(&salt_s)
        .filter(|s| s.len() == SALT_BYTES)
        .ok_or(IdentityError::Bundle)?;
    m.nonce = strict_b64(&nonce_s)
        .filter(|s| s.len() == NONCE_BYTES)
        .ok_or(IdentityError::Bundle)?;
    m.iterations = iters as u32;
    if m.files.is_empty() || m.files.len() > IDENTITY_FILE_NAMES.len() || !m.files.contains_key(DEVICE_ID_FILE) {
        return Err(bad);
    }
    for (n, h) in &m.files {
        if !is_identity_file_name(n) || h.len() != 64 || !h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(bad);
        }
    }
    Ok(m)
}

/// Authenticates and unpacks a bundle. Every failure is [`IdentityError::Bundle`].
pub(crate) fn open_bundle(data: &[u8], pass: &str) -> Result<(Manifest, IdentityFiles), IdentityError> {
    if pass.is_empty() || pass.len() > MAX_PASSPHRASE_BYTES {
        return Err(IdentityError::Bundle);
    }
    let limits = HashMap::from([
        (BUNDLE_MANIFEST_NAME, MAX_MANIFEST_BYTES),
        (BUNDLE_CIPHER_NAME, MAX_CIPHER_BYTES),
    ]);
    let outer =
        read_strict_zip(data, &limits, &[BUNDLE_MANIFEST_NAME, BUNDLE_CIPHER_NAME]).ok_or(IdentityError::Bundle)?;
    let raw = &outer[BUNDLE_MANIFEST_NAME];
    let m = parse_manifest(raw)?;
    let key = derive_key(pass, &m.salt, m.iterations);
    let aead = Aes256Gcm::new_from_slice(&key).map_err(|_| IdentityError::Bundle)?;
    // a wrong passphrase and a tampered file are indistinguishable
    let inner = aead
        .decrypt(
            Nonce::from_slice(&m.nonce),
            Payload {
                msg: &outer[BUNDLE_CIPHER_NAME],
                aad: raw,
            },
        )
        .map_err(|_| IdentityError::Bundle)?;
    let inner_limits: HashMap<&str, u64> = IDENTITY_FILE_NAMES.iter().map(|n| (*n, MAX_IDENTITY_FILE)).collect();
    let got = read_strict_zip(&inner, &inner_limits, &[DEVICE_ID_FILE]).ok_or(IdentityError::Bundle)?;
    if got.len() != m.files.len() {
        return Err(IdentityError::Bundle);
    }
    let mut files = IdentityFiles::new();
    for (n, b) in got {
        let ok = m
            .files
            .get(&n)
            .is_some_and(|want| bool::from(hex(&Sha256::digest(&b)).as_bytes().ct_eq(want.as_bytes())));
        if !ok {
            return Err(IdentityError::Bundle);
        }
        files.insert(n, b);
    }
    if !android_id_ok(trim_space(&String::from_utf8_lossy(&files[DEVICE_ID_FILE]))) {
        return Err(IdentityError::Bundle);
    }
    Ok((m, files))
}

impl IdentityStore {
    /// `ExportActive`: exports the active identity (the label is stored in the file).
    pub fn export_active(&self, label: &str, pass: &str) -> Result<Vec<u8>, IdentityError> {
        let label = validate_identity_label(label)?;
        let files = self.snapshot_active()?;
        build_bundle(&label, &self.active_profile_value(), &files, pass, None)
    }

    /// `ExportSaved`: exports a saved identity.
    pub fn export_saved(&self, id: &str, pass: &str) -> Result<Vec<u8>, IdentityError> {
        let (meta, files) = self.load_saved(id)?;
        build_bundle(&meta.label, &meta.profile, &files, pass, None)
    }

    /// An export with the random parts fixed, for fixtures.
    pub fn export_active_with(
        &self,
        label: &str,
        pass: &str,
        params: BundleParams<'_>,
    ) -> Result<Vec<u8>, IdentityError> {
        let label = validate_identity_label(label)?;
        let files = self.snapshot_active()?;
        build_bundle(&label, &self.active_profile_value(), &files, pass, Some(params))
    }

    /// `Import`: adds the identity in a bundle to the saved list. It never touches the active identity. Failed
    /// passphrase attempts are throttled.
    pub fn import(&self, data: &[u8], pass: &str) -> Result<IdentityInfo, IdentityError> {
        if self.throttled() {
            return Err(IdentityError::Throttled);
        }
        let (m, files) = match open_bundle(data, pass) {
            Ok(v) => v,
            Err(e) => {
                self.note_failure();
                return Err(e);
            }
        };
        let mut label = m.label.clone();
        for n in 2..100 {
            // a label that is taken gets a number instead of failing the import
            if self.label_free(&label) {
                break;
            }
            let suffix = format!(" ({n})");
            let mut base: Vec<char> = m.label.chars().collect();
            if base.len() + suffix.chars().count() > 40 {
                base.truncate(40 - suffix.chars().count());
            }
            label = format!("{}{suffix}", trim_space(&base.into_iter().collect::<String>()));
        }
        self.add(&label, &m.profile, &files)
    }
}

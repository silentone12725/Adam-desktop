//! Upgrading from the Electron app: its saved choices are carried into this app's on the first start, so that the user
//! finds everything as they left it. The Apple sign-in needs nothing: both apps keep it in `<config>/adam/drm`.
//!
//! The Electron app kept two files in that config folder: `electron-prefs.json` (plain JSON) and `adam-store.enc`
//! (encrypted by Electron's `safeStorage`: a key in the desktop keyring or a fixed one on Linux, DPAPI on Windows).
//! Neither file is changed. A choice already made in this app is never overwritten.

use std::path::Path;

use serde_json::{Map, Value};

/// Set once each file has been read. A store that cannot be opened (a locked keyring) is tried again next start.
const PREFS_DONE: &str = "imported_electron_prefs";
const STORE_DONE: &str = "imported_electron_store";

pub fn run() {
    let dir = bad_apple_appdir::config();
    if !crate::prefs::get_bool(PREFS_DONE, false) {
        let file = dir.join("electron-prefs.json");
        if let Some(old) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            apply(from_prefs(&old));
            crate::prefs::set(PREFS_DONE, true.into());
        }
    }
    if !crate::prefs::get_bool(STORE_DONE, false) {
        if let Ok(raw) = std::fs::read(dir.join("adam-store.enc")) {
            match open_store(&raw, &dir) {
                Some(old) => {
                    apply(from_store(&old));
                    crate::prefs::set(STORE_DONE, true.into());
                }
                None => log::warn!("the earlier app's saved settings could not be opened; trying again next start"),
            }
        }
    }
}

fn apply(found: Vec<(String, Value)>) {
    let have = crate::prefs::all();
    for (k, v) in found {
        if !have.contains_key(&k) {
            crate::prefs::set(&k, v);
        }
    }
}

/// What `electron-prefs.json` says, under this app's names.
fn from_prefs(old: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut put = |k: &str, v: Value| out.push((k.to_owned(), v));
    // The Electron app followed the system when nothing was chosen; this app's own default is dark.
    let appearance = old["themeAppearance"].as_str().filter(|a| ["light", "dark", "system"].contains(a));
    put("appearance", appearance.unwrap_or("system").into());
    for (from, to) in [("reduceMotion", "reduce_motion"), ("hideRadio", "hide_radio"), ("artTheme", "arttheme"),
        ("miniArtTheme", "miniart"), ("showEqButton", "showEqButton")]
    {
        if let Some(b) = old[from].as_bool() {
            put(to, b.into());
        }
    }
    if let Some(a) = old["themeNavBgAlpha"].as_f64() {
        put("sidebar_alpha", serde_json::json!(a.clamp(0., 1.)));
    }
    for (from, to) in [("persistLimitMB", "cache_limit_mb"), ("persistTTLDays", "cache_ttl_days")] {
        if let Some(n) = old[from].as_i64().filter(|n| *n > 0) {
            put(to, n.into());
        }
    }
    for s in old["linkSchemes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if crate::links::LINK_SCHEMES.contains(&s) {
            put(&format!("link_{s}"), true.into());
        }
    }
    // The telemetry answer, so nobody is asked twice and the schedule carries on.
    let t = &old["telemetry"];
    if let Some(version) = t["consent"]["version"].as_u64() {
        let level = match (t["consent"]["decision"].as_str(), t["consent"]["level"].as_str()) {
            (Some("granted"), Some("minimal")) => "minimal",
            // A decision stored before there were levels was for everything.
            (Some("granted"), _) => "standard",
            _ => "off",
        };
        put("telemetry_level", level.into());
        put("telemetry_consent_version", version.to_string().into());
    }
    if let Some(id) = t["fallbackId"].as_str() {
        put("telemetry_fallback_id", id.into());
    }
    if let Some(ms) = t["lastPing"].as_i64() {
        put("telemetry_last_ping", (ms / 1000).into());
    }
    out
}

/// What the encrypted store says, under this app's names. Its switches were saved as the words `true` and `false`.
fn from_store(old: &Map<String, Value>) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut put = |k: &str, v: Value| out.push((k.to_owned(), v));
    let said = |k: &str| match old.get(k) {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::String(s)) => Some(s == "true"),
        _ => None,
    };
    // Each switch with what the Electron app did when it had never been touched, which is not always this app's default.
    for (from, to, untouched) in [("historyEnabled", "history", true), ("hotkeysEnabled", "hotkeys", true),
        ("resumeEnabled", "resume", true), ("soundCheckEnabled", "soundcheck", false), ("discordEnabled", "discord", false)]
    {
        put(to, said(from).unwrap_or(untouched).into());
    }
    let text = |k: &str| old.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    if let Some(sk) = text("lastfm_sk") {
        put("lastfm_sk", sk.into());
        put("lastfm_on", true.into());
        if let Some(u) = text("lastfm_user") {
            put("lastfm_user", u.into());
        }
    }
    if let Some(token) = text("lb_token") {
        put("lb_token", token.into());
        put("lb_on", true.into());
        if let Some(u) = text("lb_user") {
            put("lb_user", u.into());
        }
    }
    if let Some(email) = text("drm_email") {
        put("apple_id", email.into());
    }
    // Shortcuts the user changed. The rest keep this app's keys.
    if let Some(b) = text("hotkeyBindings").and_then(|t| serde_json::from_str::<Value>(t).ok()) {
        for (id, was) in [("playPause", " "), ("seekForward", "ArrowRight"), ("seekBack", "ArrowLeft"),
            ("volUp", "ArrowUp"), ("volDown", "ArrowDown"), ("love", "l")]
        {
            if let Some(k) = b[id].as_str().filter(|k| !k.is_empty() && *k != was) {
                put(&format!("hotkey_{id}"), key_name(k).into());
            }
        }
    }
    out
}

/// A browser's key name as this app writes it.
fn key_name(k: &str) -> String {
    match k {
        " " => "space".into(),
        _ => k.strip_prefix("Arrow").unwrap_or(k).to_lowercase(),
    }
}

/// The store's contents: plain JSON where Electron had no encryption, otherwise opened with the key it used.
fn open_store(raw: &[u8], dir: &Path) -> Option<Map<String, Value>> {
    let parse = |b: &[u8]| serde_json::from_slice::<Map<String, Value>>(b).ok();
    parse(raw).or_else(|| safe_storage::open(raw, dir, &parse))
}

/// Chromium's `os_crypt`, which `safeStorage` is.
#[cfg(not(windows))]
mod safe_storage {
    use std::path::Path;

    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    use serde_json::{Map, Value};
    use sha1::{Digest, Sha1};

    type Parse<'a> = dyn Fn(&[u8]) -> Option<Map<String, Value>> + 'a;

    /// `v10` uses a password built into Chromium, `v11` one kept in the desktop keyring.
    pub fn open(raw: &[u8], _dir: &Path, parse: &Parse) -> Option<Map<String, Value>> {
        let (tag, data) = raw.split_at_checked(3)?;
        let passwords = match tag {
            b"v10" => vec!["peanuts".to_owned()],
            b"v11" => keyring(),
            _ => return None,
        };
        passwords.iter().find_map(|p| parse(&decrypt(data, p)?))
    }

    pub(super) fn key(password: &str) -> [u8; 16] {
        // PBKDF2-HMAC-SHA1 with one round: the first block of the MAC of the salt and the block number.
        let mut k = [0u8; 64];
        if password.len() > 64 {
            k[..20].copy_from_slice(&Sha1::digest(password.as_bytes()));
        } else {
            k[..password.len()].copy_from_slice(password.as_bytes());
        }
        let pad = |x: u8| k.map(|b| b ^ x);
        let inner = Sha1::new().chain_update(pad(0x36)).chain_update(b"saltysalt\0\0\0\x01").finalize();
        let outer = Sha1::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
        let mut out = [0u8; 16];
        out.copy_from_slice(&outer[..16]);
        out
    }

    fn decrypt(data: &[u8], password: &str) -> Option<Vec<u8>> {
        cbc::Decryptor::<aes::Aes128>::new(&key(password).into(), &[b' '; 16].into())
            .decrypt_padded_vec_mut::<Pkcs7>(data)
            .ok()
    }

    /// The passwords Electron may have stored for this app, from the Secret Service and from KWallet.
    fn keyring() -> Vec<String> {
        let Ok(bus) = zbus::blocking::Connection::session() else { return Vec::new() };
        let mut found = secret_service(&bus).unwrap_or_default();
        found.extend(kwallet(&bus).unwrap_or_default());
        found
    }

    const APPS: [&str; 4] = ["Adam", "adam", "Chromium", "chrome"];

    fn secret_service(bus: &zbus::blocking::Connection) -> zbus::Result<Vec<String>> {
        use std::collections::HashMap;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value as V};
        let service = zbus::blocking::Proxy::new(bus, "org.freedesktop.secrets", "/org/freedesktop/secrets",
            "org.freedesktop.Secret.Service")?;
        let (_, session): (OwnedValue, OwnedObjectPath) = service.call("OpenSession", &("plain", V::from("")))?;
        let mut out = Vec::new();
        for app in APPS {
            let (items, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
                service.call("SearchItems", &(HashMap::from([("application", app)]),))?;
            for item in items {
                let item = zbus::blocking::Proxy::new(bus, "org.freedesktop.secrets", item, "org.freedesktop.Secret.Item")?;
                let (_, _, value, _): (OwnedObjectPath, Vec<u8>, Vec<u8>, String) = item.call("GetSecret", &(&session,))?;
                out.extend(String::from_utf8(value).ok());
            }
        }
        Ok(out)
    }

    fn kwallet(bus: &zbus::blocking::Connection) -> zbus::Result<Vec<String>> {
        let mut out = Vec::new();
        for (name, path) in [("org.kde.kwalletd6", "/modules/kwalletd6"), ("org.kde.kwalletd5", "/modules/kwalletd5")] {
            let Ok(w) = zbus::blocking::Proxy::new(bus, name, path, "org.kde.KWallet") else { continue };
            let Ok(wallet) = w.call::<_, _, String>("networkWallet", &()) else { continue };
            let handle: i32 = w.call("open", &(wallet, 0i64, "Adam"))?;
            for app in ["Adam", "adam", "Chromium"] {
                let folder = format!("{app} Keys");
                let entry = format!("{app} Safe Storage");
                let p: String = w.call("readPassword", &(handle, folder, entry, "Adam"))?;
                if !p.is_empty() {
                    out.push(p);
                }
            }
            break;
        }
        Ok(out)
    }
}

/// Chromium's `os_crypt` on Windows: AES-256-GCM under a key that `Local State` keeps sealed with DPAPI.
#[cfg(windows)]
mod safe_storage {
    use std::path::Path;

    use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
    use serde_json::{Map, Value};
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    type Parse<'a> = dyn Fn(&[u8]) -> Option<Map<String, Value>> + 'a;

    pub fn open(raw: &[u8], dir: &Path, parse: &Parse) -> Option<Map<String, Value>> {
        let data = raw.strip_prefix(b"v10")?;
        let state: Value = serde_json::from_slice(&std::fs::read(dir.join("electron-session").join("Local State")).ok()?).ok()?;
        let sealed = base64(state["os_crypt"]["encrypted_key"].as_str()?)?;
        let key = unseal(sealed.strip_prefix(b"DPAPI")?)?;
        let (nonce, body) = data.split_at_checked(12)?;
        let plain = Aes256Gcm::new_from_slice(&key).ok()?.decrypt(nonce.into(), body).ok()?;
        parse(&plain)
    }

    fn unseal(sealed: &[u8]) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: u32::try_from(sealed.len()).ok()?, pbData: sealed.as_ptr().cast_mut() };
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: the input outlives the call; the output is allocated by the system, copied and freed here.
        unsafe {
            CryptUnprotectData(&input, None, None, None, None, 0, &mut out).ok()?;
            let plain = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(out.pbData.cast())));
            Some(plain)
        }
    }

    fn base64(text: &str) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let (mut bits, mut n) = (0u32, 0);
        for c in text.bytes().filter(|c| *c != b'=') {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = (bits << 6) | u32::from(v);
            n += 6;
            if n >= 8 {
                n -= 8;
                out.push((bits >> n) as u8);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn get<'a>(v: &'a [(String, Value)], k: &str) -> Option<&'a Value> {
        v.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }

    #[test]
    fn the_plain_choices_are_carried_over() {
        let v = from_prefs(&json!({
            "reduceMotion": true, "linkSchemes": ["itms", "bogus"], "persistLimitMB": 2048, "themeNavBgAlpha": 0.4,
            "telemetry": { "consent": { "decision": "granted", "version": 2, "level": "minimal" }, "lastPing": 5000 }
        }));
        assert_eq!(get(&v, "appearance"), Some(&json!("system")), "Electron followed the system by default");
        assert_eq!(get(&v, "reduce_motion"), Some(&json!(true)));
        assert_eq!(get(&v, "link_itms"), Some(&json!(true)));
        assert_eq!(get(&v, "link_bogus"), None);
        assert_eq!(get(&v, "cache_limit_mb"), Some(&json!(2048)));
        assert_eq!(get(&v, "sidebar_alpha"), Some(&json!(0.4)));
        assert_eq!(get(&v, "telemetry_level"), Some(&json!("minimal")));
        assert_eq!(get(&v, "telemetry_consent_version"), Some(&json!("2")));
        assert_eq!(get(&v, "telemetry_last_ping"), Some(&json!(5)));
        let no = from_prefs(&json!({ "telemetry": { "consent": { "decision": "denied", "version": 2 } } }));
        assert_eq!(get(&no, "telemetry_level"), Some(&json!("off")), "a no stays a no");
    }

    #[test]
    fn switches_keep_what_the_earlier_app_did_and_accounts_stay_signed_in() {
        let v = from_store(json!({ "discordEnabled": "true", "resumeEnabled": "false", "lastfm_sk": "k",
            "lastfm_user": "u", "drm_password": "secret",
            "hotkeyBindings": "{\"playPause\":\"k\",\"love\":\"l\",\"volUp\":\"ArrowRight\"}" }).as_object().unwrap());
        assert_eq!(get(&v, "discord"), Some(&json!(true)));
        assert_eq!(get(&v, "resume"), Some(&json!(false)));
        assert_eq!(get(&v, "history"), Some(&json!(true)), "on unless it was switched off");
        assert_eq!(get(&v, "lastfm_sk"), Some(&json!("k")));
        assert_eq!(get(&v, "lastfm_on"), Some(&json!(true)));
        assert_eq!(get(&v, "hotkey_playPause"), Some(&json!("k")));
        assert_eq!(get(&v, "hotkey_volUp"), Some(&json!("right")));
        assert_eq!(get(&v, "hotkey_love"), None, "an untouched key takes this app's default");
        assert!(!v.iter().any(|(_, x)| x == "secret"), "the password is not copied");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_store_with_the_built_in_key_is_opened() {
        use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
        // PBKDF2-HMAC-SHA1("peanuts", "saltysalt", 1 round, 16 bytes), the value every Chromium build derives.
        assert_eq!(safe_storage::key("peanuts"),
            [0xfd, 0x62, 0x1f, 0xe5, 0xa2, 0xb4, 0x02, 0x53, 0x9d, 0xfa, 0x14, 0x7c, 0xa9, 0x27, 0x27, 0x78]);
        let body = cbc::Encryptor::<aes::Aes128>::new(&safe_storage::key("peanuts").into(), &[b' '; 16].into())
            .encrypt_padded_vec_mut::<Pkcs7>(br#"{"lb_token":"t"}"#);
        let raw = [b"v10".as_slice(), &body].concat();
        let old = open_store(&raw, Path::new("/nowhere")).expect("opened");
        assert_eq!(old["lb_token"], json!("t"));
        assert!(open_store(b"v10not a cipher text", Path::new("/nowhere")).is_none());
    }
}

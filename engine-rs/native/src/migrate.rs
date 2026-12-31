//! Upgrading from the Electron app: its saved choices are carried into this app's on the first start, so that the user
//! finds everything as they left it. The lossless sign-in needs nothing: both apps keep it in `<config>/adam/drm`.
//! The web player's sign-in is read from that app's cookies, so someone who only ever used that stays signed in (AAC).
//!
//! The Electron app kept two files in that config folder: `electron-prefs.json` (plain JSON) and `adam-store.enc`
//! (encrypted by Electron's `safeStorage`: a key in the desktop keyring or a fixed one on Linux, DPAPI on Windows).
//! Neither file is changed. A choice already made in this app is never overwritten.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value};

/// Set once each file has been read. A store that cannot be opened (a locked keyring) is tried again next start.
const PREFS_DONE: &str = "imported_electron_prefs";
const STORE_DONE: &str = "imported_electron_store";
/// Also set by a sign-out, so that the earlier app's cookies cannot sign the user back in.
pub const WEB_DONE: &str = "imported_electron_web_session";

/// Runs the import, waiting at most `wait` for it: a keyring may put up a question of its own, and the window must not
/// wait on the answer. Left running, the import still applies what it finds once it gets one.
pub fn run_without_holding_up(wait: Duration) {
    if !within(wait, run) {
        log::warn!("still importing the earlier app's settings (a keyring may be waiting for an answer); opening without them");
    }
}

/// Runs `job` on its own thread; false when it had not finished after `wait`.
fn within(wait: Duration, job: impl FnOnce() + Send + 'static) -> bool {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        job();
        let _ = done.send(());
    });
    finished.recv_timeout(wait).is_ok()
}

fn run() {
    let dir = bad_apple_appdir::config();
    // The plain file first: it needs no keyring, so it is in place before the window even when the rest is waiting.
    if !crate::prefs::get_bool(PREFS_DONE, false) {
        let file = dir.join("electron-prefs.json");
        if let Some(old) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            apply(from_prefs(&old));
            crate::prefs::set(PREFS_DONE, true.into());
        }
    }
    if !crate::prefs::get_bool(WEB_DONE, false) {
        match web_session(&dir.join("electron-session")) {
            Web::Found(token, storefront) => {
                // A lossless session, where there is one, is the better sign-in and stays the only one.
                // Looked at again after the keyring: the user may have signed in, or out, while it was asking.
                if !crate::load::signed_in() && !crate::prefs::get_bool(WEB_DONE, false) {
                    if let Err(e) = crate::load::save_web_session(&token, &storefront) {
                        log::warn!("the earlier app's sign-in was not saved: {e}");
                    }
                }
                crate::prefs::set(WEB_DONE, true.into());
            }
            Web::SignedOut => crate::prefs::set(WEB_DONE, true.into()),
            Web::Unreadable => log::warn!("the earlier app's sign-in could not be read; trying again next start"),
            Web::NoApp => {}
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

/// What the Electron app's web player left behind.
#[derive(Debug, PartialEq)]
enum Web {
    /// No cookie store: the earlier app was never here.
    NoApp,
    SignedOut,
    /// Locked, damaged, or sealed with a key that is not to hand (a locked keyring).
    Unreadable,
    /// The music user token and the storefront's country code (empty when the player did not say).
    Found(String, String),
}

/// The token Apple's web player keeps in a cookie, from Chromium's cookie store under `session` (Electron's
/// `sessionData`, partition `persist:apple-music`). The store is only read.
fn web_session(session: &Path) -> Web {
    let part = session.join("Partitions").join("apple-music");
    let Some(file) = [part.join("Network").join("Cookies"), part.join("Cookies")].into_iter().find(|f| f.is_file()) else {
        return Web::NoApp;
    };
    let rows = (|| -> rusqlite::Result<Vec<(String, String, String, Vec<u8>)>> {
        let db = rusqlite::Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut q = db.prepare(
            "SELECT host_key, name, value, encrypted_value FROM cookies \
             WHERE name IN ('media-user-token', 'itua') AND (host_key LIKE '%.apple.com' OR host_key = 'apple.com')")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect()
    })();
    let Ok(rows) = rows else { return Web::Unreadable };
    let (mut token, mut storefront, mut sealed) = (None, String::new(), false);
    for (host, name, plain, secret) in rows {
        let value = if secret.is_empty() {
            Some(plain)
        } else {
            safe_storage::open(&secret, session, &|b: &[u8]| cookie_value(b, &host))
        };
        match (name.as_str(), value) {
            ("media-user-token", Some(v)) => token = Some(percent_decoded(&v)).filter(|t| is_token(t)),
            ("media-user-token", None) => sealed = true,
            ("itua", Some(v)) if v.len() == 2 && v.bytes().all(|b| b.is_ascii_alphabetic()) => {
                storefront = v.to_ascii_lowercase();
            }
            _ => {}
        }
    }
    match token {
        Some(t) => Web::Found(t, storefront),
        None if sealed => Web::Unreadable,
        None => Web::SignedOut,
    }
}

/// A decrypted cookie: newer Chromium puts the host's hash in front. Anything that is not printable text was opened
/// with the wrong key.
fn cookie_value(plain: &[u8], host: &str) -> Option<String> {
    use sha2::Digest;
    let value = plain.strip_prefix(sha2::Sha256::digest(host.as_bytes()).as_slice()).unwrap_or(plain);
    value.iter().all(|b| b.is_ascii_graphic()).then(|| String::from_utf8_lossy(value).into_owned())
}

pub(crate) fn percent_decoded(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let hex = tail.get(..2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) if b == b'%' => {
                out.push(v);
                rest = &tail[2..];
            }
            _ => {
                out.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Base64-like text only: it goes into request headers.
pub(crate) fn is_token(t: &str) -> bool {
    (16..=4096).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=._-".contains(&b))
}

/// The store's contents: plain JSON where Electron had no encryption, otherwise opened with the key it used.
fn open_store(raw: &[u8], dir: &Path) -> Option<Map<String, Value>> {
    let parse = |b: &[u8]| serde_json::from_slice::<Map<String, Value>>(b).ok();
    parse(raw).or_else(|| safe_storage::open(raw, &dir.join("electron-session"), &parse))
}

/// Chromium's `os_crypt`, which `safeStorage` is.
#[cfg(not(windows))]
mod safe_storage {
    use std::path::Path;
    use std::sync::OnceLock;

    use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};
    use sha1::{Digest, Sha1};

    type Parse<'a, T> = dyn Fn(&[u8]) -> Option<T> + 'a;

    /// `v10` uses a password built into Chromium, `v11` one kept in the desktop keyring.
    pub fn open<T>(raw: &[u8], _dir: &Path, parse: &Parse<T>) -> Option<T> {
        let (tag, data) = raw.split_at_checked(3)?;
        let with = |passwords: &[String]| passwords.iter().find_map(|p| parse(&decrypt(data, p)?));
        match tag {
            b"v10" => with(&["peanuts".to_owned()]),
            // KWallet only when nothing from the Secret Service opens it: asking there can put up a dialog.
            b"v11" => with(from_secret_service()).or_else(|| with(from_kwallet())),
            _ => None,
        }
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

    /// The passwords Electron may have stored for this app. Each store is asked once a run, so a cancelled question
    /// is not put again for the next value.
    fn from_secret_service() -> &'static [String] {
        static FOUND: OnceLock<Vec<String>> = OnceLock::new();
        FOUND.get_or_init(|| {
            log::info!("asking the keyring for the earlier app's key");
            let Ok(bus) = zbus::blocking::Connection::session() else { return Vec::new() };
            secret_service(&bus).unwrap_or_default()
        })
    }

    fn from_kwallet() -> &'static [String] {
        static FOUND: OnceLock<Vec<String>> = OnceLock::new();
        FOUND.get_or_init(|| {
            let Ok(bus) = zbus::blocking::Connection::session() else { return Vec::new() };
            let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
            let wallets = wallets(&desktop, |name| running(&bus, name));
            if wallets.is_empty() {
                return Vec::new();
            }
            log::info!("asking KWallet for the earlier app's key");
            kwallet(&bus, &wallets).unwrap_or_default()
        })
    }

    const WALLETS: [(&str, &str); 2] =
        [("org.kde.kwalletd6", "/modules/kwalletd6"), ("org.kde.kwalletd5", "/modules/kwalletd5")];

    /// The wallets worth asking: on KDE either may be started; elsewhere only one that is already running, as starting
    /// it opens its set-up wizard.
    pub(super) fn wallets(desktop: &str, running: impl Fn(&str) -> bool) -> Vec<(&'static str, &'static str)> {
        let kde = desktop.split(':').any(|d| d.eq_ignore_ascii_case("kde"));
        WALLETS.into_iter().filter(|(name, _)| kde || running(name)).collect()
    }

    fn running(bus: &zbus::blocking::Connection, name: &str) -> bool {
        bus.call_method(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", Some("org.freedesktop.DBus"),
            "NameHasOwner", &(name,))
            .and_then(|r| r.body().deserialize::<bool>())
            .unwrap_or(false)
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

    fn kwallet(bus: &zbus::blocking::Connection, wallets: &[(&str, &str)]) -> zbus::Result<Vec<String>> {
        let mut out = Vec::new();
        for &(name, path) in wallets {
            let Ok(w) = zbus::blocking::Proxy::new(bus, name, path, "org.kde.KWallet") else { continue };
            let Ok(wallet) = w.call::<_, _, String>("networkWallet", &()) else { continue };
            let handle: i32 = w.call("open", &(wallet, 0i64, "Adam"))?;
            // Cancelled or refused: that is the answer.
            if handle < 0 {
                break;
            }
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
    use serde_json::Value;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    type Parse<'a, T> = dyn Fn(&[u8]) -> Option<T> + 'a;

    /// `session` is Electron's `sessionData`, where `Local State` lives.
    pub fn open<T>(raw: &[u8], session: &Path, parse: &Parse<T>) -> Option<T> {
        let data = raw.strip_prefix(b"v10")?;
        let state: Value = serde_json::from_slice(&std::fs::read(session.join("Local State")).ok()?).ok()?;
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

    #[cfg(not(windows))]
    #[test]
    fn kwallet_is_not_started_outside_kde() {
        fn names(v: Vec<(&'static str, &str)>) -> Vec<&'static str> {
            v.into_iter().map(|w| w.0).collect()
        }
        assert!(safe_storage::wallets("ubuntu:GNOME", |_| false).is_empty());
        assert_eq!(names(safe_storage::wallets("GNOME", |n| n.ends_with('5'))), ["org.kde.kwalletd5"]);
        assert_eq!(safe_storage::wallets("KDE", |_| false).len(), 2);
    }

    #[test]
    fn an_import_that_waits_on_a_question_does_not_hold_the_window() {
        let (answer, asked) = std::sync::mpsc::channel::<()>();
        let (done, finished) = std::sync::mpsc::channel();
        let held = move || {
            let _ = asked.recv();
            let _ = done.send(());
        };
        assert!(!within(Duration::from_millis(20), held));
        answer.send(()).unwrap();
        finished.recv_timeout(Duration::from_secs(5)).expect("it carries on and finishes");
        assert!(within(Duration::from_secs(5), || {}));
    }

    #[test]
    fn a_cookie_is_read_with_and_without_the_host_hash() {
        use sha2::Digest;
        let hashed = [sha2::Sha256::digest(b".music.apple.com").as_slice(), b"abc%3D"].concat();
        assert_eq!(cookie_value(&hashed, ".music.apple.com").as_deref(), Some("abc%3D"));
        assert_eq!(cookie_value(b"plain", ".music.apple.com").as_deref(), Some("plain"));
        assert_eq!(cookie_value(&[0, 1, 2], ".music.apple.com"), None, "a wrong key gives noise");
        assert_eq!(percent_decoded("a%2Bb%2Fc%3D%"), "a+b/c=%");
        assert!(is_token("Ag+/abcDEF0123456789=="));
        assert!(!is_token("short") && !is_token("abcdefghijklmnop\"\r\n"));
    }

    #[test]
    fn the_web_sign_in_is_found_in_the_cookie_store() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(web_session(dir.path()), Web::NoApp);
        let part = dir.path().join("Partitions/apple-music");
        std::fs::create_dir_all(&part).unwrap();
        let db = rusqlite::Connection::open(part.join("Cookies")).unwrap();
        db.execute_batch("CREATE TABLE cookies (host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB)").unwrap();
        assert_eq!(web_session(dir.path()), Web::SignedOut);
        let add = |host: &str, name: &str, value: &str| {
            db.execute("INSERT INTO cookies VALUES (?1, ?2, ?3, x'')", [host, name, value]).unwrap();
        };
        add(".evilapple.com", "media-user-token", "not-from-apple-0123456789");
        assert_eq!(web_session(dir.path()), Web::SignedOut);
        add(".music.apple.com", "media-user-token", "made-up-token-0123456789%3D");
        add(".apple.com", "itua", "IN");
        assert_eq!(web_session(dir.path()), Web::Found("made-up-token-0123456789=".into(), "in".into()));
    }

}

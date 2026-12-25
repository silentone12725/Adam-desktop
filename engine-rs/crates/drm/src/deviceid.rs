//! `deviceid.go`: the device string the FairPlay session presents to Apple.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

/// The wrapper's default 9-field device string up to its last field, the Android ID. The locale and language
/// (en-US twice) are part of it and are what Apple's library answers in; `classify_sign_in_error` matches that
/// English text, so changing the locale here means changing it too.
pub const DEVICE_INFO_PREFIX: &str = "Music/4.9/Android/10/Samsung S9/7663313/en-US/en-US/";
pub const LEGACY_ANDROID_ID: &str = "dc28071e981c439e";
pub const DEVICE_ID_FILE: &str = "device-id";
/// Holds the device profile this install presents (a preset name or a model text); `Forget This Device` keeps it.
pub const DEVICE_PROFILE_FILE: &str = "device-profile";
pub const DEVICE_PROFILE_ENV: &str = "ADAM_DEVICE_PROFILE";
const DEFAULT_DEVICE_MODEL: &str = "Samsung S9";
pub(crate) const DEFAULT_ANDROID_RELEASE: &str = "10";

struct Profile {
    release: String,
    model: String,
}

/// Named shortcuts for another identity, should Apple stop accepting the current one. Only the default has been
/// used with Apple; every other profile is untested. A model never contains `/`, the field separator.
pub(crate) const PRESETS: &[(&str, &str, &str)] = &[
    ("samsung-s9", "10", DEFAULT_DEVICE_MODEL),
    ("pixel-8", "14", "Google Pixel 8"),
    ("oneplus-11", "14", "OnePlus CPH2449"),
    ("moto-edge-40", "14", "motorola edge 40"),
    ("xiaomi-13", "13", "Xiaomi 2211133G"),
    ("nothing-2", "13", "Nothing A065"),
];

/// `^[A-Za-z0-9][A-Za-z0-9 ._-]{0,39}$`: what an Android `Build.MODEL` looks like, with no field separator.
pub(crate) fn model_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let ok = |c: u8, first: bool| c.is_ascii_alphanumeric() || (!first && matches!(c, b' ' | b'.' | b'_' | b'-'));
    !b.is_empty() && b.len() <= 40 && b.iter().enumerate().all(|(i, &c)| ok(c, i == 0))
}

/// Go's `strings.TrimSpace`.
pub(crate) fn trim_space(s: &str) -> &str {
    s.trim_matches(char::is_whitespace)
}

/// The raw profile setting: `env` (the value of `ADAM_DEVICE_PROFILE`) when it is not blank, else `base_dir/device-profile`.
/// The second value says the setting came from the environment.
pub fn device_profile_value(base_dir: &Path, env: &str) -> (String, bool) {
    let v = trim_space(env);
    if !v.is_empty() {
        return (v.to_string(), true);
    }
    match fs::read(base_dir.join(DEVICE_PROFILE_FILE)) {
        Ok(b) => (trim_space(&String::from_utf8_lossy(&b)).to_string(), false),
        Err(_) => (String::new(), false),
    }
}

/// The profile: the environment, else the file, else the default. The value is a preset name or a model text (which
/// keeps the default Android release); anything else falls back to the default.
fn device_profile_of(base_dir: &Path, env: &str) -> Profile {
    let (v, _) = device_profile_value(base_dir, env);
    if let Some((_, release, model)) = PRESETS.iter().find(|(name, ..)| *name == v.to_lowercase()) {
        return Profile {
            release: release.to_string(),
            model: model.to_string(),
        };
    }
    if model_ok(&v) {
        return Profile {
            release: DEFAULT_ANDROID_RELEASE.into(),
            model: v,
        };
    }
    Profile {
        release: DEFAULT_ANDROID_RELEASE.into(),
        model: DEFAULT_DEVICE_MODEL.into(),
    }
}

pub(crate) fn android_id_ok(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// The device string for the FairPlay session. `env` is `ADAM_DEVICE_PROFILE`; callers pass
/// `std::env::var(DEVICE_PROFILE_ENV).unwrap_or_default()`.
///
/// The Android ID is generated once (64 random bits, like a real Android ID) and kept in `base_dir/device-id`. Apple
/// ties a saved login to the ID it was created with, so an install that already has a working session keeps the old
/// shared ID instead of being signed out by the upgrade. A plain sign-out keeps the file; only "Forget This Device"
/// removes it, and the next call then generates a new ID.
pub fn device_info(base_dir: &Path, env: &str) -> io::Result<String> {
    let id = android_id(base_dir)?;
    let p = device_profile_of(base_dir, env);
    if p.release == DEFAULT_ANDROID_RELEASE && p.model == DEFAULT_DEVICE_MODEL {
        return Ok(format!("{DEVICE_INFO_PREFIX}{id}"));
    }
    Ok(format!(
        "Music/4.9/Android/{}/{}/7663313/en-US/en-US/{id}",
        p.release, p.model
    ))
}

pub(crate) fn android_id(base_dir: &Path) -> io::Result<String> {
    let path = base_dir.join(DEVICE_ID_FILE);
    if let Ok(b) = fs::read(&path) {
        let id = trim_space(&String::from_utf8_lossy(&b)).to_string();
        if android_id_ok(&id) {
            return Ok(id);
        }
    }
    let id = if base_dir.join("session-ready").exists() {
        LEGACY_ANDROID_ID.to_string()
    } else {
        let mut b = [0u8; 8];
        getrandom::fill(&mut b).map_err(|e| io::Error::other(e.to_string()))?;
        b.iter().map(|x| format!("{x:02x}")).collect()
    };
    create_private_dirs(base_dir)?;
    // Publish with a hard link, which fails when another caller got there first; then both use that caller's ID
    // instead of a later rename silently replacing it and leaving this session on an ID the file no longer holds.
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!("{DEVICE_ID_FILE}.tmp-"))
        .tempfile_in(base_dir)?;
    tmp.write_all(format!("{id}\n").as_bytes())?;
    tmp.as_file().sync_all().ok();
    match fs::hard_link(tmp.path(), &path) {
        Ok(()) => {} // the temporary file is removed when it drops
        Err(_) => {
            if let Ok(b) = fs::read(&path) {
                let existing = trim_space(&String::from_utf8_lossy(&b)).to_string();
                if android_id_ok(&existing) {
                    return Ok(existing);
                }
            }
            // No hard links here (or the file is unusable): fall back to replacing it.
            tmp.persist(&path).map_err(|e| e.error)?;
        }
    }
    Ok(id)
}

/// `os.MkdirAll(dir, 0o700)`.
fn create_private_dirs(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

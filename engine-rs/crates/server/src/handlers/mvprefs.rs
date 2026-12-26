//! `mvcache.go`: the MV cache's user preferences (on/off and capacity), kept in `<cache>/engine/mv-prefs.json`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, Once};

use bad_apple_streams::aacstream::cache::{
    DEFAULT_MV_CACHE_MAX_BYTES, clear_mv_cache, expire_mv_cache, mv_cache_enabled, mv_cache_max_bytes,
    mv_cache_total_bytes, set_mv_cache_max_bytes,
};
use serde::{Deserialize, Serialize};

/// The last user-requested capacity, re-applied when the cache is enabled again after a disable.
static PREF_MAX_BYTES: AtomicI64 = AtomicI64::new(0);
/// Videos not replayed for this many days are dropped at the next start (0: never).
static PREF_TTL_DAYS: AtomicI64 = AtomicI64::new(0);
static SAVE_LOCK: Mutex<()> = Mutex::new(());
static INIT: Once = Once::new();

fn is_zero(n: &i64) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize)]
struct Prefs {
    #[serde(default)]
    enabled: bool,
    #[serde(default, rename = "maxBytes")]
    max_bytes: i64,
    #[serde(default, rename = "ttlDays", skip_serializing_if = "is_zero")]
    ttl_days: i64,
}

fn prefs_path() -> PathBuf {
    bad_apple_appdir::cache().join("engine").join("mv-prefs.json")
}

fn load() {
    load_from(&prefs_path());
}

/// `loadMVPrefs`: a missing or corrupt file keeps the current settings.
fn load_from(path: &std::path::Path) {
    let Ok(data) = std::fs::read(path) else { return };
    let Ok(p) = serde_json::from_slice::<Prefs>(&data) else {
        return;
    };
    if p.max_bytes > 0 {
        PREF_MAX_BYTES.store(p.max_bytes, Ordering::SeqCst);
    }
    if !p.enabled {
        set_mv_cache_max_bytes(0);
    } else if p.max_bytes > 0 {
        set_mv_cache_max_bytes(p.max_bytes);
    }
    PREF_TTL_DAYS.store(p.ttl_days.max(0), Ordering::SeqCst);
    expire_mv_cache(p.ttl_days);
}

/// Applies the saved preferences, once.
fn init() {
    INIT.call_once(|| {
        PREF_MAX_BYTES.store(DEFAULT_MV_CACHE_MAX_BYTES, Ordering::SeqCst);
        load();
    });
}

fn save() {
    init();
    save_to(&prefs_path());
}

/// `saveMVPrefs`: through a temp file, so a crash mid-write cannot leave half a file that the next start discards.
fn save_to(path: &std::path::Path) {
    let _g = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = Prefs {
        enabled: mv_cache_enabled(),
        max_bytes: PREF_MAX_BYTES.load(Ordering::SeqCst),
        ttl_days: PREF_TTL_DAYS.load(Ordering::SeqCst),
    };
    let Ok(data) = serde_json::to_vec(&p) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if write_private(&tmp, &data).is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    f.write_all(data)?;
    f.sync_all() // before the rename: a power cut must not leave a renamed file whose data never reached the disk
}

/// Serialises the tests that touch the process-wide MV cache settings.
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

/// `MVCacheGetInfo`: (enabled, max bytes, size bytes, quality label).
pub fn get_info() -> (bool, i64, i64, String) {
    init();
    (
        mv_cache_enabled(),
        mv_cache_max_bytes(),
        mv_cache_total_bytes(),
        bad_apple_core::mvlabel::get(),
    )
}

pub fn ttl_days() -> i64 {
    init();
    PREF_TTL_DAYS.load(Ordering::SeqCst)
}

/// Sets the expiry, drops what it already covers, and persists.
pub fn set_ttl_days(days: i64) {
    init();
    PREF_TTL_DAYS.store(days.max(0), Ordering::SeqCst);
    expire_mv_cache(days);
    save();
}

pub fn clear() -> std::io::Result<()> {
    clear_mv_cache()
}

/// `MVCacheSetEnabled`.
pub fn set_enabled(enabled: bool) {
    init();
    set_mv_cache_max_bytes(if enabled {
        PREF_MAX_BYTES.load(Ordering::SeqCst)
    } else {
        0
    });
    save();
}

/// `MVCacheSetMaxBytes`: sets the capacity (enabling the cache) and persists.
pub fn set_max_bytes(n: i64) {
    init();
    if n > 0 {
        PREF_MAX_BYTES.store(n, Ordering::SeqCst);
    }
    set_mv_cache_max_bytes(n);
    save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_through_their_file() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        init();
        let (enabled, max) = (mv_cache_enabled(), mv_cache_max_bytes());
        let pref = PREF_MAX_BYTES.load(Ordering::SeqCst);
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("engine").join("mv-prefs.json");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

        std::fs::write(&path, br#"{"enabled":true,"maxBytes":7777}"#).expect("write");
        load_from(&path);
        assert_eq!(
            (mv_cache_max_bytes(), PREF_MAX_BYTES.load(Ordering::SeqCst)),
            (7777, 7777)
        );

        // Disabled: the size is remembered but the cache is off.
        std::fs::write(&path, br#"{"enabled":false,"maxBytes":8888}"#).expect("write");
        load_from(&path);
        assert!(!mv_cache_enabled());
        assert_eq!(PREF_MAX_BYTES.load(Ordering::SeqCst), 8888);

        // A corrupt file keeps the current settings.
        std::fs::write(&path, b"{not json").expect("write");
        load_from(&path);
        assert_eq!(PREF_MAX_BYTES.load(Ordering::SeqCst), 8888);

        save_to(&path);
        let p: Prefs = serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
        assert!(!p.enabled && p.max_bytes == 8888);
        assert!(
            !path.with_extension("json.tmp").exists(),
            "the temp file from the atomic write was left behind"
        );
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).expect("meta").permissions()) & 0o777,
            0o600
        );

        set_mv_cache_max_bytes(if enabled { max } else { 0 });
        PREF_MAX_BYTES.store(pref, Ordering::SeqCst);
    }
}

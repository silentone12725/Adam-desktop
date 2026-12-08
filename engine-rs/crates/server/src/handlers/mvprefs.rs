//! `mvcache.go`: the MV cache's user preferences (on/off and capacity), kept in `<cache>/engine/mv-prefs.json`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, Once};

use bad_apple_streams::aacstream::cache::{
    DEFAULT_MV_CACHE_MAX_BYTES, clear_mv_cache, mv_cache_enabled, mv_cache_max_bytes, mv_cache_total_bytes,
    set_mv_cache_max_bytes,
};
use serde::{Deserialize, Serialize};

/// The last user-requested capacity, re-applied when the cache is enabled again after a disable.
static PREF_MAX_BYTES: AtomicI64 = AtomicI64::new(0);
static SAVE_LOCK: Mutex<()> = Mutex::new(());
static INIT: Once = Once::new();

#[derive(Serialize, Deserialize)]
struct Prefs {
    #[serde(default)]
    enabled: bool,
    #[serde(default, rename = "maxBytes")]
    max_bytes: i64,
}

fn prefs_path() -> PathBuf {
    bad_apple_appdir::cache().join("engine").join("mv-prefs.json")
}

fn load() {
    let Ok(data) = std::fs::read(prefs_path()) else { return };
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
    let _g = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = Prefs {
        enabled: mv_cache_enabled(),
        max_bytes: PREF_MAX_BYTES.load(Ordering::SeqCst),
    };
    let Ok(data) = serde_json::to_vec(&p) else { return };
    let path = prefs_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if std::fs::write(&tmp, data).is_err() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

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

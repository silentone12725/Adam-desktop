//! The app's own saved choices (`~/.config/adam-native/prefs.json`): a flat map of names to JSON values, read once
//! and written on every change. Tests keep them in memory only, so they never touch the real file.

use std::collections::HashMap;
use std::sync::Mutex;
#[cfg(not(test))]
use std::sync::OnceLock;

use serde_json::Value;

fn file() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("prefs.json")
}

/// The folder the saved choices live in.
pub fn config_dir() -> std::path::PathBuf {
    file().parent().map(std::path::Path::to_path_buf).unwrap_or_default()
}

/// Tests that change prefs other tests read take this first, so they take turns.
#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(not(test))]
fn map() -> &'static Mutex<HashMap<String, Value>> {
    static M: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    M.get_or_init(|| {
        let loaded = std::fs::read_to_string(file())
            .ok()
            .and_then(|t| serde_json::from_str::<HashMap<String, Value>>(&t).ok());
        Mutex::new(loaded.unwrap_or_default())
    })
}

/// Each test thread has its own choices, so tests running side by side cannot change each other's.
#[cfg(test)]
fn map() -> &'static Mutex<HashMap<String, Value>> {
    thread_local! {
        static M: &'static Mutex<HashMap<String, Value>> = Box::leak(Box::default());
    }
    M.with(|m| *m)
}

pub fn get(key: &str) -> Option<Value> {
    map().lock().ok().and_then(|m| m.get(key).cloned())
}

pub fn get_bool(key: &str, default: bool) -> bool {
    map().lock().ok().and_then(|m| m.get(key)?.as_bool()).unwrap_or(default)
}

pub fn get_f64(key: &str) -> Option<f64> {
    map().lock().ok().and_then(|m| m.get(key)?.as_f64())
}

pub fn get_i64(key: &str, default: i64) -> i64 {
    map().lock().ok().and_then(|m| m.get(key)?.as_i64()).unwrap_or(default)
}

pub fn get_str(key: &str) -> Option<String> {
    map()
        .lock()
        .ok()
        .and_then(|m| m.get(key)?.as_str().map(str::to_owned))
        .filter(|s| !s.is_empty())
}

pub fn remove(key: &str) {
    let removed = map().lock().ok().is_some_and(|mut m| m.remove(key).is_some());
    if removed {
        save();
    }
}

fn save() {
    if cfg!(test) {
        return;
    }
    let Ok(m) = map().lock() else { return };
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(t) = serde_json::to_string_pretty(&*m) {
        // It holds session keys and tokens: for this user only, and never half-written.
        if let Err(e) = crate::load::write_private(&f, t.as_bytes()) {
            log::warn!("settings not saved: {e}");
        }
    }
}

pub fn set(key: &str, v: Value) {
    if let Ok(mut m) = map().lock() {
        m.insert(key.to_owned(), v);
    }
    save();
}

/// Every saved choice, for the settings backup.
pub fn all() -> serde_json::Map<String, Value> {
    map().lock().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
}

/// Forgets every saved choice (Reset all settings).
pub fn clear() {
    let Ok(mut m) = map().lock() else { return };
    m.clear();
    if !cfg!(test) {
        let _ = std::fs::remove_file(file());
    }
}

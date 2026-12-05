//! Port of `drm/drm_linux.c`, the flat shim `adamplay_backend.go` called through cgo for the session lifecycle and the
//! account read. Only these three functions are ported; FairPlay stays in the bound C library (`hybris_*`), and the
//! three stub symbols (`drm_get_hls_url`, `drm_get_progressive_url`, `drm_decrypt_itun`) are not bound at all.
//!
//! What is deliberately the same as the C code, checked against it by `tests::shim_agrees_with_the_c_library`:
//!  * `init` reports `RUNNING` to the state callback once, synchronously, before it returns, with the shim's lock held,
//!    so `shutdown` can never complete while a callback is in flight;
//!  * the token files are read only when `1..=65536` bytes long, trailing `\n`, `\r` and spaces are stripped, and the
//!    value ends at the first NUL (a C string);
//!  * a missing or empty `MUSIC_TOKEN` is no account at all; a missing `STOREFRONT_ID` is an empty storefront;
//!  * the developer token is always empty here (the engine fetches it separately).
//!
//! What differs on purpose: the C code cut a base directory longer than 4095 bytes short, so it silently read another
//! directory's files; this port refuses such a path at `init`. Callbacks are closures, so there is no retained user
//! pointer that has to outlive `drm_shutdown`.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::backend::AccountInfo;

/// The most the C shim kept of the base directory, including its NUL; a path that would not fit is refused.
const PATH_LIMIT: usize = 4096;
/// A credential file is a few hundred bytes; anything bigger is refused rather than read.
const MAX_FILE: u64 = 65536;

/// Receives the state name (only `RUNNING`). It must only queue the state and return: it runs under the shim's lock.
pub type StateCallback = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, PartialEq, Eq)]
pub struct PathTooLong;

impl std::fmt::Display for PathTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DRM base directory is longer than {} bytes", PATH_LIMIT - 1)
    }
}

impl std::error::Error for PathTooLong {}

#[derive(Default)]
struct Inner {
    base_dir: String,
    callback: Option<StateCallback>,
    initialized: bool,
}

/// `drm_init`, `drm_shutdown` and `drm_get_account`, as one object instead of C statics.
#[derive(Default)]
pub struct DrmShim {
    inner: Mutex<Inner>,
}

impl DrmShim {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking callback must not turn every later call into a panic.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `drm_init`: records the base directory and the callback, then reports `RUNNING`. Always succeeds for a path
    /// that fits (the C function always returned 0).
    pub fn init(&self, base_dir: &str, callback: Option<StateCallback>) -> Result<(), PathTooLong> {
        if base_dir.len() >= PATH_LIMIT {
            return Err(PathTooLong);
        }
        let mut g = self.lock();
        g.base_dir = base_dir.to_owned();
        g.callback = callback;
        g.initialized = true;
        // Under the lock, as in C: shutdown drops the callback, and the caller may free what it captured right after.
        if let Some(cb) = &g.callback {
            cb("RUNNING");
        }
        Ok(())
    }

    /// `drm_shutdown`: forgets the directory and the callback. Idempotent. After it returns no callback is running
    /// and none will start.
    pub fn shutdown(&self) {
        let mut g = self.lock();
        g.initialized = false;
        g.base_dir.clear();
        g.callback = None;
    }

    pub fn initialized(&self) -> bool {
        self.lock().initialized
    }

    /// `drm_get_account`: `None` when `MUSIC_TOKEN` is missing, empty or unusable, or the paths would not fit.
    pub fn get_account(&self) -> Option<AccountInfo> {
        let base = self.lock().base_dir.clone();
        let mt_path = format!("{base}/MUSIC_TOKEN");
        let sf_path = format!("{base}/STOREFRONT_ID");
        if mt_path.len() >= PATH_LIMIT || sf_path.len() >= PATH_LIMIT {
            return None;
        }
        let mt = read_file_trimmed(Path::new(&mt_path));
        let sf = read_file_trimmed(Path::new(&sf_path));
        let mt = mt.filter(|v| !v.is_empty())?;
        Some(AccountInfo {
            storefront_id: lossy(&sf.unwrap_or_default()),
            dev_token: String::new(),
            music_token: lossy(&mt),
        })
    }
}

/// The engine decoded the C shim's JSON with `encoding/json`, which turns invalid UTF-8 into U+FFFD.
fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `read_file_trimmed`: `None` unless the file opens and is `1..=65536` bytes; trailing `\n`, `\r` and ` ` stripped;
/// the result ends at the first NUL, as a C string would.
fn read_file_trimmed(path: &Path) -> Option<Vec<u8>> {
    let f = fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    if size == 0 || size > MAX_FILE {
        return None;
    }
    let mut buf = Vec::with_capacity(size as usize);
    // A short or failed read leaves what was read, like `fread`.
    let _ = f.take(size).read_to_end(&mut buf);
    while matches!(buf.last(), Some(b'\n' | b'\r' | b' ')) {
        buf.pop();
    }
    if let Some(nul) = buf.iter().position(|&b| b == 0) {
        buf.truncate(nul);
    }
    Some(buf)
}

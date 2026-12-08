//! `mvcache_dec.go`: the decrypted-MV disk cache (`~/.cache/adam/engine/mv-dec/*.enc`). Nothing writes it any more; its
//! size is still reported and Clear still removes what earlier versions left on disk.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

use super::cache::{create_private_dir, os_user_cache_dir};

const MV_DEC_DIR_NAME: &str = "engine/mv-dec";

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static INIT: OnceLock<()> = OnceLock::new();
static TOTAL: AtomicI64 = AtomicI64::new(0);
static CLEARING: Mutex<()> = Mutex::new(());

fn count(dir: &Path) -> i64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                stack.push(e.path());
            } else if e.file_name().to_string_lossy().ends_with(".enc") {
                total += md.len() as i64;
            }
        }
    }
    total
}

/// `mvDecDirPath`: the directory, created and its existing size counted on first use rather than at start-up.
pub fn mv_dec_dir_path() -> PathBuf {
    INIT.get_or_init(|| {
        let mut d = DIR.lock().unwrap_or_else(|e| e.into_inner());
        if d.is_none() {
            let dir = bad_apple_appdir::cache().join(MV_DEC_DIR_NAME);
            // Earlier versions kept this cache directly under the OS cache root.
            if let Some(old) = os_user_cache_dir() {
                bad_apple_appdir::move_into(&old.join(MV_DEC_DIR_NAME), &dir);
            }
            *d = Some(dir);
        }
        let dir = d.as_ref().expect("just set");
        let _ = create_private_dir(dir);
        // A clear that was cut short by a crash leaves its renamed-aside folder behind; nothing else would remove it.
        let mut stale = dir.clone().into_os_string();
        stale.push(".clearing");
        let _ = std::fs::remove_dir_all(PathBuf::from(stale));
        TOTAL.store(count(dir), Ordering::SeqCst);
    });
    DIR.lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .expect("set by init")
}

/// Points the cache somewhere else before first use (tests).
pub fn set_mv_dec_dir(dir: PathBuf) {
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(dir);
}

/// `MVDecTotalBytes`: the on-disk size of every cached encrypted track file.
pub fn mv_dec_total_bytes() -> i64 {
    mv_dec_dir_path();
    TOTAL.load(Ordering::SeqCst)
}

/// Sets the counted size (tests).
pub fn set_mv_dec_total(n: i64) {
    TOTAL.store(n, Ordering::SeqCst);
}

/// `ClearMVDecCache`: deletes every cached encrypted track file. The directory is renamed aside first so a writer that
/// still has a file open keeps working, and the old one is removed in the background.
pub fn clear_mv_dec_cache() -> io::Result<()> {
    let _g = CLEARING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = mv_dec_dir_path();
    let mut old = dir.clone().into_os_string();
    old.push(".clearing");
    let old = PathBuf::from(old);
    let _ = std::fs::remove_dir_all(&old); // a stale one from a crash
    if let Err(e) = std::fs::rename(&dir, &old)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e);
    }
    TOTAL.store(0, Ordering::SeqCst);
    create_private_dir(&dir)?;
    std::thread::spawn(move || {
        let _ = std::fs::remove_dir_all(old);
    });
    Ok(())
}

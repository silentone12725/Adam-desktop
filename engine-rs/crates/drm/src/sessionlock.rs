//! `sessionlock*.go`: an exclusive advisory lock over the session directory, held for the engine's whole life so that
//! no two engine instances ever own the single-user Apple session at once. It is a lock on a dedicated file (`flock` on
//! Unix, `LockFileEx` on Windows through the standard library), never on the SQLite database itself.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub struct SessionLock {
    file: Option<fs::File>,
    pub path: PathBuf,
}

/// `AcquireSessionLock`: an exclusive, non-blocking lock on `dir`. An empty `dir` (no session directory configured) is a
/// no-op returning `Ok(None)`. If another process holds the lock it fails without blocking, naming the holder's PID.
pub fn acquire_session_lock(dir: &Path) -> io::Result<Option<SessionLock>> {
    if dir.as_os_str().is_empty() {
        return Ok(None);
    }
    let wrap = |what: &str, e: io::Error| io::Error::new(e.kind(), format!("session lock: {what}: {e}"));
    // 0700: the session dir holds the Apple account DB and token files.
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
        .map_err(|e| wrap(&format!("mkdir {}", dir.display()), e))?;
    #[cfg(unix)]
    {
        // create leaves an existing, looser directory as it was
        let _ = fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    let path = dir.join("engine-session.lock");
    let mut o = fs::OpenOptions::new();
    o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o
        .open(&path)
        .map_err(|e| wrap(&format!("open {}", path.display()), e))?;
    // Unix: flock on the whole file. Windows: the byte range the Go engine locks, so the two never both hold it.
    #[cfg(unix)]
    let locked = match f.try_lock() {
        Ok(()) => true,
        Err(fs::TryLockError::WouldBlock) => false,
        Err(fs::TryLockError::Error(e)) => return Err(wrap(&format!("lock {}", path.display()), e)),
    };
    #[cfg(windows)]
    let locked = bad_apple_drm_sys::try_lock_far_byte(&f).map_err(|e| wrap(&format!("lock {}", path.display()), e))?;
    if !locked {
        let owner = fs::read_to_string(&path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let suffix = owner.map(|p| format!(" (held by pid {p})")).unwrap_or_default();
        return Err(io::Error::other(format!(
            "session already owned by another engine instance{suffix} ({})",
            path.display()
        )));
    }
    // Record this engine's PID, so a concurrent failure can name it.
    let _ = f.set_len(0);
    let _ = writeln!(f, "{}", std::process::id());
    Ok(Some(SessionLock { file: Some(f), path }))
}

impl SessionLock {
    /// Unlocks and closes the lock file.
    pub fn release(&mut self) -> io::Result<()> {
        match self.file.take() {
            Some(f) => {
                #[cfg(unix)]
                let _ = f.unlock();
                drop(f); // closing the handle drops a Windows lock
                Ok(())
            }
            None => Ok(()),
        }
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

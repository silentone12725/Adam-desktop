//! The unsafe edge of the DRM layer: the Windows byte-range lock, and the five `hybris_*` symbols of
//! `libdrm_client` (`docs/ffi.md`). `drm_init`, `drm_shutdown` and `drm_get_account` are ported to Rust
//! (`bad_apple_drm::shim`); the three stub symbols are not bound.
//!
//! The library is opened at run time (`libloading`), not linked: a build or a test run without Apple's libraries
//! must still work, and the engine starts without DRM when the library is absent, as a Go build without the
//! `adamplay_backend` tag does. The loaded library lives for the rest of the process, like the hybris runtime
//! inside it, which the C code never tears down.

mod hybris;
pub use hybris::{AuthHandler, DecryptError, FairplayError, HybrisLib, KeyCtx, LoadError, SetupError};

#[cfg(windows)]
pub mod winpeer;
#[cfg(windows)]
pub mod winstats;

#[cfg(windows)]
mod winlock {
    use std::fs::File;
    use std::io;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx};
    use windows_sys::Win32::System::IO::OVERLAPPED;

    /// The Go engine's session lock: `LockFileEx` on the one byte at offset 1<<32, far past the end of the file.
    /// Windows locks are mandatory, and locking byte 0 would stop other processes reading the owner pid written
    /// there. Both engines lock the same byte, so only one can own the session. `Ok(false)` means another process
    /// holds it.
    pub fn try_lock_far_byte(f: &File) -> io::Result<bool> {
        // SAFETY: the handle is valid for the call (borrowed from `f`), and `ol` outlives it.
        unsafe {
            let mut ol: OVERLAPPED = std::mem::zeroed();
            ol.Anonymous.Anonymous.OffsetHigh = 1;
            let ok = LockFileEx(
                f.as_raw_handle() as HANDLE,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut ol,
            );
            if ok != 0 {
                return Ok(true);
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_LOCK_VIOLATION | ERROR_IO_PENDING) => Ok(false),
                _ => Err(e),
            }
        }
    }
}

#[cfg(windows)]
pub use winlock::try_lock_far_byte;

#[cfg(all(test, windows))]
mod tests {
    use super::try_lock_far_byte;
    use std::io::Write;

    #[test]
    fn the_far_byte_lock_excludes_a_second_holder_but_not_readers() {
        let dir = std::env::temp_dir().join(format!("adam-drm-sys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("l");
        let open = || {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .unwrap()
        };
        let mut a = open();
        assert!(try_lock_far_byte(&a).unwrap());
        a.set_len(0).unwrap();
        writeln!(a, "123").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap().trim(),
            "123",
            "byte 0 stays readable"
        );
        let b = open();
        assert!(!try_lock_far_byte(&b).unwrap(), "a second holder is refused");
        drop(a);
        assert!(
            try_lock_far_byte(&b).unwrap(),
            "closing the first handle drops its lock"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(feature = "testkit", unix))]
pub mod testkit;

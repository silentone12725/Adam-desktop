//! `tests/fake_drm.c` built once per process and loaded as a [`HybrisLib`], with its test hooks. For tests of the
//! backend in `bad-apple-drm`, which may not use `unsafe` itself.

use std::ffi::{CStr, c_char, c_int};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use libloading::Library;

use crate::HybrisLib;

pub struct Fake {
    pub lib: &'static HybrisLib,
    raw: Library,
    _dir: tempfile::TempDir,
}

static FAKE: OnceLock<Option<Fake>> = OnceLock::new();

/// The fake library, or `None` when there is no C compiler (callers skip then).
pub fn fake() -> Option<&'static Fake> {
    FAKE.get_or_init(|| {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_drm.c");
        let dir = tempfile::tempdir().ok()?;
        let out = dir.path().join("libfake_drm.so");
        let ok = Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&out)
            .arg(&src)
            .arg("-lpthread")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("skipped: no C compiler");
            return None;
        }
        let lib = HybrisLib::load(&out).ok()?;
        // SAFETY: loading the test library we just built; a second handle on the same file shares its state.
        let raw = unsafe { Library::new(&out) }.ok()?;
        Some(Fake { lib, raw, _dir: dir })
    })
    .as_ref()
}

impl Fake {
    /// Calls a `void f(void)` hook such as `fake_reset` or `fake_bump_epoch`.
    pub fn hook(&self, name: &str) {
        // SAFETY: the fake exports these as `void f(void)`.
        unsafe { (*self.raw.get::<unsafe extern "C" fn()>(name.as_bytes()).unwrap())() }
    }

    /// Reads an `int f(void)` counter such as `fake_calls_fp`.
    pub fn int(&self, name: &str) -> i64 {
        // SAFETY: the fake exports these as `int f(void)`.
        unsafe {
            (*self
                .raw
                .get::<unsafe extern "C" fn() -> c_int>(name.as_bytes())
                .unwrap())() as i64
        }
    }

    /// Reads a `const char *f(void)` such as `fake_reply`.
    pub fn text(&self, name: &str) -> String {
        // SAFETY: the fake exports these as `const char *f(void)` returning static NUL-terminated buffers.
        unsafe {
            let p = (*self
                .raw
                .get::<unsafe extern "C" fn() -> *const c_char>(name.as_bytes())
                .unwrap())();
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }
}

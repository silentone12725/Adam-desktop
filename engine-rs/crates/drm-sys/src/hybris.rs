//! The five FairPlay symbols (`drm/drm_hybris.h`). Ownership and threading rules are in `docs/ffi.md` section 4 and 11.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex};

use libloading::Library;
use zeroize::Zeroize;

/// Answers a challenge from Apple's library (`"2fa"`: the six-digit code; `"credentials"`: `user:password`). `None`
/// answers with an empty reply. Called on a native thread of the C library while it waits, and it may block until
/// the user answers. It must not call back into this crate.
pub type AuthHandler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The user data the C library keeps. It is allocated once per library and never freed, because `auth_cb` and
/// `auth_ud` are retained until process exit (`docs/ffi.md` 4.5); only the handler inside it changes.
struct AuthCell {
    handler: Mutex<Option<AuthHandler>>,
}

#[derive(Debug)]
pub enum LoadError {
    Open(String),
    Symbol(&'static str, String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Open(e) => write!(f, "cannot load the DRM library: {e}"),
            LoadError::Symbol(n, e) => write!(f, "the DRM library has no {n}: {e}"),
        }
    }
}

impl std::error::Error for LoadError {}

/// A precondition the C library would answer with `exit(1)` or a crash; refused here before the call.
#[derive(Debug, PartialEq, Eq)]
pub enum SetupError {
    /// `<linker dir>/q.so` is missing: `libhybris-core` calls `exit(1)` without it.
    MissingLinker(String),
    MissingLib64(String),
    /// A string with an interior NUL cannot be passed to C.
    Nul(&'static str),
    /// Longer than the C buffers hold (`username` 319, `password` 249: the wrapper appends up to six code digits).
    TooLong(&'static str),
    /// A path the library cannot open: it reads paths as bytes in the system's own encoding, so a name it cannot be given
    /// exactly (a non-ASCII folder on Windows with no short name, or bytes that are not UTF-8) would open another folder.
    BadPath(&'static str),
    Failed(i32),
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetupError::MissingLinker(p) => write!(f, "the hybris linker is missing: {p}"),
            SetupError::MissingLib64(p) => write!(f, "Apple's libraries are missing: {p}"),
            SetupError::Nul(w) => write!(f, "{w} contains a NUL byte"),
            SetupError::TooLong(w) => write!(f, "{w} is too long"),
            SetupError::BadPath(w) => write!(
                f,
                "the {w} cannot be passed to the library: it holds characters it cannot open"
            ),
            SetupError::Failed(c) => write!(f, "hybris_backend_init failed with code {c}"),
        }
    }
}

impl std::error::Error for SetupError {}

/// `hybris_fairplay_init` failed. `message` is `hybris_last_error()` read on the failing thread straight after the
/// call, decoded lossily (it is a 256-byte buffer that can be cut mid-character); empty when Apple gave no reason.
#[derive(Debug, PartialEq, Eq)]
pub struct FairplayError {
    pub code: i32,
    pub message: String,
}

impl std::fmt::Display for FairplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "hybris_fairplay_init failed with code {}: {}",
            self.code, self.message
        )
    }
}

impl std::error::Error for FairplayError {}

#[derive(Debug, PartialEq, Eq)]
pub enum DecryptError {
    /// `HYBRIS_ERR_STALE_CONTEXT` (-2): a lease refresh freed the context; open the key again.
    Stale,
    /// Any other failure, with the C return code.
    Failed(i32),
    /// More than `u32::MAX` bytes.
    TooLarge,
}

/// An opaque key context owned by `libandroidappmusic.so`; never freed. It is valid only with the epoch it was
/// returned with, and only until a lease refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCtx(*mut c_void);

// SAFETY: the pointer is an opaque handle the C library synchronises itself (every call takes `g_fp_call_mutex`).
// It is never dereferenced here.
unsafe impl Send for KeyCtx {}
unsafe impl Sync for KeyCtx {}

type BackendInit = unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> c_int;
type AuthCb = unsafe extern "C" fn(*const c_char, *mut c_char, c_int, *mut c_void);
type FairplayInit = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    Option<AuthCb>,
    *mut c_void,
) -> c_int;
type LastError = unsafe extern "C" fn() -> *const c_char;
type OpenKd = unsafe extern "C" fn(*const c_char, *const c_char, *mut c_uint) -> *mut c_void;
type Decrypt = unsafe extern "C" fn(*mut c_void, c_uint, *mut u8, u32) -> c_int;
type GetHls = unsafe extern "C" fn(*const c_char) -> *mut c_char;
type RefreshTokens = unsafe extern "C" fn() -> c_int;

unsafe extern "C" {
    /// The C runtime's `free`, for the strings the library returns (`malloc`ed on its side, in the same runtime).
    fn free(p: *mut c_void);
}

/// The loaded library. Obtained as `&'static`: it is never unloaded (see the crate docs).
pub struct HybrisLib {
    _lib: Library,
    backend_init: BackendInit,
    fairplay_init: FairplayInit,
    last_error: LastError,
    open_kd: OpenKd,
    decrypt: Decrypt,
    /// `hybris_get_hls_url`. Optional: a library built before it existed still loads, and a lookup then finds nothing.
    get_hls: Option<GetHls>,
    /// `hybris_refresh_tokens`. Optional, like `get_hls`.
    refresh_tokens: Option<RefreshTokens>,
    auth: AuthCell,
    /// One `hybris_fairplay_init` at a time. A sign-in that was cancelled or timed out is still running in native code, and
    /// the library keeps the user name, password and last error in static buffers with no lock of their own: a second
    /// sign-in started meanwhile would write them while the first reads (and frees) them.
    init_lock: Mutex<()>,
}

impl HybrisLib {
    /// Opens `libdrm_client` at `path` and resolves the five symbols. Leaks the library on purpose.
    pub fn load(path: &Path) -> Result<&'static HybrisLib, LoadError> {
        // SAFETY: loading runs the library's constructors (it installs a SIGABRT handler for its own recovery).
        // That is the same thing the Go engine's link-time dependency did at process start.
        let lib = unsafe { Library::new(path) }.map_err(|e| LoadError::Open(e.to_string()))?;
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                // SAFETY: the declared type is the C signature in drm_hybris.h.
                let s: libloading::Symbol<'_, $ty> = unsafe { lib.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|e| LoadError::Symbol($name, e.to_string()))?;
                *s
            }};
        }
        let h = HybrisLib {
            backend_init: sym!("hybris_backend_init", BackendInit),
            fairplay_init: sym!("hybris_fairplay_init", FairplayInit),
            last_error: sym!("hybris_last_error", LastError),
            open_kd: sym!("hybris_open_kd_ctx_from_uri", OpenKd),
            decrypt: sym!("hybris_backend_decrypt", Decrypt),
            // SAFETY: the declared type is the C signature in drm_hybris.h.
            get_hls: unsafe { lib.get::<GetHls>(b"hybris_get_hls_url\0") }.ok().map(|s| *s),
            // SAFETY: the declared type is the C signature in drm_hybris.h.
            refresh_tokens: unsafe { lib.get::<RefreshTokens>(b"hybris_refresh_tokens\0") }
                .ok()
                .map(|s| *s),
            auth: AuthCell {
                handler: Mutex::new(None),
            },
            init_lock: Mutex::new(()),
            _lib: lib,
        };
        Ok(Box::leak(Box::new(h)))
    }

    /// The library, for symbols this crate does not wrap (tests).
    #[cfg(all(test, unix))]
    fn raw(&self) -> &Library {
        &self._lib
    }

    /// Sets who answers the next challenges. Takes effect for a sign-in already waiting too.
    pub fn set_auth_handler(&self, h: Option<AuthHandler>) {
        *self.auth.handler.lock().unwrap_or_else(|e| e.into_inner()) = h;
    }

    /// `hybris_backend_init`. Blocks for about 11 s and cannot be interrupted. The linker and library directories
    /// are checked first: `libhybris-core` exits the whole process when `q.so` is missing.
    pub fn backend_init(&self, linker_dir: &Path, lib64_dir: &Path, core: Option<&Path>) -> Result<(), SetupError> {
        if !linker_dir.join("q.so").is_file() {
            return Err(SetupError::MissingLinker(linker_dir.join("q.so").display().to_string()));
        }
        if !lib64_dir.is_dir() {
            return Err(SetupError::MissingLib64(lib64_dir.display().to_string()));
        }
        let l = path_arg(linker_dir, "linker directory")?;
        let b = path_arg(lib64_dir, "library directory")?;
        let c = core.map(|p| path_arg(p, "core path")).transpose()?;
        // SAFETY: the strings live for the call; the C side copies what it keeps (setenv).
        let rc = unsafe {
            (self.backend_init)(
                l.as_ptr(),
                b.as_ptr(),
                c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            )
        };
        if rc == 0 { Ok(()) } else { Err(SetupError::Failed(rc)) }
    }

    /// `hybris_fairplay_init`: blocks for the whole sign-in, including every wait inside the auth handler. Pass both
    /// credentials or neither. The credentials are zeroed in this crate's copies as soon as the call returns.
    pub fn fairplay_init(
        &self,
        base_dir: &Path,
        device_info: &str,
        lib64_dir: &Path,
        credentials: Option<(&str, &str)>,
    ) -> Result<(), FairplayError> {
        let setup = |e: SetupError| FairplayError {
            code: -1,
            message: e.to_string(),
        };
        if let Some((u, p)) = credentials {
            if u.len() > 319 {
                return Err(setup(SetupError::TooLong("username")));
            }
            if p.len() > 249 {
                return Err(setup(SetupError::TooLong("password")));
            }
        }
        // The C side copies these into fixed buffers (1024 and 512 bytes) and cuts what does not fit, so a long path would
        // quietly point at another folder.
        if base_dir.as_os_str().len() > 1023 {
            return Err(setup(SetupError::TooLong("base directory")));
        }
        if device_info.len() > 511 {
            return Err(setup(SetupError::TooLong("device info")));
        }
        let base = path_arg(base_dir, "base directory").map_err(setup)?;
        let dev = cstr(device_info, "device info").map_err(setup)?;
        let lib64 = path_arg(lib64_dir, "library directory").map_err(setup)?;
        let mut user = credentials
            .map(|(u, _)| cstr(u, "username"))
            .transpose()
            .map_err(setup)?;
        let mut pass = match credentials.map(|(_, p)| cstr(p, "password")).transpose() {
            Ok(p) => p,
            Err(e) => {
                // The user name copy must not outlive this early return unwiped.
                if let Some(u) = user.as_mut() {
                    std::mem::take(u).into_bytes().zeroize();
                }
                return Err(setup(e));
            }
        };
        let ptr = |c: &Option<CString>| c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr());
        let _one_at_a_time = self.init_lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: strings are borrowed for the call (the C side copies them into its own buffers); `auth` is a field
        // of a leaked, never-freed struct, so the retained user-data pointer stays valid for the rest of the process.
        let rc = unsafe {
            (self.fairplay_init)(
                base.as_ptr(),
                dev.as_ptr(),
                lib64.as_ptr(),
                ptr(&user),
                ptr(&pass),
                Some(auth_trampoline),
                &self.auth as *const AuthCell as *mut c_void,
            )
        };
        // Read the error text first, on this thread, before anything else can start another sign-in.
        let message = if rc == 0 { String::new() } else { self.last_error() };
        for c in [&mut user, &mut pass].into_iter().flatten() {
            let mut b = std::mem::take(c).into_bytes();
            b.zeroize();
        }
        if rc == 0 {
            Ok(())
        } else {
            Err(FairplayError { code: rc, message })
        }
    }

    /// `hybris_last_error`, copied. Only meaningful straight after a failed `fairplay_init` on the same thread.
    pub fn last_error(&self) -> String {
        // SAFETY: returns a pointer to a static, NUL-terminated 256-byte buffer, or NULL; copied before returning.
        let p = unsafe { (self.last_error)() };
        if p.is_null() {
            return String::new();
        }
        // SAFETY: non-null and NUL-terminated within the buffer.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// `hybris_open_kd_ctx_from_uri`. `None` when FairPlay is not ready, a lease recovery is running, or the key
    /// cannot be opened (no reason is available). The epoch is returned even then, but only a context is useful.
    pub fn open_kd_ctx(&self, adam: &str, uri: &str) -> Option<(KeyCtx, u32)> {
        let a = CString::new(adam).ok()?;
        let u = CString::new(uri).ok()?;
        let mut epoch: c_uint = 0;
        // SAFETY: strings borrowed for the call; `epoch` is a valid out-pointer.
        let p = unsafe { (self.open_kd)(a.as_ptr(), u.as_ptr(), &mut epoch) };
        (!p.is_null()).then_some((KeyCtx(p), epoch))
    }

    /// `hybris_get_hls_url`: the HLS master playlist URL the device library gets for `adam`. `None` while FairPlay is not up,
    /// during a lease recovery, when Apple has no asset for the id, and when the library predates the call.
    pub fn hls_url(&self, adam: &str) -> Option<String> {
        let f = self.get_hls?;
        let a = CString::new(adam).ok()?;
        // SAFETY: the string is borrowed for the call; a non-null result is a NUL-terminated `malloc`ed string we own.
        let p = unsafe { f(a.as_ptr()) };
        if p.is_null() {
            return None;
        }
        // SAFETY: non-null, NUL-terminated; copied, then freed exactly once.
        let url = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { free(p.cast()) };
        Some(url)
    }

    /// `hybris_refresh_tokens`: fetches the account's tokens again and rewrites `MUSIC_TOKEN`, without signing in.
    /// `false` when it could not (the old file is kept) or the library predates the call.
    pub fn refresh_tokens(&self) -> bool {
        // SAFETY: no arguments; the library does its own locking.
        self.refresh_tokens.is_some_and(|f| unsafe { f() } == 0)
    }

    /// `hybris_backend_decrypt`: in place, whole 16-byte blocks only (a shorter tail is left as it is).
    pub fn decrypt(&self, ctx: KeyCtx, epoch: u32, data: &mut [u8]) -> Result<(), DecryptError> {
        let len = u32::try_from(data.len()).map_err(|_| DecryptError::TooLarge)?;
        // SAFETY: `data` is writable for `len` bytes; `ctx` came from open_kd_ctx and is checked against `epoch` by
        // the C library before it is used.
        let rc = unsafe { (self.decrypt)(ctx.0, epoch, data.as_mut_ptr(), len) };
        match rc {
            0 => Ok(()),
            -2 => Err(DecryptError::Stale),
            c => Err(DecryptError::Failed(c)),
        }
    }
}

/// A path as the C library will read it. Windows: ASCII as it is, anything else as its 8.3 short name (which is ASCII), because
/// the library opens files with the ANSI code page. Elsewhere the bytes must be UTF-8, as `to_string_lossy` would have
/// replaced the rest and opened a different folder.
fn path_arg(p: &Path, what: &'static str) -> Result<CString, SetupError> {
    let s = p.to_str().ok_or(SetupError::BadPath(what))?;
    #[cfg(windows)]
    if !s.is_ascii() {
        return cstr(&short_path(p).ok_or(SetupError::BadPath(what))?, what);
    }
    cstr(s, what)
}

/// `GetShortPathNameW`: the 8.3 name of an existing path, when the volume keeps one and it is plain ASCII.
#[cfg(windows)]
fn short_path(p: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is NUL-terminated; a null buffer asks for the length needed.
    let need = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
    if need == 0 {
        return None;
    }
    let mut buf = vec![0u16; need as usize];
    // SAFETY: `buf` holds `need` UTF-16 units, as asked.
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), need) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let s = String::from_utf16(&buf[..n]).ok()?;
    s.is_ascii().then_some(s)
}

fn cstr(s: &str, what: &'static str) -> Result<CString, SetupError> {
    CString::new(s).map_err(|_| SetupError::Nul(what))
}

/// Called by the C library on one of its own threads. It never unwinds into C and never touches an async runtime.
unsafe extern "C" fn auth_trampoline(challenge: *const c_char, out: *mut c_char, size: c_int, ud: *mut c_void) {
    if out.is_null() || size <= 0 {
        return;
    }
    let reply = catch_unwind(AssertUnwindSafe(|| {
        if ud.is_null() {
            return None;
        }
        // SAFETY: `ud` is the AuthCell inside the leaked library, valid for the process.
        let cell = unsafe { &*(ud as *const AuthCell) };
        let kind = if challenge.is_null() {
            String::new()
        } else {
            // SAFETY: the library passes a NUL-terminated string.
            unsafe { CStr::from_ptr(challenge) }.to_string_lossy().into_owned()
        };
        let h = cell.handler.lock().unwrap_or_else(|e| e.into_inner()).clone();
        h.and_then(|h| h(&kind))
    }))
    .ok()
    .flatten();
    let mut reply = reply.unwrap_or_default().into_bytes();
    let n = reply.len().min(size as usize - 1);
    // SAFETY: `out` is writable for `size` bytes; n + 1 <= size.
    unsafe {
        std::ptr::copy_nonoverlapping(reply.as_ptr(), out as *mut u8, n);
        *out.add(n) = 0;
    }
    reply.zeroize();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::{MutexGuard, OnceLock};

    struct Fake {
        lib: &'static HybrisLib,
        _dir: tempfile::TempDir,
    }

    static FAKE: OnceLock<Option<Fake>> = OnceLock::new();
    static SERIAL: Mutex<()> = Mutex::new(());

    /// Builds the fake once and serialises the tests that use it (its state is process-global).
    fn fake() -> Option<(&'static HybrisLib, MutexGuard<'static, ()>)> {
        let f = FAKE.get_or_init(|| {
            let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_drm.c");
            let dir = tempfile::tempdir().unwrap();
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
            Some(Fake {
                lib: HybrisLib::load(&out).unwrap(),
                _dir: dir,
            })
        });
        let f = f.as_ref()?;
        let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        call0(f.lib, b"fake_reset\0");
        f.lib.set_auth_handler(None);
        Some((f.lib, g))
    }

    fn call0(l: &HybrisLib, name: &[u8]) {
        // SAFETY: the fake exports these as `void f(void)`.
        unsafe { (*l.raw().get::<unsafe extern "C" fn()>(name).unwrap())() }
    }
    fn geti(l: &HybrisLib, name: &[u8]) -> i64 {
        // SAFETY: the fake exports these as `int f(void)`.
        unsafe { (*l.raw().get::<unsafe extern "C" fn() -> c_int>(name).unwrap())() as i64 }
    }
    fn gets(l: &HybrisLib, name: &[u8]) -> String {
        // SAFETY: the fake exports these as `const char *f(void)` returning static NUL-terminated buffers.
        let p = unsafe { (*l.raw().get::<unsafe extern "C" fn() -> *const c_char>(name).unwrap())() };
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    fn dirs() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("q.so"), b"").unwrap();
        d
    }

    #[test]
    fn backend_init_refuses_a_missing_linker_or_library_before_calling_c() {
        let Some((l, _g)) = fake() else { return };
        let empty = tempfile::tempdir().unwrap();
        let e = l.backend_init(empty.path(), empty.path(), None).unwrap_err();
        assert!(matches!(e, SetupError::MissingLinker(_)), "{e}");
        let d = dirs();
        let e = l.backend_init(d.path(), &d.path().join("nope"), None).unwrap_err();
        assert!(matches!(e, SetupError::MissingLib64(_)), "{e}");
        assert_eq!(
            geti(l, b"fake_calls_init\0"),
            0,
            "libhybris-core would have exited the process"
        );
        l.backend_init(d.path(), d.path(), None).unwrap();
        assert_eq!(geti(l, b"fake_calls_init\0"), 1);
        assert_eq!(gets(l, b"fake_linker\0"), d.path().to_string_lossy());
    }

    #[test]
    fn a_failed_sign_in_carries_the_error_text_and_a_cut_character_decodes_lossily() {
        let Some((l, _g)) = fake() else { return };
        let b = Path::new("fail:Sign-in cancelled");
        let e = l.fairplay_init(b, "dev", Path::new("/l"), None).unwrap_err();
        assert_eq!(
            e,
            FairplayError {
                code: -1,
                message: "Sign-in cancelled".into()
            }
        );
        let e = l
            .fairplay_init(Path::new("failbytes"), "dev", Path::new("/l"), None)
            .unwrap_err();
        assert_eq!(e.message, "caf\u{fffd}");
        assert_eq!(
            geti(l, b"fake_have_user\0"),
            0,
            "no credentials means NULL, not empty strings"
        );
        assert_eq!(geti(l, b"fake_have_pass\0"), 0);
    }

    #[test]
    fn credentials_reach_c_and_overlong_ones_never_do() {
        let Some((l, _g)) = fake() else { return };
        l.fairplay_init(Path::new("ok"), "dev", Path::new("/l"), Some(("me@x", "pw")))
            .unwrap();
        assert_eq!(
            (gets(l, b"fake_user\0"), gets(l, b"fake_pass\0")),
            ("me@x".into(), "pw".into())
        );
        let before = geti(l, b"fake_calls_fp\0");
        let long = "p".repeat(250);
        assert!(
            l.fairplay_init(Path::new("ok"), "d", Path::new("/l"), Some(("u", &long)))
                .is_err()
        );
        assert!(
            l.fairplay_init(Path::new("ok"), "d", Path::new("/l"), Some((&"u".repeat(320), "p")))
                .is_err()
        );
        assert!(
            l.fairplay_init(Path::new("ok"), "d", Path::new("/l"), Some(("u\0", "p")))
                .is_err()
        );
        assert_eq!(
            geti(l, b"fake_calls_fp\0"),
            before,
            "the C buffers would have overflowed"
        );
        l.fairplay_init(Path::new("ok"), "d", Path::new("/l"), Some(("u", &"p".repeat(249))))
            .unwrap();
    }

    #[test]
    fn the_auth_handler_answers_on_a_native_thread_and_the_reply_is_cut_to_the_buffer() {
        let Some((l, _g)) = fake() else { return };
        let kinds = Arc::new(Mutex::new(Vec::new()));
        let k2 = kinds.clone();
        l.set_auth_handler(Some(Arc::new(move |k: &str| {
            k2.lock().unwrap().push(k.to_owned());
            Some("123456".to_owned())
        })));
        l.fairplay_init(Path::new("auth:512"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(gets(l, b"fake_reply\0"), "123456");
        assert_eq!(*kinds.lock().unwrap(), ["2fa"]);
        assert_eq!(geti(l, b"fake_reply_on_other_thread\0"), 1);
        l.fairplay_init(Path::new("auth:4"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(
            gets(l, b"fake_reply\0"),
            "123",
            "three characters and the NUL fit in four bytes"
        );
        // size 1 leaves room for the NUL only.
        l.fairplay_init(Path::new("auth:1"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(gets(l, b"fake_reply\0"), "");
    }

    #[test]
    fn a_panicking_missing_or_swapped_handler_never_unwinds_into_c() {
        let Some((l, _g)) = fake() else { return };
        l.fairplay_init(Path::new("auth:16"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(gets(l, b"fake_reply\0"), "", "no handler answers with an empty reply");
        l.set_auth_handler(Some(Arc::new(|_| panic!("boom"))));
        l.fairplay_init(Path::new("auth:16"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(
            gets(l, b"fake_reply\0"),
            "",
            "a panic becomes an empty reply, the process lives"
        );
        l.set_auth_handler(Some(Arc::new(|_| Some("654321".into()))));
        l.fairplay_init(Path::new("auth:16"), "d", Path::new("/l"), None)
            .unwrap();
        assert_eq!(
            gets(l, b"fake_reply\0"),
            "654321",
            "the retained user data sees the new handler"
        );
    }

    #[test]
    fn the_device_playlist_url_is_copied_out_and_a_missing_asset_is_none() {
        let Some((l, _g)) = fake() else { return };
        assert_eq!(
            l.hls_url("123").as_deref(),
            Some("https://aod.itunes.apple.com/123/master.m3u8")
        );
        assert_eq!(l.hls_url("none"), None);
        assert_eq!(l.hls_url("a\0b"), None, "an id with a NUL cannot be passed");
    }

    #[test]
    fn key_contexts_carry_their_epoch_and_a_stale_one_is_told_apart() {
        let Some((l, _g)) = fake() else { return };
        assert!(l.open_kd_ctx("none", "skd://x").is_none());
        let (ctx, epoch) = l.open_kd_ctx("1", "skd://x").unwrap();
        assert_eq!(epoch, 7);
        let mut d = [1u8; 20];
        l.decrypt(ctx, epoch, &mut d).unwrap();
        assert_eq!(d[..16], [0xFE; 16], "whole blocks are decrypted");
        assert_eq!(d[16..], [1; 4], "the tail is left alone");
        assert_eq!(l.decrypt(ctx, 8, &mut d), Err(DecryptError::Stale));
        assert_eq!(l.decrypt(ctx, epoch, &mut [0u8; 3]), Err(DecryptError::Failed(-5)));
        assert!(l.open_kd_ctx("a\0b", "u").is_none(), "an interior NUL is no key");
    }

    // ---- the real library ----

    fn real_path() -> Option<std::path::PathBuf> {
        let p = std::env::var_os("ADAM_DRM_LIB")
            .map(Into::into)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../drm/libdrm_client.so"));
        p.is_file().then_some(p)
    }

    #[test]
    fn the_real_library_loads_resolves_all_five_symbols_and_refuses_before_init() {
        let Some(p) = real_path() else {
            eprintln!("skipped: no libdrm_client.so");
            return;
        };
        let l = HybrisLib::load(&p).expect("the real library must load and export the five symbols");
        // Before hybris_backend_init the library has nothing to talk to: these are its documented refusals.
        let t = tempfile::tempdir().unwrap();
        assert!(l.open_kd_ctx("0", "skd://itunes.apple.com/P000000000/s1/e1").is_none());
        let e = l.fairplay_init(t.path(), "d", t.path(), None).unwrap_err();
        assert_eq!(e.code, -1, "{e}");
        assert!(HybrisLib::load(Path::new("/nonexistent/libdrm.so")).is_err());
    }

    /// Loads Apple's Android libraries through libhybris inside the test process (about 11 s) and cannot be undone
    /// there, so it is opt-in: `cargo test -p bad-apple-drm-sys -- --ignored real_hybris`.
    #[test]
    #[ignore]
    fn real_hybris_backend_init_loads_apples_libraries() {
        let Some(p) = real_path() else { return };
        let root = p.parent().unwrap().to_owned();
        let l = HybrisLib::load(&p).unwrap();
        l.backend_init(&root.join("hybris-linker"), &root.join("rootfs/system/lib64"), None)
            .unwrap();
        // A second call is idempotent.
        l.backend_init(&root.join("hybris-linker"), &root.join("rootfs/system/lib64"), None)
            .unwrap();
    }

    #[test]
    fn every_failure_says_what_is_wrong() {
        assert_eq!(
            LoadError::Open("no file".into()).to_string(),
            "cannot load the DRM library: no file"
        );
        assert_eq!(
            LoadError::Symbol("f", "gone".into()).to_string(),
            "the DRM library has no f: gone"
        );
        for (e, says) in [
            (SetupError::MissingLinker("/l".into()), "linker is missing: /l"),
            (SetupError::MissingLib64("/x".into()), "libraries are missing: /x"),
            (SetupError::Nul("user name"), "user name"),
            (SetupError::TooLong("password"), "password"),
            (SetupError::BadPath("base directory"), "base directory cannot be passed"),
            (SetupError::Failed(7), "failed with code 7"),
        ] {
            assert!(e.to_string().contains(says), "{e}");
        }
        let e = FairplayError {
            code: 3,
            message: "refused".into(),
        };
        assert_eq!(e.to_string(), "hybris_fairplay_init failed with code 3: refused");
    }
}

#[cfg(all(test, windows))]
mod path_tests {
    use super::*;

    /// A folder with non-ASCII characters is handed over as its ASCII short name, or refused: never as a path that opens
    /// another folder.
    #[test]
    fn a_non_ascii_folder_becomes_a_short_name_or_an_error() {
        let d = tempfile::tempdir().expect("temp dir");
        let dir = d.path().join("Jos\u{e9} Caf\u{e9}");
        std::fs::create_dir(&dir).expect("create");
        match path_arg(&dir, "base directory") {
            Ok(c) => {
                let s = c.to_str().expect("utf-8").to_owned();
                assert!(s.is_ascii(), "{s}");
                assert!(std::fs::metadata(&s).is_ok(), "{s} opens the same folder");
            }
            Err(e) => assert!(matches!(e, SetupError::BadPath(_)), "{e:?}"),
        }
    }
}

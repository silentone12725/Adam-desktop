//! Tests of the backend against `drm-sys/tests/fake_drm.c`: a stand-in for the five FairPlay symbols that can fail,
//! sleep, ask for a code and change epoch on demand. The real library is exercised by the `drm-sys` tests.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::Context;

use super::*;
use crate::backend::{BackendConfig, Credentials};

static SERIAL: Mutex<()> = Mutex::new(());

struct Fx {
    b: Arc<AdamplayBackend>,
    base: PathBuf,
    drm: tempfile::TempDir,
    events: Receiver<DrmEvent>,
    _g: MutexGuard<'static, ()>,
}

fn fake() -> Option<&'static bad_apple_drm_sys::testkit::Fake> {
    bad_apple_drm_sys::testkit::fake()
}

fn hook(name: &str) {
    fake().unwrap().hook(name.trim_end_matches('\0'));
}
fn geti(name: &[u8]) -> i64 {
    fake()
        .unwrap()
        .int(std::str::from_utf8(name).unwrap().trim_end_matches('\0'))
}
fn gets(name: &[u8]) -> String {
    fake()
        .unwrap()
        .text(std::str::from_utf8(name).unwrap().trim_end_matches('\0'))
}

fn fx() -> Option<Fx> {
    let e = fake()?;
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    hook("fake_reset");
    let drm = tempfile::tempdir().unwrap();
    let linker = drm.path().join("hybris-linker");
    std::fs::create_dir_all(&linker).unwrap();
    std::fs::write(linker.join("q.so"), b"").unwrap();
    std::fs::create_dir_all(drm.path().join("rootfs/system/lib64")).unwrap();
    let base = drm.path().join("files");
    let b = AdamplayBackend::new(e.lib, drm.path().to_owned(), linker, String::new());
    let events = b.events();
    Some(Fx {
        b,
        base,
        drm,
        events,
        _g: g,
    })
}

/// The fake's counters are process-wide, so a test must not leave a background init or a warm-up running into the next.
impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.b.stop();
        let done = lock(&self.b.inner).hybris_init_done.clone();
        if let Some(d) = done {
            let _ = d.wait(&Context::background(), Some(Duration::from_secs(3)));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn cfg(base: &Path) -> BackendConfig {
    BackendConfig {
        base_dir: base.to_string_lossy().into_owned(),
        ..Default::default()
    }
}

fn creds(email: &str, pw: &str) -> BackendConfig {
    BackendConfig {
        credentials: Credentials {
            email: email.into(),
            password: pw.into(),
            unattended: false,
        },
        ..Default::default()
    }
}

fn signed_in_files(base: &Path) {
    std::fs::create_dir_all(base).unwrap();
    std::fs::write(base.join("session-ready"), b"1").unwrap();
    std::fs::write(base.join("MUSIC_TOKEN"), b"tok\n").unwrap();
    std::fs::write(base.join("STOREFRONT_ID"), b"us\n").unwrap();
}

fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ctx() -> Context {
    Context::background()
}

fn start_ready(f: &Fx) {
    signed_in_files(&f.base);
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    wait_for("FairPlay ready", || lock(&f.b.inner).hybris_ready);
}

// ---- the three Go inflight tests ----

#[test]
fn stop_waits_for_calls_still_inside_the_library() {
    let Some(f) = fx() else { return };
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let leave = f.b.enter(0).unwrap();
    let b = f.b.clone();
    let t0 = Instant::now();
    let h = std::thread::spawn(move || b.quiesce(Duration::from_secs(5)));
    std::thread::sleep(Duration::from_millis(100));
    assert!(f.b.enter(0).is_err(), "a new call is refused as soon as a stop begins");
    drop(leave);
    assert!(h.join().unwrap(), "it drained");
    assert!(t0.elapsed() >= Duration::from_millis(100));
}

#[test]
fn stop_gives_up_on_a_stuck_call() {
    let Some(f) = fx() else { return };
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let _stuck = f.b.enter(0).unwrap();
    let t0 = Instant::now();
    assert!(
        !f.b.quiesce(Duration::from_millis(100)),
        "it must report that it did not drain"
    );
    assert!(t0.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_context_from_a_previous_run_is_refused() {
    let Some(f) = fx() else { return };
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let g1 = f.b.current_gen();
    drop(f.b.enter(g1).unwrap());
    f.b.stop().unwrap();
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let g2 = f.b.current_gen();
    assert!(g2 > g1);
    assert!(
        f.b.enter(g1).is_err(),
        "a key context opened before the restart must not be used after it"
    );
    drop(f.b.enter(g2).unwrap());
    drop(f.b.enter(0).unwrap());
}

// ---- start and stop ----

#[test]
fn a_session_reuse_start_without_the_marker_returns_at_once_and_leaves_aac_running() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("MUSIC_TOKEN"), b"tok").unwrap();
    let t0 = Instant::now();
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    assert!(f.b.running());
    assert!(t0.elapsed() < Duration::from_secs(1));
    wait_for("the background init to fail", || {
        lock(&f.b.inner)
            .hybris_init_done
            .as_ref()
            .is_some_and(|d| *lock(&d.done))
    });
    assert!(!lock(&f.b.inner).hybris_ready);
    assert!(
        !f.base.join("MUSIC_TOKEN").exists(),
        "a token without a session is removed"
    );
    assert!(!f.base.join("session-ready").exists());
    assert_eq!(
        geti(b"fake_calls_fp\0"),
        0,
        "FairPlay is never initialised without the marker"
    );
    let first = f.events.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(first.snapshot.state.process, ProcessState::Running);
    assert_eq!(first.snapshot.state.fairplay, FairPlayState::Unknown);
}

#[test]
fn a_session_reuse_start_with_the_marker_loads_fairplay_clears_stale_stores_and_warms_the_key() {
    let Some(f) = fx() else { return };
    signed_in_files(&f.base);
    std::fs::create_dir_all(f.base.join("mpl_db")).unwrap();
    for n in ["kvs.sqlitedb", "kvs.db", "httpcache.sqlitedb-wal", "accounts.sqlitedb"] {
        std::fs::write(f.base.join("mpl_db").join(n), b"x").unwrap();
    }
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    wait_for("FairPlay ready", || lock(&f.b.inner).hybris_ready);
    assert!(f.b.hybris_up.load(Ordering::SeqCst));
    assert!(!f.base.join("mpl_db/kvs.sqlitedb").exists() && !f.base.join("mpl_db/kvs.db").exists());
    assert!(!f.base.join("mpl_db/httpcache.sqlitedb-wal").exists());
    assert!(
        f.base.join("mpl_db/accounts.sqlitedb").exists(),
        "the Apple ID login is kept"
    );
    assert_eq!(geti(b"fake_have_user\0"), 0, "session reuse sends no credentials");
    wait_for("the prefetch key warm-up", || geti(b"fake_calls_open\0") >= 1);
    let mut saw_ready = false;
    while let Ok(e) = f.events.recv_timeout(Duration::from_millis(300)) {
        saw_ready |= e.snapshot.state.fairplay == FairPlayState::Ready;
    }
    assert!(saw_ready, "a FairPlay-ready event is emitted");
}

fn login_cfg(f: &Fx, pw: &str) -> BackendConfig {
    let mut c = creds("me@x", pw);
    c.base_dir = f.base.to_string_lossy().into_owned();
    c
}

#[test]
fn a_sign_in_writes_the_marker_and_hands_the_credentials_to_fairplay() {
    let Some(f) = fx() else { return };
    f.b.start(&ctx(), &login_cfg(&f, "secret")).unwrap();
    assert!(lock(&f.b.inner).hybris_ready && f.b.hybris_up.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(f.base.join("session-ready")).unwrap(), b"1");
    assert_eq!(
        (gets(b"fake_user\0"), gets(b"fake_pass\0")),
        ("me@x".into(), "secret".into())
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(f.base.join("session-ready"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777, 0o600);
    }
}

#[test]
fn a_cancelled_sign_in_leaves_no_half_started_backend() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("FAKE_MODE"), "fail:Sign-in cancelled").unwrap();
    let e = f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap_err();
    assert!(bad_apple_core::is::<SignInCancelled>(&e), "{e}");
    assert!(!f.b.running() && !f.base.join("session-ready").exists());
    assert!(!f.shim_initialized(), "drm_shutdown ran");
}

#[test]
fn apples_own_wording_is_the_error_and_a_silent_failure_reports_the_code() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("FAKE_MODE"), "fail:Apple rejected the sign-in").unwrap();
    let e = f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap_err();
    assert_eq!(e.to_string(), "Apple rejected the sign-in");
    std::fs::write(f.base.join("FAKE_MODE"), "fail:").unwrap();
    let e = f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap_err();
    assert_eq!(e.to_string(), "Apple's sign-in did not complete (code -1)");
}

#[test]
fn an_overlong_password_is_refused_before_the_c_call() {
    let Some(f) = fx() else { return };
    let e = f.b.start(&ctx(), &login_cfg(&f, &"p".repeat(250))).unwrap_err();
    assert!(e.to_string().contains("password is too long"), "{e}");
    assert_eq!(geti(b"fake_calls_fp\0"), 0);
    assert!(!f.b.running());
}

#[test]
fn a_missing_linker_or_library_is_a_setup_error() {
    let Some(f) = fx() else { return };
    std::fs::remove_file(f.drm.path().join("hybris-linker/q.so")).unwrap();
    let e = f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap_err();
    assert!(crate::signin::is_setup_error(&e.to_string()), "{e}");
    assert!(e.to_string().contains("the Android linker shim is missing"), "{e}");
    assert_eq!(
        geti(b"fake_calls_init\0"),
        0,
        "libhybris-core would have exited the process"
    );
}

#[test]
fn a_sign_in_that_times_out_never_writes_the_marker_when_it_finally_finishes() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("FAKE_MODE"), "sleep:600").unwrap();
    let (c, _cancel) = Context::background().with_timeout(Duration::from_millis(150));
    let t0 = Instant::now();
    let e = f.b.start(&c, &login_cfg(&f, "pw")).unwrap_err();
    assert!(e.to_string().starts_with("sign-in timed out"), "{e}");
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "it gave up without waiting for the native call"
    );
    assert!(!f.b.running());
    std::thread::sleep(Duration::from_millis(900));
    assert!(
        !f.base.join("session-ready").exists(),
        "an init that outlives its start must not undo the stop"
    );
    assert!(!lock(&f.b.inner).hybris_ready);
}

struct Code(&'static str, Mutex<Vec<AuthChallenge>>);
impl AuthSource for Code {
    fn challenge(&self, _ctx: &Context, req: &AuthChallenge) -> Result<String> {
        self.1.lock().unwrap().push(req.clone());
        Ok(self.0.to_owned())
    }
}

#[test]
fn a_verification_code_is_asked_for_once_and_reaches_apple_as_digits() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("FAKE_MODE"), "auth").unwrap();
    let src = Arc::new(Code("123 456\n", Mutex::new(Vec::new())));
    f.b.set_auth_source(src.clone());
    f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap();
    assert_eq!(gets(b"fake_reply\0"), "123456");
    let asked = src.1.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, AuthChallengeType::TwoFactor);
    assert_eq!(asked[0].metadata.get("issuer").map(String::as_str), Some("Apple ID"));
}

#[test]
fn without_a_sign_in_form_the_code_prompt_is_answered_empty_and_control_values_pass_through() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("FAKE_MODE"), "auth").unwrap();
    f.b.start(&ctx(), &login_cfg(&f, "pw")).unwrap();
    assert_eq!(gets(b"fake_reply\0"), "");
    let f2 = &f;
    f2.b.stop().unwrap();
    f2.b.set_auth_source(Arc::new(Code("__resend__", Mutex::new(Vec::new()))));
    f2.b.start(&ctx(), &login_cfg(f2, "pw")).unwrap();
    assert_eq!(gets(b"fake_reply\0"), "__resend__");
}

// ---- the CBCS connection ----

fn open_key(c: &mut dyn Conn, adam: &str, uri: &str) {
    c.write_all(&[adam.len() as u8]).unwrap();
    c.write_all(adam.as_bytes()).unwrap();
    c.write_all(&[uri.len() as u8]).unwrap();
    c.write_all(uri.as_bytes()).unwrap();
}

fn round(c: &mut dyn Conn, s: &[u8]) -> std::io::Result<Vec<u8>> {
    c.write_all(&(s.len() as u32).to_le_bytes())?;
    c.write_all(s)?;
    let mut out = vec![0u8; s.len()];
    c.read_exact(&mut out)?;
    Ok(out)
}

#[test]
fn a_cbcs_connection_decrypts_whole_blocks_and_leaves_short_samples_alone() {
    let Some(f) = fx() else { return };
    start_ready(&f);
    let mut c = f.b.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c, "1440833098", "skd://itunes.apple.com/P1/s1/e1");
    let out = round(&mut *c, &[1u8; 40]).unwrap();
    assert_eq!(out[..32], [0xFE; 32]);
    assert_eq!(out[32..], [1; 8], "the 8-byte tail is not a whole block");
    assert_eq!(
        round(&mut *c, &[7u8; 15]).unwrap(),
        [7u8; 15],
        "under 16 bytes never reaches the library"
    );
    assert!(f.b.in_process());
}

#[test]
fn a_key_that_will_not_open_closes_the_connection() {
    let Some(f) = fx() else { return };
    start_ready(&f);
    let mut c = f.b.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c, "none", "skd://x");
    let mut b = [0u8; 1];
    assert_eq!(c.read(&mut b).unwrap_or(0), 0, "the client sees the pipe close");
}

#[test]
fn a_lease_refresh_closes_the_connection_so_the_client_reopens_the_key() {
    let Some(f) = fx() else { return };
    start_ready(&f);
    let mut c = f.b.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c, "1", "skd://x");
    round(&mut *c, &[1u8; 16]).unwrap();
    hook("fake_bump_epoch");
    assert!(
        round(&mut *c, &[1u8; 16]).is_err(),
        "a stale context ends the connection"
    );
    let mut c2 = f.b.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c2, "1", "skd://x");
    round(&mut *c2, &[1u8; 16]).unwrap();
}

#[test]
fn a_stopped_backend_refuses_decrypts_and_a_dial_before_fairplay_is_ready_cannot_open_keys() {
    let Some(f) = fx() else { return };
    start_ready(&f);
    let mut c = f.b.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c, "1", "skd://x");
    round(&mut *c, &[1u8; 16]).unwrap();
    f.b.stop().unwrap();
    assert!(round(&mut *c, &[1u8; 16]).is_err());
    assert!(!f.b.running() && !lock(&f.b.inner).hybris_ready && !f.b.hybris_up.load(Ordering::SeqCst));
    assert!(!f.shim_initialized());
    // A backend whose FairPlay never came up opens no key.
    let g = fx_reuse_without_marker(&f);
    let mut c = g.dial_cbcs(&ctx()).unwrap();
    open_key(&mut *c, "1", "skd://x");
    let mut b = [0u8; 1];
    assert_eq!(c.read(&mut b).unwrap_or(0), 0);
}

fn fx_reuse_without_marker(f: &Fx) -> Arc<AdamplayBackend> {
    let _ = std::fs::remove_file(f.base.join("session-ready"));
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    f.b.clone()
}

#[test]
fn a_dial_waits_for_the_background_init_instead_of_failing() {
    let Some(f) = fx() else { return };
    signed_in_files(&f.base);
    std::fs::write(f.base.join("FAKE_MODE"), "sleep:400").unwrap();
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let t0 = Instant::now();
    let mut c = f.b.dial_cbcs(&ctx()).unwrap();
    assert!(
        t0.elapsed() >= Duration::from_millis(300),
        "the dial waited for FairPlay"
    );
    open_key(&mut *c, "1", "skd://x");
    assert_eq!(round(&mut *c, &[1u8; 16]).unwrap(), [0xFE; 16]);
}

#[test]
fn a_dial_gives_up_when_its_context_ends_while_waiting() {
    let Some(f) = fx() else { return };
    signed_in_files(&f.base);
    std::fs::write(f.base.join("FAKE_MODE"), "sleep:800").unwrap();
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    let (c, cancel) = Context::background().with_cancel();
    cancel.cancel();
    assert!(f.b.dial_cbcs(&c).is_err());
}

// ---- account, stubs, fallback, retry ----

#[test]
fn the_account_comes_from_the_files_then_the_web_session_and_a_stopped_backend_refuses() {
    let Some(f) = fx() else { return };
    assert!(bad_apple_core::is::<BackendStopped>(
        &f.b.get_account(&ctx()).unwrap_err()
    ));
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    assert_eq!(
        f.b.get_account(&ctx()).unwrap_err().to_string(),
        "failed to get account info"
    );
    f.b.set_account_fallback(Arc::new(|| AccountInfo {
        music_token: "web".into(),
        ..Default::default()
    }));
    assert_eq!(f.b.get_account(&ctx()).unwrap().music_token, "web");
    f.b.set_account_fallback(Arc::new(AccountInfo::default));
    assert!(
        f.b.get_account(&ctx()).is_err(),
        "a fallback without a token is no account"
    );
    // The background init of a start without the marker deletes a stray token; let it finish before writing one.
    wait_for("the background init", || {
        lock(&f.b.inner)
            .hybris_init_done
            .as_ref()
            .is_some_and(|d| *lock(&d.done))
    });
    std::fs::write(f.base.join("MUSIC_TOKEN"), b"file\n").unwrap();
    assert_eq!(f.b.get_account(&ctx()).unwrap().music_token, "file");
}

#[test]
fn the_stub_calls_return_the_errors_go_returned_for_the_fixed_failures() {
    let Some(f) = fx() else { return };
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    // The device library's playlist is real now (`hybris_get_hls_url`); the fake answers with a URL for the asset.
    assert_eq!(
        f.b.get_m3u8(&ctx(), 42).unwrap(),
        "https://aod.itunes.apple.com/42/master.m3u8"
    );
    assert_eq!(
        f.b.get_progressive_mv_url(&ctx(), 7).unwrap_err().to_string(),
        "failed to get progressive URL for asset 7"
    );
    assert_eq!(
        f.b.decrypt_itun_samples(&ctx(), 7, &[vec![], vec![1]])
            .unwrap_err()
            .to_string(),
        "itun decryption failed for sample 1 with code -1"
    );
    assert_eq!(
        f.b.decrypt_itun_samples(&ctx(), 7, &[vec![], vec![]]).unwrap(),
        vec![Vec::<u8>::new(), Vec::new()]
    );
    f.b.stop().unwrap();
    assert!(bad_apple_core::is::<BackendStopped>(
        &f.b.get_m3u8(&ctx(), 1).unwrap_err()
    ));
}

#[test]
fn retry_fairplay_needs_the_marker_and_a_token_then_reports_ready() {
    let Some(f) = fx() else { return };
    std::fs::create_dir_all(&f.base).unwrap();
    std::fs::write(f.base.join("MUSIC_TOKEN"), b"old").unwrap();
    f.b.start(&ctx(), &cfg(&f.base)).unwrap(); // no marker: the background init fails and drops the token
    wait_for("init to finish", || {
        lock(&f.b.inner)
            .hybris_init_done
            .as_ref()
            .is_some_and(|d| *lock(&d.done))
    });
    f.b.retry_fairplay("");
    f.b.retry_fairplay("new");
    assert!(!lock(&f.b.inner).hybris_ready, "no marker: nothing to retry");
    assert!(!f.base.join("MUSIC_TOKEN").exists());
    std::fs::write(f.base.join("session-ready"), b"1").unwrap();
    f.b.retry_fairplay("new-token");
    assert_eq!(std::fs::read(f.base.join("MUSIC_TOKEN")).unwrap(), b"new-token");
    assert!(lock(&f.b.inner).hybris_ready && f.b.hybris_up.load(Ordering::SeqCst));
}

#[test]
fn authenticate_only_checks_that_the_backend_is_running() {
    let Some(f) = fx() else { return };
    assert_eq!(f.b.authenticate(&ctx()).unwrap_err().to_string(), "backend not running");
    f.b.start(&ctx(), &cfg(&f.base)).unwrap();
    f.b.authenticate(&ctx()).unwrap();
}

#[test]
fn a_base_directory_that_would_not_fit_the_library_is_refused() {
    let Some(f) = fx() else { return };
    let long = f.drm.path().join("x".repeat(4100));
    let e = f.b.start(&ctx(), &cfg(&long)).unwrap_err();
    assert!(!f.b.running(), "{e}");
}

impl Fx {
    fn shim_initialized(&self) -> bool {
        self.b.shim.initialized()
    }
}

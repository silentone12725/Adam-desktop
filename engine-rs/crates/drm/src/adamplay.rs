//! Port of `engine/core/drm/adamplay_backend.go`: the one [`DrmBackend`], in-process over `libdrm_client`.
//!
//! The Go file drove the library through cgo; here `drm_init`, `drm_shutdown` and `drm_get_account` are the Rust
//! [`DrmShim`] and the five FairPlay symbols go through [`HybrisLib`] (`bad-apple-drm-sys`). Everything around the calls is
//! the same state machine (`docs/ffi.md` section 7): in-flight accounting so `stop` never tears the library down under
//! a running call, a generation per start so key contexts from a previous run are refused, a stop epoch so an init that
//! outlives its start can never write the session marker or report FairPlay ready, and the same ordering at stop.
//!
//! Differences from Go, on purpose:
//!  * a password over 249 bytes or a username over 319 is refused before the C call (the C buffers overflow);
//!  * the three stub symbols (HLS URL, progressive URL, itun decrypt) are not bound; their methods return the errors Go
//!    returned for the stubs' fixed failure;
//!  * state callbacks are closures, so there are no retained cgo handles to leak.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::{Conn, net_pipe};
use bad_apple_core::context::Context;
use bad_apple_drm_sys::{DecryptError, FairplayError, HybrisLib, SetupError};
use time::OffsetDateTime;

use crate::backend::{AccountInfo, AuthChallenge, AuthChallengeType, AuthSource, BackendConfig, DrmBackend};
use crate::cbcs_serve::{Decrypt, serve_cbcs};
use crate::events::DrmEvent;
use crate::shim::DrmShim;
use crate::signin::{SignInCancelled, setup_error, verification_digits};
use crate::state::{
    DrmSnapshot, DrmState, FairPlayState, ManagerState, ProcessState, RecoveryState, snapshot_for_state_string,
};

/// The key every ALAC init segment names; its context is shared by all tracks.
pub const DEFAULT_KEY_URI: &str = "skd://itunes.apple.com/P000000000/s1/e1";

/// How long sign-in waits for the code the user types in.
const TWO_FACTOR_TIMEOUT: Duration = Duration::from_secs(300);

/// `errBackendStopped`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendStopped;

impl std::fmt::Display for BackendStopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DRM backend is not running")
    }
}

impl std::error::Error for BackendStopped {}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Closed once, waited on by many: the background init finishing.
struct Done {
    done: Mutex<bool>,
    cv: Condvar,
}

impl Done {
    fn new() -> Arc<Done> {
        Arc::new(Done {
            done: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    fn finish(&self) {
        *lock(&self.done) = true;
        self.cv.notify_all();
    }

    /// Waits until finished, the context ends (`Err`) or `limit` passes (`Ok(false)`).
    fn wait(&self, ctx: &Context, limit: Option<Duration>) -> Result<bool> {
        let end = limit.map(|l| Instant::now() + l);
        let mut g = lock(&self.done);
        loop {
            if *g {
                return Ok(true);
            }
            ctx.check()?;
            if end.is_some_and(|e| Instant::now() >= e) {
                return Ok(false);
            }
            g = self
                .cv
                .wait_timeout(g, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// What a call into the C library must check, kept apart from [`Inner`] because `start` holds `inner` for a whole
/// sign-in (minutes, with a verification-code wait) and a playback request that only registers a call must not wait for
/// that. Lock order: `inner`, then `st`; never `st` then `inner`.
#[derive(Default)]
struct St {
    running: bool,
    /// Calls currently inside the C library.
    active: usize,
    /// Incremented by every successful start.
    generation: u64,
}

#[derive(Default)]
struct Inner {
    config: BackendConfig,
    hybris_ready: bool,
    hybris_init_done: Option<Arc<Done>>,
    account_fallback: Option<Arc<dyn Fn() -> AccountInfo + Send + Sync>>,
}

/// What the auth callback needs while `start` holds the main lock for a whole sign-in.
#[derive(Default)]
struct AuthShared {
    source: Mutex<Option<Arc<dyn AuthSource>>>,
    /// Ends the verification-code waits of the sign-in in progress.
    ctx: Mutex<Option<Context>>,
}

pub struct AdamplayBackend {
    lib: &'static HybrisLib,
    shim: DrmShim,
    /// Holds `libdrm_client` and `files/`; the default base directory is `<drm_dir>/files`.
    drm_dir: PathBuf,
    /// Holds `q.so` (Go: `<engine executable dir>/hybris-linker`).
    linker_dir: PathBuf,
    /// The `ADAM_DEVICE_PROFILE` value, read once by the caller.
    device_profile_env: String,
    me: std::sync::Weak<AdamplayBackend>,
    inner: Mutex<Inner>,
    st: Mutex<St>,
    drain_cv: Condvar,
    auth: Arc<AuthShared>,
    /// Mirrors `hybris_ready` for the state loop, which must not take `inner` (a sign-in holds it).
    hybris_up: Arc<AtomicBool>,
    stop_epoch: AtomicU64,
    retrying: AtomicBool,
    state_tx: SyncSender<String>,
    state_rx: Mutex<Option<Receiver<String>>>,
    event_tx: SyncSender<DrmEvent>,
    event_rx: Mutex<Option<Receiver<DrmEvent>>>,
    loops: OnceLock<()>,
}

/// Held for the duration of one call into the C library.
struct Leave(Arc<AdamplayBackend>);

impl Drop for Leave {
    fn drop(&mut self) {
        let mut g = lock(&self.0.st);
        g.active -= 1;
        if g.active == 0 {
            self.0.drain_cv.notify_all();
        }
    }
}

impl AdamplayBackend {
    pub fn new(
        lib: &'static HybrisLib,
        drm_dir: PathBuf,
        linker_dir: PathBuf,
        device_profile_env: String,
    ) -> Arc<Self> {
        let (state_tx, state_rx) = sync_channel(16);
        let (event_tx, event_rx) = sync_channel(16);
        let auth = Arc::new(AuthShared::default());
        let b = Arc::new_cyclic(|me| AdamplayBackend {
            lib,
            shim: DrmShim::new(),
            drm_dir,
            linker_dir,
            device_profile_env,
            me: me.clone(),
            inner: Mutex::new(Inner::default()),
            st: Mutex::new(St::default()),
            drain_cv: Condvar::new(),
            auth: auth.clone(),
            hybris_up: Arc::new(AtomicBool::new(false)),
            stop_epoch: AtomicU64::new(0),
            retrying: AtomicBool::new(false),
            state_tx,
            state_rx: Mutex::new(Some(state_rx)),
            event_tx,
            event_rx: Mutex::new(Some(event_rx)),
            loops: OnceLock::new(),
        });
        // The library keeps this handler for the life of the process; it reads only `auth`, never the backend.
        lib.set_auth_handler(Some(Arc::new(move |kind: &str| answer_challenge(&auth, kind))));
        b
    }

    fn arc(&self) -> Arc<AdamplayBackend> {
        self.me.upgrade().expect("the backend is alive while a method runs")
    }

    /// `enter`: registers one call into the C library. `gen` is the generation the caller's state (key contexts) belongs
    /// to, or 0 for a call that carries none.
    fn enter(&self, generation: u64) -> Result<Leave> {
        let mut g = lock(&self.st);
        if !g.running || (generation != 0 && generation != g.generation) {
            return Err(BackendStopped.into());
        }
        g.active += 1;
        Ok(Leave(self.arc()))
    }

    fn current_gen(&self) -> u64 {
        lock(&self.st).generation
    }

    /// `quiesce`: refuses new calls at once and waits (bounded) for the ones already inside to finish. Reports whether
    /// everything drained in time.
    fn quiesce(&self, timeout: Duration) -> bool {
        self.stop_epoch.fetch_add(1, Ordering::SeqCst); // before taking the lock: a start holds it for a whole sign-in
        let end = Instant::now() + timeout;
        let mut g = lock(&self.st);
        g.running = false;
        while g.active > 0 {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            g = self.drain_cv.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }

    fn emit_state(&self, state: DrmState, msg: &str) {
        let snapshot = DrmSnapshot {
            state,
            timestamp: OffsetDateTime::now_utc(),
            message: msg.to_owned(),
            ..Default::default()
        };
        let _ = self.event_tx.try_send(DrmEvent {
            snapshot,
            intentional: false,
        });
    }

    fn emit_fairplay_ready(&self) {
        self.emit_state(
            DrmState {
                process: ProcessState::Running,
                manager: ManagerState::Ready,
                fairplay: FairPlayState::Ready,
                recovery: RecoveryState::Idle,
                ..Default::default()
            },
            "hybris FairPlay ready",
        );
    }

    /// One thread for the process: several would leak and could deliver state changes out of order.
    fn start_state_loop(&self) {
        self.loops.get_or_init(|| {
            let Some(rx) = lock(&self.state_rx).take() else { return };
            let events = self.event_tx.clone();
            let up = self.hybris_up.clone();
            std::thread::spawn(move || {
                for state in rx {
                    // RUNNING also maps to FairPlayReady and logged in, which need hybris_fairplay_init to have
                    // succeeded; the snapshot caps them until then.
                    let snapshot =
                        snapshot_for_state_string(&state, up.load(Ordering::SeqCst), OffsetDateTime::now_utc());
                    let _ = events.try_send(DrmEvent {
                        snapshot,
                        intentional: false,
                    });
                }
            });
        });
    }

    fn base_dir_of(&self, cfg: &BackendConfig) -> PathBuf {
        if cfg.base_dir.is_empty() {
            self.drm_dir.join("files")
        } else {
            PathBuf::from(&cfg.base_dir)
        }
    }

    /// `runHybrisInit`: initialises the Android FairPlay path and returns why it is not ready (`Ok` when it is). Errors
    /// about this installation start with the setup prefix. Called from `start` (sign-in) or a background thread
    /// (session reuse), so it never takes the main lock.
    fn run_hybris_init(&self, base_dir: &Path, lib64: &Path, creds: Option<(&str, &str)>, epoch: u64) -> Result<()> {
        // `<linker>/q.so` and the library directory are checked inside `backend_init`: libhybris-core exits the whole
        // process when q.so is missing.
        if let Err(e) = self.lib.backend_init(&self.linker_dir, lib64, None) {
            return Err(match e {
                SetupError::MissingLinker(p) => {
                    setup_error(format!("the Android linker shim is missing ({p}); reinstall Adam"))
                }
                SetupError::MissingLib64(p) => setup_error(format!(
                    "the FairPlay libraries are not installed (looked in {p}); restart Adam to download them, or run scripts/fetch-fairplay-libs.sh"
                )),
                SetupError::Failed(code) => setup_error(format!("the Android runtime could not start (code {code})")),
                other => setup_error(other),
            });
        }
        // Session reuse: the marker gates the init. The Android library creates 4096-byte SQLite stub files during
        // RequestContext::init, so a post-init size check always passes.
        if creds.is_none() && !base_dir.join("session-ready").exists() {
            let _ = fs::remove_file(base_dir.join("MUSIC_TOKEN"));
            return Err(anyhow!(
                "not signed in: no session-ready marker, sign in to enable lossless"
            ));
        }
        let device = match crate::deviceid::device_info(base_dir, &self.device_profile_env) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("[drm] device ID unavailable ({e}); using the shared default");
                String::new()
            }
        };
        if let Err(FairplayError { code, message }) = self.lib.fairplay_init(base_dir, &device, lib64, creds) {
            // Apple's own wording when it gave a reason (wrong password, account locked, ...).
            return Err(if message == "Sign-in cancelled" {
                SignInCancelled.into()
            } else if !message.is_empty() {
                anyhow!(message)
            } else {
                anyhow!("Apple's sign-in did not complete (code {code})")
            });
        }
        if self.stop_epoch.load(Ordering::SeqCst) != epoch {
            // Stopped (sign-out, shutdown, timeout) while this init ran: leave no marker behind for the next start to
            // take for a signed-in session.
            return Err(BackendStopped.into());
        }
        let _ = crate::signin::write_private(&base_dir.join("session-ready"), b"1");
        eprintln!(
            "[drm] hybris: FairPlay ready via Android libraries ({})",
            lib64.display()
        );
        // `enter` takes the main lock, so this waits until `start` has returned.
        let me = self.arc();
        std::thread::spawn(move || me.warm_default_key_context());
        Ok(())
    }

    /// `signIn`: runs the FairPlay sign-in and gives up when `ctx` ends. The native call cannot be interrupted: after a
    /// timeout it finishes in the background and its outcome is only logged.
    fn sign_in(&self, ctx: &Context, base_dir: &Path, lib64: &Path, email: String, password: String) -> Result<()> {
        let epoch = self.stop_epoch.load(Ordering::SeqCst);
        let (actx, acancel) = Context::background().with_cancel();
        *lock(&self.auth.ctx) = Some(actx);
        let (tx, rx) = std::sync::mpsc::channel();
        let me = self.arc();
        let (base, lib64) = (base_dir.to_owned(), lib64.to_owned());
        std::thread::spawn(move || {
            let r = me.run_hybris_init(&base, &lib64, Some((&email, &password)), epoch);
            let _ = tx.send(r);
        });
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(r) => {
                    *lock(&self.auth.ctx) = None;
                    return r;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    if let Err(e) = ctx.check() {
                        // Give up on the sign-in for good: no marker when it finishes, and a pending
                        // verification-code wait ends so the native login can return.
                        self.stop_epoch.fetch_add(1, Ordering::SeqCst);
                        acancel.cancel();
                        std::thread::spawn(move || match rx.recv() {
                            Ok(Err(e)) => eprintln!("[drm] sign-in finished after the timeout: {e}"),
                            Ok(Ok(())) => eprintln!("[drm] sign-in finished after the timeout; restart Adam to use it"),
                            Err(_) => {}
                        });
                        return Err(bad_apple_core::wrap("sign-in timed out", e.into()));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("sign-in ended unexpectedly"));
                }
            }
        }
    }

    /// `warmDefaultKeyContext`: opens the shared prefetch key context under adamID "0" as soon as FairPlay is up. The
    /// first call pays the ~5 s Android class loading, and the library caches the context.
    fn warm_default_key_context(&self) {
        let Ok(_leave) = self.enter(self.current_gen()) else {
            return;
        };
        let t = Instant::now();
        let ok = self.lib.open_kd_ctx("0", DEFAULT_KEY_URI).is_some();
        eprintln!(
            "[drm] FairPlay prefetch key context warmed in {:?} (ok={ok})",
            t.elapsed()
        );
    }
}

/// `answerChallenge`: called (through the library's auth callback) when Apple's sign-in needs input. For a verification
/// code it raises a two-factor challenge and blocks until the user submits it; for a `dialog_choice:` prefix it surfaces
/// the options and returns the chosen button index. `None` (an empty reply) when nothing was entered.
fn answer_challenge(auth: &AuthShared, kind: &str) -> Option<String> {
    let Some(src) = lock(&auth.source).clone() else {
        eprintln!("[drm] Apple asked for auth input ({kind}) but no sign-in form is connected");
        return None;
    };
    let parent = lock(&auth.ctx).clone().unwrap_or_else(Context::background);
    let (ctx, _cancel) = parent.with_timeout(TWO_FACTOR_TIMEOUT);
    if let Some(rest) = kind.strip_prefix("dialog_choice:") {
        // kind = "dialog_choice:<title>\n<btn0>\n<btn1>\n..."
        let (title, buttons) = rest.split_once('\n').unwrap_or((rest, ""));
        let req = AuthChallenge {
            id: 0,
            kind: AuthChallengeType::DialogChoice,
            title: title.to_owned(),
            description: "Choose how to verify your identity.".into(),
            metadata: [("buttons".to_owned(), buttons.to_owned())].into(),
        };
        return match src.challenge(&ctx, &req) {
            Ok(idx) => Some(idx),
            // Not answered: say so, and the native side dismisses the dialog. Answering "0" would pick its first option,
            // which may be "Text code" and send an SMS nobody asked for.
            Err(e) => {
                eprintln!("[drm] dialog choice not answered: {e}");
                None
            }
        };
    }
    if kind != "2fa" {
        return None;
    }
    let req = AuthChallenge {
        id: 0,
        kind: AuthChallengeType::TwoFactor,
        title: "Apple ID verification code".into(),
        description: "Enter the 6-digit code sent to your Apple devices.".into(),
        metadata: [("issuer".to_owned(), "Apple ID".to_owned())].into(),
    };
    match src.challenge(&ctx, &req) {
        Err(e) => {
            eprintln!("[drm] verification code not entered: {e}");
            None
        }
        // Control values pass through without digit-stripping.
        Ok(code) if code == "__resend__" || code == "__cant_devices__" => Some(code),
        Ok(code) => Some(verification_digits(&code)),
    }
}

/// Stale FairPlay key and HTTP-cache stores: an expired persistent key cached in `kvs.sqlitedb` would be returned as if
/// it were valid, and AES-CBC with it produces garbage audio. `accounts` and `cookies` are kept (the Apple ID login).
const STALE_STORES: [&str; 7] = [
    "kvs.sqlitedb",
    "kvs.sqlitedb-wal",
    "kvs.sqlitedb-shm",
    "kvs.db",
    "httpcache.sqlitedb",
    "httpcache.sqlitedb-wal",
    "httpcache.sqlitedb-shm",
];

impl DrmBackend for AdamplayBackend {
    fn start(&self, ctx: &Context, cfg: &BackendConfig) -> Result<()> {
        let has_creds = !cfg.credentials.email.is_empty();
        if has_creds {
            // A session-reuse start may still be loading FairPlay in the background; a sign-in must not drive the same
            // libraries at the same time.
            let done = lock(&self.inner).hybris_init_done.clone();
            if let Some(d) = done {
                d.wait(ctx, None)?;
            }
        }
        let mut g = lock(&self.inner);
        // Only the directories are kept for later: the password must not stay in memory for the life of the process.
        let mut kept = cfg.clone();
        kept.credentials = crate::backend::Credentials::default();
        g.config = kept;
        self.start_state_loop();

        let base_dir = self.base_dir_of(cfg);
        // storeservicescore opens its account database below this directory while constructing RequestContext. Logout
        // removes mpl_db/, so recreate both levels before the library sees the path.
        create_private_dir(&base_dir.join("mpl_db")).map_err(|e| anyhow!("create DRM session directory: {e}"))?;
        let removed: Vec<&str> = STALE_STORES
            .iter()
            .filter(|n| fs::remove_file(base_dir.join("mpl_db").join(n)).is_ok())
            .copied()
            .collect();
        if !removed.is_empty() {
            eprintln!("[drm] cleared stale FairPlay key store: {}", removed.join(", "));
        }

        let tx = self.state_tx.clone();
        let cb: crate::shim::StateCallback = Arc::new(move |s: &str| {
            let _ = tx.try_send(s.to_owned());
        });
        self.shim
            .init(&base_dir.to_string_lossy(), Some(cb))
            .map_err(|e| anyhow!("drm_init failed: {e}"))?;

        let lib64 = base_dir
            .parent()
            .unwrap_or(Path::new(""))
            .join("rootfs")
            .join("system")
            .join("lib64");
        {
            let mut st = lock(&self.st);
            st.running = true;
            st.generation += 1;
        }

        // AAC is ready; ALAC state is determined below.
        self.emit_state(
            DrmState {
                process: ProcessState::Running,
                manager: ManagerState::Ready,
                fairplay: FairPlayState::Unknown,
                recovery: RecoveryState::Idle,
                ..Default::default()
            },
            "native backend initialized (ALAC init pending)",
        );

        if has_creds {
            // Login: run hybris synchronously so the caller can verify the session-ready marker before "login
            // succeeded". It runs even when FairPlay is already up (an expired session, or another account):
            // hybris_fairplay_init then signs in with the new credentials. `inner` is held for all of `start`, so
            // `hybris_ready` is set here, not in `run_hybris_init`.
            if let Err(e) = self.sign_in(
                ctx,
                &base_dir,
                &lib64,
                cfg.credentials.email.clone(),
                cfg.credentials.password.clone(),
            ) {
                // A sign-in that did not complete leaves no half-started backend behind.
                lock(&self.st).running = false;
                self.stop_epoch.fetch_add(1, Ordering::SeqCst);
                self.shim.shutdown();
                return Err(e);
            }
            g.hybris_ready = true;
            self.hybris_up.store(true, Ordering::SeqCst);
            self.emit_fairplay_ready();
        } else if !g.hybris_ready {
            // Session reuse: init in the background so `start` returns at once and AAC plays while hybris loads (~11 s).
            // `dial_cbcs` waits on `hybris_init_done` before opening a connection.
            let done = Done::new();
            g.hybris_init_done = Some(done.clone());
            let epoch = self.stop_epoch.load(Ordering::SeqCst);
            let me = self.arc();
            std::thread::spawn(move || {
                match me.run_hybris_init(&base_dir, &lib64, None, epoch) {
                    Err(e) => eprintln!("[drm] FairPlay not ready, ALAC disabled: {e}"),
                    Ok(()) => {
                        let stopped = {
                            let mut g = lock(&me.inner);
                            let stopped = me.stop_epoch.load(Ordering::SeqCst) != epoch;
                            if !stopped {
                                g.hybris_ready = true;
                                me.hybris_up.store(true, Ordering::SeqCst);
                            }
                            stopped
                        };
                        if !stopped {
                            me.emit_fairplay_ready();
                        }
                    }
                }
                done.finish();
            });
        }
        Ok(())
    }

    fn authenticate(&self, _ctx: &Context) -> Result<()> {
        // Authentication is handled by callbacks; just verify we are running.
        if lock(&self.st).running {
            Ok(())
        } else {
            Err(anyhow!("backend not running"))
        }
    }

    fn stop(&self) -> Result<()> {
        if !self.quiesce(Duration::from_secs(15)) {
            eprintln!("[drm] Stop: calls still inside the DRM library after 15s, shutting down anyway");
        }
        let mut g = lock(&self.inner);
        self.shim.shutdown();
        // FairPlay is no longer ready for this backend: the next start decides again from the session on disk. Safe to
        // repeat: hybris_backend_init returns at once when the runtime is up, and hybris_fairplay_init without
        // credentials only re-checks the session-ready marker, which a sign-out has removed.
        g.hybris_ready = false;
        self.hybris_up.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn running(&self) -> bool {
        lock(&self.st).running
    }

    fn set_auth_source(&self, source: Arc<dyn AuthSource>) {
        *lock(&self.auth.source) = Some(source);
    }

    fn get_m3u8(&self, _ctx: &Context, adam_id: u64) -> Result<String> {
        let _leave = self.enter(0)?;
        // The device library's playlist, from the FairPlay session's lease manager (`hybris_get_hls_url`). It fails while
        // FairPlay is not up, during a lease recovery and when Apple has no asset for the id; the caller then keeps the
        // catalog playlist. `drm_get_hls_url`, the flat API's own entry, stays a stub.
        self.lib
            .hls_url(&adam_id.to_string())
            .ok_or_else(|| anyhow!("failed to get HLS URL for asset {adam_id}"))
    }

    fn get_account(&self, _ctx: &Context) -> Result<AccountInfo> {
        let _leave = self.enter(0)?;
        if let Some(a) = self.shim.get_account() {
            return Ok(a);
        }
        // No credential files: use the web player's token if the engine has one.
        let fb = lock(&self.inner).account_fallback.clone();
        if let Some(fb) = fb {
            let acc = fb();
            if !acc.music_token.is_empty() {
                return Ok(acc);
            }
        }
        Err(anyhow!("failed to get account info"))
    }

    fn get_progressive_mv_url(&self, _ctx: &Context, adam_id: u64) -> Result<(String, String)> {
        let _leave = self.enter(0)?;
        // drm_get_progressive_url is a stub that always fails.
        Err(anyhow!("failed to get progressive URL for asset {adam_id}"))
    }

    fn decrypt_itun_samples(&self, _ctx: &Context, _adam_id: u64, samples: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
        let _leave = self.enter(0)?;
        let mut out = Vec::with_capacity(samples.len());
        for (i, s) in samples.iter().enumerate() {
            if s.is_empty() {
                out.push(Vec::new());
                continue;
            }
            // drm_decrypt_itun is a stub that always returns -1.
            return Err(anyhow!("itun decryption failed for sample {i} with code -1"));
        }
        let _ = &mut out;
        Ok(out)
    }

    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>> {
        let (client, mut server) = net_pipe();
        let generation = self.current_gen(); // key contexts opened below belong to this run of the backend
        let (mut hybris_ready, init_done) = {
            let g = lock(&self.inner);
            (g.hybris_ready, g.hybris_init_done.clone())
        };
        // Still initialising in the background: wait for it, once (about 11 s of Android library loading); the user
        // pressed play on a lossless track while the app was still starting.
        if let (false, Some(d)) = (hybris_ready, init_done) {
            eprintln!("[drm] DialCBCS: hybris init in progress, waiting (up to 60s)");
            match d.wait(ctx, Some(Duration::from_secs(60))) {
                Ok(true) => {}
                Ok(false) => eprintln!("[drm] DialCBCS: hybris init wait timed out, proceeding without ALAC"),
                Err(e) => return Err(e),
            }
            hybris_ready = lock(&self.inner).hybris_ready;
        }
        // ALAC is FairPlay-only: every key, the shared prefetch key included, is opened through getKdContext in
        // libandroidappmusic.so, and samples go through the same decrypt call. There is no fallback.
        let me = self.arc();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut open_key = |adam_id: &str, uri: &str| -> Result<Decrypt> {
                if !hybris_ready {
                    return Err(anyhow!("FairPlay is not ready: cannot open ALAC key {uri}"));
                }
                let leave = me.enter(generation)?;
                // Owned by libandroidappmusic.so (cached per session); never freed here.
                let opened = me.lib.open_kd_ctx(adam_id, uri);
                drop(leave);
                let Some((kctx, epoch)) = opened else {
                    return Err(anyhow!("FairPlay key context failed for adamID={adam_id} uri={uri}"));
                };
                let me2 = me.clone();
                Ok(Box::new(move |sample: &mut [u8]| {
                    if sample.len() < 16 {
                        return Ok(());
                    }
                    let _leave = me2.enter(generation)?;
                    match me2.lib.decrypt(kctx, epoch, sample) {
                        Ok(()) => Ok(()),
                        // A lease refresh freed the context; failing here makes the streaming loop reconnect and open the
                        // key again.
                        Err(DecryptError::Stale) => Err(anyhow!("FairPlay key context invalidated by a lease refresh")),
                        Err(DecryptError::Failed(c)) => {
                            Err(anyhow!("FairPlay decrypt failed (size={}): ret={c}", sample.len()))
                        }
                        Err(DecryptError::TooLarge) => Err(anyhow!("FairPlay decrypt failed: sample too large")),
                    }
                }))
            };
            if let Err(e) = serve_cbcs(&ctx, &mut server, &mut open_key) {
                eprintln!("[drm] CBCS session ended: {e}");
            }
            // `server` drops here, closing the pipe: the client sees EOF.
        });
        Ok(Box::new(client))
    }

    fn set_account_fallback(&self, f: Arc<dyn Fn() -> AccountInfo + Send + Sync>) {
        lock(&self.inner).account_fallback = Some(f);
    }

    /// `RetryFairPlay`: a fresh Media-User-Token arrived from the web player while the backend is running but FairPlay
    /// failed at start time. Writes the token and retries `hybris_fairplay_init` without a full stop/start.
    fn retry_fairplay(&self, mut_token: &str) {
        if self.retrying.swap(true, Ordering::SeqCst) {
            return;
        }
        struct Reset<'a>(&'a AtomicBool);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _reset = Reset(&self.retrying);
        // A stop (sign-out, shutdown) while this retry runs must win: nothing below may mark FairPlay ready or write a token.
        let epoch = self.stop_epoch.load(Ordering::SeqCst);
        let init_done = {
            let g = lock(&self.inner);
            if g.hybris_ready || !self.running() || mut_token.is_empty() {
                return;
            }
            g.hybris_init_done.clone()
        };
        // If the background init is still running, let it finish first.
        if let Some(d) = init_done {
            let _ = d.wait(&Context::background(), Some(Duration::from_secs(30)));
            if lock(&self.inner).hybris_ready {
                return;
            }
        }
        let base_dir = {
            let g = lock(&self.inner);
            self.base_dir_of(&g.config)
        };
        // A web token alone is not enough for getPersistentKey: that uses the Apple ID session from mpl_db. Without a
        // real session the retry would report ready while ALAC still fails with "Invalid CKC".
        if self.stop_epoch.load(Ordering::SeqCst) != epoch {
            return;
        }
        if !base_dir.join("session-ready").exists() {
            eprintln!("[drm] RetryFairPlay: session-ready marker absent, skipping (login required for ALAC)");
            return;
        }
        if self.stop_epoch.load(Ordering::SeqCst) != epoch {
            return;
        }
        if crate::signin::write_private(&base_dir.join("MUSIC_TOKEN"), mut_token.as_bytes()).is_ok() {
            eprintln!(
                "[drm] RetryFairPlay: wrote web MUT to MUSIC_TOKEN ({} bytes)",
                mut_token.len()
            );
        }
        let lib64 = base_dir
            .parent()
            .unwrap_or(Path::new(""))
            .join("rootfs")
            .join("system")
            .join("lib64");
        let device =
            crate::deviceid::device_info(&base_dir, &self.device_profile_env).unwrap_or_else(|_| String::new());
        match self.lib.fairplay_init(&base_dir, &device, &lib64, None) {
            Err(e) => eprintln!("[drm] RetryFairPlay: hybris_fairplay_init still failed: ret={}", e.code),
            Ok(()) => {
                let stopped = {
                    let mut g = lock(&self.inner);
                    let stopped = self.stop_epoch.load(Ordering::SeqCst) != epoch;
                    if !stopped {
                        g.hybris_ready = true;
                        self.hybris_up.store(true, Ordering::SeqCst);
                    }
                    stopped
                };
                if stopped {
                    eprintln!("[drm] RetryFairPlay: stopped while the retry ran; not marking FairPlay ready");
                    return;
                }
                self.emit_fairplay_ready();
                eprintln!("[drm] RetryFairPlay: FairPlay ready via web MUT");
            }
        }
    }

    fn in_process(&self) -> bool {
        true
    }

    fn events(&self) -> Receiver<DrmEvent> {
        lock(&self.event_rx).take().unwrap_or_else(|| sync_channel(1).1)
    }
}

fn create_private_dir(p: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().recursive(true).mode(0o700).create(p)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(p)
    }
}

#[cfg(all(test, unix))]
#[path = "adamplay_tests.rs"]
mod tests;

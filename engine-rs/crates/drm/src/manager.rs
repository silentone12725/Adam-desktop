//! `manager.go`, `signout.go` and `identity_change.go`: the DRM coordinator. It owns the backend's lifecycle (start,
//! stop, restart, crash recovery), the authentication flow (sign in, a code, sign out), the session manager, and serves
//! the playback layer through [`DrmProvider`]. It is the only type that knows about the backend.
//!
//! Concurrency, as in Go: `auth_sem` (one slot) is held by every backend start and by a sign-out once the sign-in it
//! aborted has returned; `sign_out_sem` serialises sign-out requests; `gate` (under its own lock, held only for decisions,
//! never across a wait or a backend call) says whether a session may start; `emit_mu` keeps events in order.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::{Canceller, Context};
use time::OffsetDateTime;

use crate::auth::AuthCoordinator;
use crate::backend::{
    AccountInfo, AuthSource, BackendConfig, Credentials, DrmBackend, DrmProvider, NotAuthenticatedError,
};
use crate::identity::IdentityError;
use crate::session::{LogoutScope, SessionManager};
use crate::signin::{SignInCancelled, SignInPausedError, classify_sign_in_error};
use crate::state::*;

/// A backend that stays up this long after a start is healthy, so the next crash starts a fresh restart budget (the
/// budget counts consecutive crash loops, not crashes over the process lifetime).
const CRASH_RESET_WINDOW: Duration = Duration::from_secs(120);

/// `ErrLogoutPending`: a sign-out is running or a pending one could not be completed yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogoutPending;

impl std::fmt::Display for LogoutPending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sign-out in progress or incomplete")
    }
}

impl std::error::Error for LogoutPending {}

/// `ErrSignInRunning`: another sign-in is still in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInRunning;

impl std::fmt::Display for SignInRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a sign-in is already running")
    }
}

impl std::error::Error for SignInRunning {}

/// How the manager responds to backend crashes.
#[derive(Debug, Clone)]
pub struct RestartPolicy {
    /// The most consecutive crash restarts before the manager fails (0: unlimited).
    pub max_crash_restarts: usize,
    /// The wait between successive restarts, indexed by crash count; the last entry is reused.
    pub restart_backoff: Vec<Duration>,
    /// How long a start waits for the backend.
    pub startup_timeout: Duration,
    /// How long a sign-in waits for the backend after authentication completes.
    pub auth_timeout: Duration,
}

impl Default for RestartPolicy {
    fn default() -> RestartPolicy {
        RestartPolicy {
            max_crash_restarts: 5,
            restart_backoff: [1, 2, 5, 10, 30].map(Duration::from_secs).to_vec(),
            startup_timeout: Duration::from_secs(60),
            auth_timeout: Duration::from_secs(7 * 60), // covers the 5-minute wait for a verification code
        }
    }
}

/// Receives every snapshot, to forward to the SSE bus.
pub type EventSink = Arc<dyn Fn(DrmSnapshot) + Send + Sync>;

/// Bounds every wait in a sign-out; a test shortens them.
#[derive(Debug, Clone, Copy)]
pub struct SignOutTiming {
    /// The whole sign-out request.
    pub route: Duration,
    /// Waiting for a sign-in in progress to finish.
    pub auth_wait: Duration,
    /// A start waiting on a pending sign-out's cleanup.
    pub replay_wait: Duration,
}

impl Default for SignOutTiming {
    fn default() -> SignOutTiming {
        SignOutTiming {
            route: Duration::from_secs(45),
            auth_wait: Duration::from_secs(15),
            replay_wait: Duration::from_secs(15),
        }
    }
}

/// What a sign-out reports to the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignOutResult {
    /// "skipped" until the engine can sign out on Apple's servers.
    pub server_sign_out: String,
    /// Set when the sign-out could not finish safely in this process (a sign-in stuck in native code, or a cleanup that
    /// did not finish in time). The request is recorded on disk; the caller answers, then the process exits and the next
    /// one completes the sign-out before any session exists.
    pub restart: bool,
}

/// Whether sessions may be started or reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// No sign-out work.
    Open,
    /// A sign-out request owns the marker and the backend.
    SigningOut,
    /// A pending sign-out on disk is being (or still has to be) completed.
    Replaying,
}

/// The single cleanup pass that may run at a time. Callers that find one running join it.
struct CleanupOp {
    done: Mutex<Option<Option<String>>>,
    cv: Condvar,
}

impl CleanupOp {
    fn new() -> Arc<CleanupOp> {
        Arc::new(CleanupOp {
            done: Mutex::new(None),
            cv: Condvar::new(),
        })
    }

    fn finish(&self, err: Option<String>) {
        *self.done.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
        self.cv.notify_all();
    }

    /// Waits for the pass, up to `wait`; `Err(true)` is a timeout, `Err(false)` a cancelled context.
    fn wait(&self, ctx: &Context, wait: Duration) -> std::result::Result<Option<String>, bool> {
        let deadline = Instant::now() + wait;
        let mut g = self.done.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = g.clone() {
                return Ok(r);
            }
            if ctx.err().is_some() {
                return Err(false);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(true);
            }
            g = self
                .cv
                .wait_timeout(g, left.min(Duration::from_millis(10)))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

/// A one-slot semaphore (a Go channel of capacity one).
#[derive(Default)]
struct Sem {
    held: Mutex<bool>,
    cv: Condvar,
}

impl Sem {
    /// Takes the slot, giving up at the deadline or when the context ends.
    fn acquire(&self, ctx: &Context, wait: Option<Duration>) -> bool {
        let deadline = wait.map(|w| Instant::now() + w);
        let mut g = self.held.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if !*g {
                *g = true;
                return true;
            }
            if ctx.err().is_some() || deadline.is_some_and(|d| Instant::now() >= d) {
                return false;
            }
            g = self
                .cv
                .wait_timeout(g, Duration::from_millis(10))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    fn release(&self) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.cv.notify_one();
    }
}

struct SemGuard<'a>(&'a Sem);

impl Drop for SemGuard<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

struct GateState {
    gate: Gate,
    cleanup: Option<Arc<CleanupOp>>,
}

type WebMut = Arc<dyn Fn() -> String + Send + Sync>;

/// The DRM coordinator.
pub struct DrmManager {
    /// Set once by `shutdown`. From then on the manager state is absorbing at shutting_down: a crash handler or sign-in
    /// already in flight must not flip it back.
    closed: AtomicBool,
    /// `begin_service` has run.
    begun: AtomicBool,
    /// One background backend start at a time when the web session appears.
    warming: AtomicBool,
    /// A sign-in is in progress.
    signing_in: AtomicBool,
    auth_sem: Sem,
    sign_out_sem: Sem,
    gate: Mutex<GateState>,
    timing: Mutex<SignOutTiming>,
    restart_pending: AtomicBool,

    backend: Arc<dyn DrmBackend>,
    session: Arc<SessionManager>,
    auth: Arc<AuthCoordinator>,
    sink: Option<EventSink>,
    cfg: BackendConfig,
    policy: RestartPolicy,
    snapshot: RwLock<DrmSnapshot>,

    crash_count: Mutex<usize>,
    /// Held from snapshot copy to sink so events reach clients in the order the state changed.
    emit_mu: Mutex<()>,
    /// Unix nanoseconds of the last successful backend start.
    last_start: AtomicI64,
    /// When the tokens were last renewed, and whether that worked.
    last_refresh: Mutex<Option<(std::time::Instant, bool)>>,
    shutdown_ctx: Context,
    shutdown_stop: Mutex<Option<Canceller>>,
    /// Returns the current Media-User-Token from the web player session.
    web_mut: Mutex<Option<WebMut>>,
    /// This manager, for the threads it starts.
    me: std::sync::Weak<DrmManager>,
}

fn now_nanos() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

/// `fmt.Errorf("%w: %v", ErrLogoutPending, err)`.
fn logout_pending(detail: Option<&str>) -> anyhow::Error {
    match detail {
        Some(d) => bad_apple_core::with_text(format!("sign-out in progress or incomplete: {d}"), LogoutPending.into()),
        None => LogoutPending.into(),
    }
}

impl DrmManager {
    /// Creates a manager with the given backend. `sink` receives every snapshot and forwards it to SSE.
    /// Creates the manager and starts it: a sign-out left on disk is completed and the session state is read at once.
    pub fn new(
        backend: Arc<dyn DrmBackend>,
        session: Arc<SessionManager>,
        sink: Option<EventSink>,
        cfg: BackendConfig,
        policy: RestartPolicy,
    ) -> Arc<DrmManager> {
        let m = DrmManager::new_deferred(backend, session, sink, cfg, policy);
        m.begin_service();
        m
    }

    /// Creates the manager without touching the session files: the replay of a sign-out left on disk deletes the account
    /// files, so a process that does not yet own the session (another engine may be running on it) must not do it. The
    /// owner calls [`begin_service`](Self::begin_service) once it holds the session lock.
    pub fn new_deferred(
        backend: Arc<dyn DrmBackend>,
        session: Arc<SessionManager>,
        sink: Option<EventSink>,
        cfg: BackendConfig,
        policy: RestartPolicy,
    ) -> Arc<DrmManager> {
        let (shutdown_ctx, shutdown_stop) = Context::background().with_cancel();
        let m = Arc::new_cyclic(|weak: &std::sync::Weak<DrmManager>| {
            let w = weak.clone();
            let emitter: Arc<dyn Fn(DrmSnapshot) + Send + Sync> = Arc::new(move |snap| {
                if let Some(m) = w.upgrade() {
                    m.merge_and_emit(snap);
                }
            });
            DrmManager {
                closed: AtomicBool::new(false),
                begun: AtomicBool::new(false),
                warming: AtomicBool::new(false),
                signing_in: AtomicBool::new(false),
                auth_sem: Sem::default(),
                sign_out_sem: Sem::default(),
                gate: Mutex::new(GateState {
                    gate: Gate::Open,
                    cleanup: None,
                }),
                timing: Mutex::new(SignOutTiming::default()),
                restart_pending: AtomicBool::new(false),
                backend: backend.clone(),
                session: session.clone(),
                auth: Arc::new(AuthCoordinator::new(Some(emitter))),
                sink,
                cfg,
                policy,
                snapshot: RwLock::new(DrmSnapshot::default()),
                crash_count: Mutex::new(0),
                emit_mu: Mutex::new(()),
                last_start: AtomicI64::new(0),
                last_refresh: Mutex::new(None),
                shutdown_ctx,
                shutdown_stop: Mutex::new(Some(shutdown_stop)),
                web_mut: Mutex::new(None),
                me: weak.clone(),
            }
        });
        let auth: Arc<dyn AuthSource> = m.auth.clone();
        backend.set_auth_source(auth);
        m.set_manager_state(ManagerState::Ready);
        m
    }

    /// Completes a sign-out left on disk, reads the session state and starts watching backend events. It runs once; later
    /// calls do nothing.
    pub fn begin_service(self: &Arc<DrmManager>) {
        if self.begun.swap(true, Ordering::SeqCst) {
            return;
        }
        let m = self.clone();
        let (session, backend) = (m.session.clone(), m.backend.clone());
        // Complete a sign-out left on disk (interrupted, or recorded by the main process) before reading session state,
        // so the next start never shows a stale session. Bounded: if it does not finish in time the gate stays closed and
        // the pass completes in the background.
        let replay = {
            let mut g = m.gate_lock();
            if session.has_pending() {
                Some(m.start_cleanup_locked(&mut g))
            } else {
                None
            }
        };
        if let Some(op) = replay
            && let Err(e) = m.wait_op(&Context::background(), &op, m.timing().replay_wait)
        {
            eprintln!("drm: pending sign-out not complete at start: {e}");
            m.snapshot.write().unwrap_or_else(|e| e.into_inner()).message = "sign-out incomplete".into();
        }
        // Reflect session state at startup so the status shows the right state before any playback request starts the
        // backend.
        let has_session = session.has_session();
        {
            let mut s = m.snapshot.write().unwrap_or_else(|e| e.into_inner());
            if !backend.running() {
                // The backend starts lazily; "stopped" is accurate, "unknown" made a healthy idle engine look broken.
                s.state.process = ProcessState::Stopped;
            }
            if has_session {
                s.state.session = SessionState::Valid;
                s.state.authentication = AuthState::SignedIn;
            } else {
                s.state.session = SessionState::Empty;
                s.state.authentication = AuthState::SignedOut;
            }
        }
        let events = backend.events();
        let weak = Arc::downgrade(&m);
        std::thread::spawn(move || {
            loop {
                match events.recv_timeout(Duration::from_secs(1)) {
                    Ok(ev) => {
                        let Some(m) = weak.upgrade() else { return };
                        m.handle_event(ev);
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if weak.strong_count() == 0 {
                            return;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
    }

    fn gate_lock(&self) -> MutexGuard<'_, GateState> {
        self.gate.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn timing(&self) -> SignOutTiming {
        *self.timing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Shortens the sign-out waits (tests).
    pub fn set_timing(&self, t: SignOutTiming) {
        *self.timing.lock().unwrap_or_else(|e| e.into_inner()) = t;
    }

    pub fn session(&self) -> &Arc<SessionManager> {
        &self.session
    }

    pub fn auth(&self) -> &Arc<AuthCoordinator> {
        &self.auth
    }

    /// The folder that holds this manager's session and device files.
    pub fn base_dir(&self) -> &std::path::Path {
        self.session.base_dir()
    }

    // ── DRMProvider ──

    /// Wires in the media-user-token the web player gives the engine. With it, a profile that only ever signed in on the
    /// web has a session: it is what `ensure_running` and the eager start look for, and what the backend reads when there
    /// are no credential files.
    pub fn set_web_session(&self, f: impl Fn() -> (String, String) + Send + Sync + 'static) {
        let f = Arc::new(f);
        let g = f.clone();
        self.session.set_web_session(move || g());
        self.backend.set_account_fallback(Arc::new(move || {
            let (mut_, sf) = f();
            AccountInfo {
                music_token: mut_,
                storefront_id: sf,
                ..Default::default()
            }
        }));
    }

    /// Registers where the current web Media-User-Token comes from, so `note_web_session` can give the backend a fresh one.
    pub fn set_mut_source(&self, f: impl Fn() -> String + Send + Sync + 'static) {
        *self.web_mut.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
    }

    /// Called when the web player supplies or changes its token. When the app is signed in (session-ready), it reports the
    /// session as valid and, if the backend is not running yet, starts it in the background, or retries FairPlay with the
    /// fresh token. A web token alone does nothing: after a sign-out the page keeps sending it, and it must not sign the
    /// engine back in.
    pub fn note_web_session(&self) {
        if self.closed.load(Ordering::SeqCst) || !self.session.has_session() {
            return;
        }
        // While a sign-in runs (or waits for its code) the page's token says nothing about it: an older session marker must
        // not report "logged in" and close the sign-in sheet early.
        let st = self
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .state
            .authentication;
        let signing_in =
            self.signing_in.load(Ordering::SeqCst) || st == AuthState::Challenging || st == AuthState::SigningIn;
        if !signing_in {
            self.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    session: SessionState::Valid,
                    authentication: AuthState::SignedIn,
                    ..Default::default()
                },
                message: "web session".into(),
                ..Default::default()
            });
        }
        // If the backend is already running but FairPlay init failed earlier (an eager start before the page loaded),
        // retry with the fresh token now.
        if self.backend.running() {
            let src = self.web_mut.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(src) = src {
                let mut_ = src();
                if !mut_.is_empty() {
                    let b = self.backend.clone();
                    std::thread::spawn(move || b.retry_fairplay(&mut_));
                }
            }
            return;
        }
        if self.warming.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(m) = self.me.upgrade() else { return };
        std::thread::spawn(move || {
            if let Err(e) = m.ensure_running(&m.shutdown_ctx.clone()) {
                eprintln!("drm: starting after web session failed: {e}");
            }
            m.warming.store(false, Ordering::SeqCst);
        });
    }

    /// Renews the account's tokens through the running backend, after Apple refused the saved one. Callers that arrive
    /// together share one renewal, and its result stands for a minute. Never starts the backend, never signs in.
    pub fn refresh_tokens(&self) -> bool {
        let mut last = self.last_refresh.lock().unwrap_or_else(|e| e.into_inner());
        if self.gate_lock().gate == Gate::SigningOut || self.session.has_pending() || !self.backend.running() {
            return false;
        }
        if let Some((at, ok)) = *last
            && at.elapsed() < std::time::Duration::from_secs(60)
        {
            return ok;
        }
        let ok = self
            .backend
            .refresh_tokens()
            .inspect_err(|e| eprintln!("drm: token renewal: {e}"))
            .is_ok();
        *last = Some((std::time::Instant::now(), ok));
        ok
    }

    /// Auto-starts the backend (the session-reuse path) if it is not running. `NotAuthenticatedError` if there is no
    /// session. Never authenticates: that is `authenticate`'s job.
    pub(crate) fn ensure_running(&self, ctx: &Context) -> Result<()> {
        // The gate first, even for a running backend: once a sign-out has begun no DRM operation may reuse the session.
        let (signing_out, clear) = {
            let g = self.gate_lock();
            (
                g.gate == Gate::SigningOut,
                g.gate == Gate::Open && g.cleanup.is_none() && !self.session.has_pending(),
            )
        };
        if signing_out {
            return Err(LogoutPending.into());
        }
        if clear && self.backend.running() {
            return Ok(());
        }
        self.start_guarded(ctx, true, |ctx| {
            if self.backend.running() {
                return Ok(());
            }
            // A request still in flight when the engine shuts down must not load the libraries again behind its back:
            // nothing would stop that backend, and the session lock is let go right after.
            if self.closed.load(Ordering::SeqCst) {
                return Err(anyhow!("the engine is shutting down"));
            }
            if !self.session.has_session() {
                return Err(NotAuthenticatedError.into());
            }
            let (start_ctx, _cancel) = ctx.with_timeout(self.policy.startup_timeout);
            if let Err(e) = self.backend.start(&start_ctx, &self.cfg) {
                self.merge_and_emit(DrmSnapshot {
                    state: DrmState {
                        manager: ManagerState::Failed,
                        process: ProcessState::Failed,
                        authentication: AuthState::Failed,
                        fairplay: FairPlayState::Failed,
                        session: SessionState::Expired,
                        ..Default::default()
                    },
                    message: format!("session restore failed: {e}"),
                    ..Default::default()
                });
                return Err(e);
            }
            self.last_start.store(now_nanos(), Ordering::SeqCst);
            // The session DB is present: reflect that at once so the UI shows the right state without waiting for an event.
            self.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    session: SessionState::Valid,
                    authentication: AuthState::SignedIn,
                    ..Default::default()
                },
                message: "session reuse — mpl_db present".into(),
                ..Default::default()
            });
            Ok(())
        })
    }

    /// The only way a backend start runs: it holds `auth_sem` for the whole start, and starts only once the sign-out gate
    /// is open (replaying a pending sign-out first when `replay` is set). A start that passed the gate just before a
    /// sign-out closed it still holds `auth_sem`, so that sign-out waits for it.
    fn start_guarded(&self, ctx: &Context, replay: bool, start: impl FnOnce(&Context) -> Result<()>) -> Result<()> {
        if !self.auth_sem.acquire(ctx, None) {
            return Err(anyhow!(
                "{}",
                ctx.err().map_or_else(|| "context ended".to_string(), |e| e.to_string())
            ));
        }
        let _slot = SemGuard(&self.auth_sem);
        self.await_clear_gate(ctx, replay)?;
        start(ctx)
    }

    // ── authentication ──

    /// `Authenticate`: stores the credentials and starts the backend. Authentication is challenge-driven: if the library
    /// needs credentials it asks, and the coordinator returns the stored values at once. The manager never decides
    /// "should we authenticate?"; that belongs to the backend.
    pub fn authenticate(&self, ctx: &Context, creds: Credentials) -> Result<()> {
        // One sign-in at a time: a second request would queue behind the first and then send another attempt to Apple,
        // which counts toward its limit on wrong passwords.
        if self.signing_in.swap(true, Ordering::SeqCst) {
            return Err(SignInRunning.into());
        }
        let _flag = scopeguard(|| self.signing_in.store(false, Ordering::SeqCst));
        if let Some(until) = self.session.sign_in_paused_until() {
            return Err(SignInPausedError { until }.into());
        }
        let err = self.start_guarded(ctx, true, |ctx| self.authenticate_locked(ctx, &creds));
        if let Err(e) = &err
            && bad_apple_core::is::<LogoutPending>(e)
        {
            self.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    authentication: AuthState::Failed,
                    ..Default::default()
                },
                message: "Finish signing out first, then sign in again.".into(),
                ..Default::default()
            });
        }
        err
    }

    fn authenticate_locked(&self, ctx: &Context, creds: &Credentials) -> Result<()> {
        self.auth.set_credentials(creds.clone()); // stored in the coordinator; used if challenged
        let _clear = scopeguard(|| self.auth.clear_credentials());
        self.set_manager_state(ManagerState::Initializing);
        // Replace the previous attempt's outcome right away: a client that polls (or reconnects) must not read an earlier
        // failure as this attempt's result.
        self.merge_and_emit(DrmSnapshot {
            state: DrmState {
                authentication: AuthState::SigningIn,
                ..Default::default()
            },
            message: "signing in".into(),
            ..Default::default()
        });
        let (login_ctx, _cancel) = ctx.with_timeout(self.policy.auth_timeout);
        // Stop any running backend first so the fresh start gets a clean slate.
        if self.backend.running() {
            let _ = self.backend.stop();
        }
        // Credentials go in the config for this one start; never in `self.cfg`, so crash restarts reuse the session.
        let mut login_cfg = self.cfg.clone();
        login_cfg.credentials = creds.clone();
        if let Err(auth_err) = self.backend.start(&login_ctx, &login_cfg) {
            if bad_apple_core::is::<SignInCancelled>(&auth_err) {
                // Nobody failed: the code was not given. Back to "signed out", without a failure.
                self.set_manager_state(ManagerState::Ready);
                self.merge_and_emit(DrmSnapshot {
                    state: DrmState {
                        authentication: AuthState::SignedOut,
                        ..Default::default()
                    },
                    message: "sign-in cancelled".into(),
                    ..Default::default()
                });
                return Err(bad_apple_core::wrap("authenticate", auth_err));
            }
            self.set_manager_state(ManagerState::Failed);
            if !creds.email.is_empty() {
                let f = classify_sign_in_error(&auth_err.to_string());
                self.session.note_sign_in_outcome(false, &f);
                // The fresh login failed: announce it so the UI shows the error at once instead of timing out.
                self.merge_and_emit(DrmSnapshot {
                    state: DrmState {
                        authentication: AuthState::Failed,
                        ..Default::default()
                    },
                    message: f.message.clone(),
                    failure: Some(f),
                    ..Default::default()
                });
            } else {
                // Nothing to sign in with: do not leave the "signing in" state announced above behind.
                self.merge_and_emit(DrmSnapshot {
                    state: DrmState {
                        authentication: AuthState::SignedOut,
                        ..Default::default()
                    },
                    message: auth_err.to_string(),
                    ..Default::default()
                });
            }
            return Err(bad_apple_core::wrap("authenticate", auth_err));
        }
        if !creds.email.is_empty() {
            self.session.note_sign_in_outcome(true, &classify_sign_in_error(""));
        }
        self.last_start.store(now_nanos(), Ordering::SeqCst);
        let valid = || DrmState {
            session: SessionState::Valid,
            authentication: AuthState::SignedIn,
            ..Default::default()
        };
        if !creds.email.is_empty() {
            // The fresh login succeeded: the session files are now on disk.
            self.merge_and_emit(DrmSnapshot {
                state: valid(),
                message: "login successful".into(),
                ..Default::default()
            });
        } else if self.session.has_session() {
            // A session-reuse restart: reflect the existing session immediately.
            self.merge_and_emit(DrmSnapshot {
                state: valid(),
                message: "session reuse — mpl_db present".into(),
                ..Default::default()
            });
        } else {
            // A restart with no session and nothing to sign in with: signed out, not still signing in.
            self.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    authentication: AuthState::SignedOut,
                    ..Default::default()
                },
                message: "no saved session".into(),
                ..Default::default()
            });
        }
        self.set_manager_state(ManagerState::Ready);
        Ok(())
    }

    /// How long sign-ins stay paused after repeated rejections (zero: not paused).
    pub fn sign_in_paused_for(&self) -> Duration {
        self.session.sign_in_paused_until().map_or(Duration::ZERO, |u| {
            (u - OffsetDateTime::now_utc()).try_into().unwrap_or(Duration::ZERO)
        })
    }

    /// Ends the sign-in in progress without touching any session already on disk: the pending verification-code wait is
    /// dropped and that attempt ends as cancelled. Reports whether a sign-in was running.
    pub fn cancel_sign_in(&self) -> bool {
        if !self.signing_in.load(Ordering::SeqCst) {
            return false;
        }
        self.auth.abort();
        true
    }

    pub fn sign_in_running(&self) -> bool {
        self.signing_in.load(Ordering::SeqCst)
    }

    /// Delivers a challenge reply (a code, a device approval) from the browser.
    pub fn submit_challenge(&self, reply: &str) -> Result<()> {
        self.auth.submit_reply(reply)
    }

    /// `DialCBCS`: auto-starts the backend if a valid session exists, then opens one CBCS decryption connection.
    pub fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>> {
        self.ensure_running(ctx)?;
        self.backend.dial_cbcs(ctx)
    }

    /// Whether CBCS connections are in-process pipes, which lets the decrypt loop skip idle-based reconnects.
    pub fn in_process(&self) -> bool {
        self.backend.in_process()
    }

    /// Stops the backend without clearing the session. Call it on clean server exit so the session DB persists.
    pub fn shutdown(&self) {
        if let Some(c) = self.shutdown_stop.lock().unwrap_or_else(|e| e.into_inner()).take() {
            c.cancel(); // any in-progress crash restart sleep
        }
        self.set_manager_state(ManagerState::ShuttingDown);
        self.closed.store(true, Ordering::SeqCst); // after the state is set: only shutting_down is accepted from here
        // A sign-in blocked on a verification code holds the backend until its challenge ends, and stopping waits for
        // that: end the challenge first, or shutting down hangs until the code times out.
        self.auth.abort();
        crate::notice::dismiss();
        if self.restart_pending.load(Ordering::SeqCst) {
            // A sign-out is waiting for this process to end, possibly because a start is stuck in native code holding the
            // backend: stopping could hang, and the next process completes the sign-out anyway.
            return;
        }
        if self.backend.running() {
            let _ = self.backend.stop();
        }
    }

    /// The current DRM snapshot.
    pub fn status(&self) -> DrmSnapshot {
        self.snapshot.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    // ── events and crash recovery ──

    fn handle_event(&self, ev: crate::events::DrmEvent) {
        // A backend that stopped unexpectedly: apply the restart policy. Not when the stop was planned (a credential
        // relaunch): handling it would race the relaunch.
        if let (true, Some(m)) = (
            ev.snapshot.state.process == ProcessState::Stopped && !ev.intentional,
            self.me.upgrade(),
        ) {
            std::thread::spawn(move || m.handle_crash());
        }
        // The merge applies every non-zero field at once and derives capabilities from the merged state, so the emitted
        // snapshot is self-consistent.
        self.merge_and_emit(ev.snapshot);
    }

    pub(crate) fn handle_crash(&self) {
        // Serialises concurrent crash handlers.
        let mut crash_count = self.crash_count.lock().unwrap_or_else(|e| e.into_inner());
        // If a concurrent handler already restarted the backend, or authenticate started a fresh one, there is nothing to do.
        if self.backend.running() {
            return;
        }
        let last = self.last_start.load(Ordering::SeqCst);
        if last != 0 && now_nanos() - last > CRASH_RESET_WINDOW.as_nanos() as i64 {
            *crash_count = 0; // a healthy run since the last start: not a crash loop
        }
        let count = *crash_count;
        *crash_count += 1;
        if self.policy.max_crash_restarts > 0 && count >= self.policy.max_crash_restarts {
            self.set_manager_state(ManagerState::Failed);
            self.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    manager: ManagerState::Failed,
                    process: ProcessState::Failed,
                    ..Default::default()
                },
                message: format!("backend crashed {count} times; giving up"),
                ..Default::default()
            });
            return;
        }
        let idx = count.min(self.policy.restart_backoff.len().saturating_sub(1));
        let delay = self.policy.restart_backoff.get(idx).copied().unwrap_or(Duration::ZERO);
        self.merge_and_emit(DrmSnapshot {
            state: DrmState {
                process: ProcessState::Stopped,
                ..Default::default()
            },
            message: format!(
                "backend crashed (attempt {}); restarting in {}",
                count + 1,
                go_duration(delay)
            ),
            ..Default::default()
        });
        if self.shutdown_ctx.sleep(delay).is_err() {
            return; // the server is shutting down: abort the restart
        }
        // A crash restart is a start like any other: never during a sign-out, and never to reuse a session a pending
        // sign-out is about to remove.
        let r = self.start_guarded(&self.shutdown_ctx, false, |ctx| {
            if self.backend.running() {
                return Ok(());
            }
            let (ctx, _cancel) = ctx.with_timeout(self.policy.startup_timeout);
            if let Err(e) = self.backend.start(&ctx, &self.cfg) {
                self.merge_and_emit(DrmSnapshot {
                    state: DrmState {
                        manager: ManagerState::Failed,
                        process: ProcessState::Failed,
                        authentication: AuthState::Failed,
                        fairplay: FairPlayState::Failed,
                        session: SessionState::Expired,
                        ..Default::default()
                    },
                    message: format!("restart failed: {e}"),
                    ..Default::default()
                });
                return Err(e);
            }
            self.last_start.store(now_nanos(), Ordering::SeqCst);
            Ok(())
        });
        if let Err(e) = r
            && bad_apple_core::is::<LogoutPending>(&e)
        {
            eprintln!("drm: crash restart skipped during sign-out");
        }
    }

    // ── state helpers ──

    pub(crate) fn set_manager_state(&self, s: ManagerState) {
        if self.closed.load(Ordering::SeqCst) && s != ManagerState::ShuttingDown {
            return;
        }
        self.snapshot.write().unwrap_or_else(|e| e.into_inner()).state.manager = s;
    }

    /// Merges the non-zero fields of `snap` into the current snapshot, updates the timestamp, and forwards it to the sink.
    pub(crate) fn merge_and_emit(&self, snap: DrmSnapshot) {
        let _emit = self.emit_mu.lock().unwrap_or_else(|e| e.into_inner());
        let out = {
            let mut cur = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
            let closed = self.closed.load(Ordering::SeqCst);
            if snap.state.manager != ManagerState::Unknown
                && (!closed || snap.state.manager == ManagerState::ShuttingDown)
            {
                cur.state.manager = snap.state.manager;
            }
            if snap.state.process != ProcessState::Unknown {
                cur.state.process = snap.state.process;
            }
            if snap.state.authentication != AuthState::Unknown {
                cur.state.authentication = snap.state.authentication;
            }
            if snap.state.fairplay != FairPlayState::Unknown {
                cur.state.fairplay = snap.state.fairplay;
            }
            if snap.state.session != SessionState::Unknown {
                cur.state.session = snap.state.session;
            }
            if snap.challenge.is_some() {
                cur.challenge = snap.challenge.clone();
            } else if cur.state.authentication != AuthState::Challenging {
                // Judge by the merged state: an unrelated update (authentication unset) must not erase a challenge that is
                // still waiting for the user.
                cur.challenge = None;
            }
            if snap.failure.is_some() {
                cur.failure = snap.failure.clone();
            } else if snap.state.authentication != AuthState::Unknown && snap.state.authentication != AuthState::Failed
            {
                cur.failure = None;
            }
            // Recovery unknown means the update carries no recovery state.
            if snap.state.recovery != RecoveryState::Unknown {
                cur.state.recovery = snap.state.recovery;
            }
            cur.capabilities = if cur.state.fairplay == FairPlayState::Ready {
                // Capabilities are derived at the snapshot level, not inside the state.
                CapabilityState {
                    cbcs: true,
                    alac: true,
                    atmos: true,
                    hi_res: !self.cfg.disable_hi_res,
                }
            } else {
                // Playback capabilities belong to a ready FairPlay session; a failed or restarting one must not keep
                // advertising them.
                CapabilityState::default()
            };
            cur.timestamp = OffsetDateTime::now_utc();
            cur.message = snap.message;
            cur.clone()
        };
        if let Some(sink) = &self.sink {
            sink(out);
        }
    }

    // ── sign-out gate ──

    /// Starts the one cleanup pass. The caller holds the gate lock. A replay moves the gate to replaying; a sign-out's own
    /// wipe keeps signing-out, and the sign-out decides the state afterwards.
    fn start_cleanup_locked(&self, g: &mut GateState) -> Arc<CleanupOp> {
        let op = CleanupOp::new();
        g.cleanup = Some(op.clone());
        if g.gate != Gate::SigningOut {
            g.gate = Gate::Replaying;
        }
        let Some(m) = self.me.upgrade() else {
            op.finish(Some("the manager is gone".into()));
            return op;
        };
        let op2 = op.clone();
        std::thread::spawn(move || {
            // A pending request may meet a running backend (a backstop written while the engine ran): stop it first, or the
            // library writes the files back. No start can run meanwhile: the gate is closed.
            if m.backend.running() {
                let _ = m.backend.stop();
            }
            let err = m.session.run_pending_pass().err().map(|e| e.to_string());
            {
                let mut g = m.gate_lock();
                g.cleanup = None;
                if err.is_none() && g.gate == Gate::Replaying {
                    g.gate = Gate::Open;
                }
            }
            op2.finish(err);
        });
        op
    }

    /// Waits for a cleanup pass without holding the gate lock.
    fn wait_op(&self, ctx: &Context, op: &CleanupOp, wait: Duration) -> Result<()> {
        match op.wait(ctx, wait) {
            Ok(None) => Ok(()),
            Ok(Some(e)) => Err(logout_pending(Some(&e))),
            Err(true) => Err(LogoutPending.into()),
            Err(false) => Err(anyhow!(
                "{}",
                ctx.err().map_or_else(|| "context ended".to_string(), |e| e.to_string())
            )),
        }
    }

    /// The gate check every start goes through, after the caller took `auth_sem`. It decides under the lock, waits for a
    /// cleanup with the lock released, and returns `Ok` only once the gate is open and no sign-out request is on disk.
    pub(crate) fn await_clear_gate(&self, ctx: &Context, replay: bool) -> Result<()> {
        for _ in 0..3 {
            let op = {
                let mut g = self.gate_lock();
                if g.gate == Gate::SigningOut {
                    return Err(LogoutPending.into());
                } else if let Some(op) = g.cleanup.clone() {
                    op
                } else if self.session.has_pending() {
                    if !replay {
                        return Err(LogoutPending.into());
                    }
                    self.start_cleanup_locked(&mut g)
                } else {
                    g.gate = Gate::Open;
                    return Ok(());
                }
            };
            self.wait_op(ctx, &op, self.timing().replay_wait)?;
        }
        Err(LogoutPending.into())
    }

    /// Whether a sign-out is running or still has to complete.
    pub fn sign_out_pending(&self) -> bool {
        let g = self.gate_lock();
        g.gate != Gate::Open || g.cleanup.is_some() || self.session.has_pending()
    }

    /// Signs the account out: the session ends, Apple's account files go, and the device identity stays, so signing in
    /// again here normally needs no code.
    pub fn logout(&self, ctx: &Context) -> (SignOutResult, Result<()>) {
        self.sign_out_with(ctx, LogoutScope::Account, None)
    }

    /// Signs out and also removes the device identity, like "Deauthorize This Computer": the next sign-in comes from a new
    /// device and asks for a code.
    pub fn forget_device(&self, ctx: &Context) -> (SignOutResult, Result<()>) {
        self.sign_out_with(ctx, LogoutScope::Device, None)
    }

    /// `signOutWith`: a sign-out with a step that runs after the files are wiped and before the gate reopens, so nothing
    /// can start a session between the wipe and the step (a device identity change writes the new identity there).
    pub fn sign_out_with(
        &self,
        ctx: &Context,
        scope: LogoutScope,
        after_wipe: Option<&dyn Fn() -> Result<()>>,
    ) -> (SignOutResult, Result<()>) {
        let res = SignOutResult {
            server_sign_out: "skipped".into(),
            restart: false,
        };
        let timing = self.timing();
        let deadline = Instant::now() + timing.route;
        let left = || deadline.saturating_duration_since(Instant::now());

        // One sign-out request at a time: a second one (Forget This Device right after Sign Out) waits and then runs with
        // its own scope.
        if !self.sign_out_sem.acquire(ctx, Some(left())) {
            return (res, Err(anyhow!("another sign-out is still running")));
        }
        let _so = SemGuard(&self.sign_out_sem);

        // A replay in progress finishes first, so this request's marker is not consumed by a pass that started with a
        // weaker scope.
        let op = self.gate_lock().cleanup.clone();
        if let Some(op) = op
            && let Err(e) = self.wait_op(ctx, &op, left())
            && bad_apple_core::is::<LogoutPending>(&e)
            && left().is_zero()
        {
            return self.restart_path(res, "a pending sign-out did not finish");
        }
        // Close the gate and record the request as one step: a start that checks the gate after this sees signing-out, one
        // that checked before ran its replay before the marker existed.
        {
            let mut g = self.gate_lock();
            let prev = g.gate;
            g.gate = Gate::SigningOut;
            if let Err(e) = self.session.mark_logout_pending(scope) {
                g.gate = prev;
                return (res, Err(anyhow!("record sign-out: {e}")));
            }
        }
        self.set_manager_state(ManagerState::ShuttingDown);

        // End a sign-in waiting for a verification code, then wait for the sign-in to return: nothing may stop the backend
        // or delete files under it.
        self.auth.abort();
        if !self.auth_sem.acquire(ctx, Some(timing.auth_wait.min(left()))) {
            return self.restart_path(res, "a sign-in did not finish");
        }
        let _auth = SemGuard(&self.auth_sem);

        let stop_err = self.backend.stop().err().map(|e| anyhow!("logout stop: {e}"));

        let op = {
            let mut g = self.gate_lock();
            self.start_cleanup_locked(&mut g)
        };
        let clean = match op.wait(&Context::background(), left()) {
            Ok(r) => r,
            Err(_) => return self.restart_path(res, "the sign-out cleanup did not finish in time"),
        };
        let after_err = if clean.is_none() {
            after_wipe.and_then(|f| f().err())
        } else {
            None
        };
        {
            let mut g = self.gate_lock();
            // On a failure the request stays on disk; later starts retry or join the cleanup.
            g.gate = if clean.is_some() { Gate::Replaying } else { Gate::Open };
        }
        if let Some(e) = clean {
            self.set_manager_state(ManagerState::Ready); // the request stays on disk; "shutting down" would stay on show until the next sign-in
            return (res, Err(join_errors(stop_err, Some(anyhow!("clear session: {e}")))));
        }

        // emit_mu only around copy+send: holding it across the backend stop would deadlock with a sign-in blocked on a
        // 2FA challenge.
        {
            let _emit = self.emit_mu.lock().unwrap_or_else(|e| e.into_inner());
            let snap = {
                let mut s = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
                s.state = DrmState {
                    manager: ManagerState::Ready,
                    process: ProcessState::Stopped,
                    authentication: AuthState::SignedOut,
                    fairplay: FairPlayState::Unknown,
                    session: SessionState::Empty,
                    recovery: RecoveryState::Unknown,
                };
                s.capabilities = CapabilityState::default();
                s.challenge = None;
                s.failure = None; // the failure of an earlier sign-in is not part of a signed-out state
                s.clone()
            };
            if let Some(sink) = &self.sink {
                sink(snap);
            }
        }
        (res, join_opt(stop_err, after_err))
    }

    /// Leaves the recorded request for the next process: the gate stays closed here, nothing is stopped or deleted under
    /// native code that may still be running, and the caller answers and then ends the process.
    fn restart_path(&self, mut res: SignOutResult, why: &str) -> (SignOutResult, Result<()>) {
        eprintln!("[drm] sign-out finishes after the engine restarts: {why}");
        self.restart_pending.store(true, Ordering::SeqCst);
        res.restart = true;
        (res, Err(anyhow!("sign-out finishes after the engine restarts: {why}")))
    }

    /// Whether a sign-out needs the process to restart.
    pub fn restart_pending(&self) -> bool {
        self.restart_pending.load(Ordering::SeqCst)
    }

    // ── identity changes ──

    /// Why the device identity cannot change now. It can change only while signed out: not while signed in, signing in,
    /// waiting for a code, or finishing a sign-out.
    pub fn identity_locked(&self) -> Result<(), IdentityError> {
        if self.signing_in.load(Ordering::SeqCst) || !self.account_idle() {
            return Err(IdentityError::Locked);
        }
        Ok(())
    }

    /// Whether the account is signed out and no sign-out work is pending. It does not look at the sign-in flag, so
    /// `change_identity` can set that flag itself first.
    fn account_idle(&self) -> bool {
        match self.status().state.authentication {
            AuthState::Unknown | AuthState::SignedOut | AuthState::Failed => {}
            _ => return false,
        }
        let g = self.gate_lock();
        g.gate == Gate::Open && g.cleanup.is_none() && !self.session.has_pending()
    }

    /// Wipes the device identity (like Forget This Device) and then runs `apply`, all before any session can start, so a
    /// warm start cannot create a new Android ID in between. It refuses unless the account is signed out, and a sign-in
    /// cannot begin while it runs.
    pub fn change_identity(&self, ctx: &Context, apply: &dyn Fn() -> Result<()>) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(anyhow!("the engine is shutting down"));
        }
        if self.signing_in.swap(true, Ordering::SeqCst) {
            // keeps authenticate out until the change is done
            return Err(IdentityError::Locked.into());
        }
        let _flag = scopeguard(|| self.signing_in.store(false, Ordering::SeqCst));
        if !self.account_idle() {
            return Err(IdentityError::Locked.into());
        }
        let (res, err) = self.sign_out_with(ctx, LogoutScope::Device, Some(apply));
        if res.restart {
            return Err(join_errors(
                err.err(),
                Some(anyhow!("the engine must restart to finish this change")),
            ));
        }
        err
    }
}

impl DrmProvider for DrmManager {
    fn get_m3u8(&self, ctx: &Context, adam_id: u64) -> Result<String> {
        self.ensure_running(ctx)?;
        let url = self.backend.get_m3u8(ctx, adam_id)?;
        self.session.record_success();
        Ok(url)
    }

    fn get_account(&self, ctx: &Context) -> Result<AccountInfo> {
        self.ensure_running(ctx)?;
        let info = self.backend.get_account(ctx)?;
        self.session.record_success();
        Ok(info)
    }
}

/// Runs a closure when dropped (Go's `defer`).
struct ScopeGuard<F: FnMut()>(F);

impl<F: FnMut()> Drop for ScopeGuard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

fn scopeguard<F: FnMut()>(f: F) -> ScopeGuard<F> {
    ScopeGuard(f)
}

/// `errors.Join` of two optional errors: `Ok` when neither is set, the messages on separate lines otherwise.
fn join_opt(a: Option<anyhow::Error>, b: Option<anyhow::Error>) -> Result<()> {
    match (a, b) {
        (None, None) => Ok(()),
        (a, b) => Err(join_errors(a, b)),
    }
}

fn join_errors(a: Option<anyhow::Error>, b: Option<anyhow::Error>) -> anyhow::Error {
    match (a, b) {
        (Some(a), Some(b)) => bad_apple_core::with_text(format!("{a}\n{b}"), a),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => anyhow!("unknown error"),
    }
}

/// Go's `time.Duration` text for a restart delay (`1s`, `2.5s`, `500ms`).
fn go_duration(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns == 0 {
        return "0s".into();
    }
    if ns < 1_000 {
        return format!("{ns}ns");
    }
    if ns < 1_000_000 {
        return format!("{}µs", trim_frac(ns as f64 / 1e3));
    }
    if ns < 1_000_000_000 {
        return format!("{}ms", trim_frac(ns as f64 / 1e6));
    }
    let secs = ns as f64 / 1e9;
    let (h, m) = ((secs / 3600.0) as u64, ((secs % 3600.0) / 60.0) as u64);
    let s = secs - (h * 3600 + m * 60) as f64;
    let mut out = String::new();
    if h > 0 {
        out += &format!("{h}h");
    }
    if h > 0 || m > 0 {
        out += &format!("{m}m");
    }
    out + &format!("{}s", trim_frac(s))
}

fn trim_frac(v: f64) -> String {
    let t = format!("{v:.9}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What the tests look at.
#[cfg(test)]
impl DrmManager {
    pub(crate) fn gate_name(&self) -> &'static str {
        match self.gate_lock().gate {
            Gate::Open => "open",
            Gate::SigningOut => "signing_out",
            Gate::Replaying => "replaying",
        }
    }

    pub(crate) fn set_gate_signing_out(&self) {
        self.gate_lock().gate = Gate::SigningOut;
    }

    pub(crate) fn set_last_start_nanos(&self, n: i64) {
        self.last_start.store(n, Ordering::SeqCst);
    }

    pub(crate) fn set_auth_for_test(&self, a: AuthState) {
        self.snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .state
            .authentication = a;
    }

    pub(crate) fn signing_in_for_test(&self) -> bool {
        self.signing_in.load(Ordering::SeqCst)
    }

    pub(crate) fn close_for_test(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    pub(crate) fn set_signing_in_for_test(&self, v: bool) {
        self.signing_in.store(v, Ordering::SeqCst);
    }

    pub(crate) fn stored_credentials(&self) -> Credentials {
        self.auth.stored_for_test()
    }
}

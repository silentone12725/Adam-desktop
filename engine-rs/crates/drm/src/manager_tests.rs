//! Ports of the Go manager tests (`manager_unit_test.go` and friends), run against an in-process mock backend.

use std::fs;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::cbcs::Conn;
use bad_apple_core::context::Context;

use crate::backend::*;
use crate::events::DrmEvent;
use crate::manager::*;
use crate::session::SessionManager;
use crate::state::*;

/// A configurable in-process backend. The zero state is usable; tests set fields as needed.
#[derive(Default)]
pub(crate) struct MockState {
    pub refresh_called: usize,
    pub running: bool,
    pub start_err: Option<String>,
    pub account_resp: AccountInfo,
    pub m3u8_url: String,
    pub emit_on_start: Vec<DrmEvent>,
    pub start_called: usize,
    pub stop_called: usize,
    pub last_start_cfg: Option<BackendConfig>,
    /// Blocks a start until released, to model a sign-in stuck in native code.
    pub start_gate: Option<Arc<(Mutex<bool>, std::sync::Condvar)>>,
    /// Makes `stop` fail.
    pub stop_err: Option<String>,
}

pub(crate) struct MockBackend {
    pub st: Mutex<MockState>,
    tx: SyncSender<DrmEvent>,
    rx: Mutex<Option<Receiver<DrmEvent>>>,
}

impl MockBackend {
    pub fn new() -> Arc<MockBackend> {
        let (tx, rx) = sync_channel(64);
        Arc::new(MockBackend {
            st: Mutex::default(),
            tx,
            rx: Mutex::new(Some(rx)),
        })
    }

    pub fn emit(&self, ev: DrmEvent) {
        let _ = self.tx.try_send(ev);
    }

    pub fn set_running(&self, r: bool) {
        self.st.lock().unwrap().running = r;
    }

    pub fn start_called(&self) -> usize {
        self.st.lock().unwrap().start_called
    }

    pub fn stop_called(&self) -> usize {
        self.st.lock().unwrap().stop_called
    }
}

impl DrmBackend for MockBackend {
    fn refresh_tokens(&self) -> Result<()> {
        // Long enough for the other callers to arrive while this renewal runs.
        std::thread::sleep(std::time::Duration::from_millis(100));
        self.st.lock().unwrap().refresh_called += 1;
        Ok(())
    }

    fn start(&self, _ctx: &Context, cfg: &BackendConfig) -> Result<()> {
        let (err, evs, gate) = {
            let mut s = self.st.lock().unwrap();
            s.start_called += 1;
            s.last_start_cfg = Some(cfg.clone());
            (s.start_err.clone(), s.emit_on_start.clone(), s.start_gate.clone())
        };
        if let Some(g) = gate {
            let (m, cv) = &*g;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        }
        if let Some(e) = err {
            return Err(anyhow!("{e}"));
        }
        self.st.lock().unwrap().running = true;
        for ev in evs {
            let _ = self.tx.try_send(ev);
        }
        Ok(())
    }

    fn authenticate(&self, _ctx: &Context) -> Result<()> {
        self.st.lock().unwrap().running = true;
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        let mut s = self.st.lock().unwrap();
        s.running = false;
        s.stop_called += 1;
        s.stop_err.clone().map_or(Ok(()), |e| Err(anyhow!("{e}")))
    }

    fn running(&self) -> bool {
        self.st.lock().unwrap().running
    }

    fn set_auth_source(&self, _source: Arc<dyn AuthSource>) {}

    fn get_m3u8(&self, _ctx: &Context, _adam_id: u64) -> Result<String> {
        Ok(self.st.lock().unwrap().m3u8_url.clone())
    }

    fn get_account(&self, _ctx: &Context) -> Result<AccountInfo> {
        Ok(self.st.lock().unwrap().account_resp.clone())
    }

    fn dial_cbcs(&self, _ctx: &Context) -> Result<Box<dyn Conn>> {
        Err(anyhow!("mock: DialCBCS not implemented"))
    }

    fn events(&self) -> Receiver<DrmEvent> {
        // taken once; a second manager on the same backend gets a closed channel
        self.rx.lock().unwrap().take().unwrap_or_else(|| sync_channel(1).1)
    }
}

pub(crate) fn policy() -> RestartPolicy {
    RestartPolicy {
        max_crash_restarts: 3,
        restart_backoff: vec![Duration::from_millis(10), Duration::from_millis(20)],
        startup_timeout: Duration::from_secs(5),
        auth_timeout: Duration::from_secs(10),
    }
}

/// A manager over `backend` and a temp folder.
pub(crate) fn new_unit_manager(backend: &Arc<MockBackend>) -> (Arc<DrmManager>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let session = Arc::new(SessionManager::new(dir.path()));
    let cfg = BackendConfig {
        base_dir: dir.path().to_string_lossy().into_owned(),
        ..Default::default()
    };
    (DrmManager::new(backend.clone(), session, None, cfg, policy()), dir)
}

pub(crate) fn manager_over(backend: &Arc<MockBackend>, dir: &Path, p: RestartPolicy) -> Arc<DrmManager> {
    let cfg = BackendConfig {
        base_dir: dir.to_string_lossy().into_owned(),
        ..Default::default()
    };
    DrmManager::new(backend.clone(), Arc::new(SessionManager::new(dir)), None, cfg, p)
}

/// Writes a minimal session so `has_session` is true.
pub(crate) fn make_session(dir: &Path) {
    fs::create_dir_all(dir.join("mpl_db")).unwrap();
    fs::write(dir.join("mpl_db/accounts.sqlitedb"), "mock_session").unwrap();
    // the backend writes this once FairPlay init succeeds; it is what `has_session` checks
    fs::write(dir.join("session-ready"), "1").unwrap();
}

pub(crate) fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn ev(state: DrmState, message: &str, intentional: bool) -> DrmEvent {
    DrmEvent {
        snapshot: DrmSnapshot {
            state,
            message: message.into(),
            ..Default::default()
        },
        intentional,
    }
}

fn ctx() -> Context {
    Context::background()
}

#[test]
fn the_initial_state_reflects_the_session_on_disk() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    let s = m.status();
    assert_eq!(
        (s.state.session, s.state.authentication),
        (SessionState::Empty, AuthState::SignedOut),
        "no session: empty and signed out, not unknown"
    );
    assert_eq!(s.state.process, ProcessState::Stopped);

    let dir = tempfile::tempdir().unwrap();
    make_session(dir.path());
    let m = manager_over(&MockBackend::new(), dir.path(), policy());
    let s = m.status();
    assert_eq!(
        (s.state.session, s.state.authentication),
        (SessionState::Valid, AuthState::SignedIn)
    );
}

#[test]
fn a_session_reuse_start_reports_the_session_valid() {
    let backend = MockBackend::new();
    backend.st.lock().unwrap().emit_on_start = vec![ev(
        DrmState {
            process: ProcessState::Running,
            fairplay: FairPlayState::Ready,
            session: SessionState::Valid,
            authentication: AuthState::SignedIn,
            ..Default::default()
        },
        "session reuse",
        false,
    )];
    backend.st.lock().unwrap().account_resp = AccountInfo {
        storefront_id: "143441".into(),
        music_token: "tok".into(),
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    make_session(dir.path());
    let m = manager_over(&backend, dir.path(), policy());
    let info = m.get_account(&ctx()).unwrap();
    assert_eq!(info.storefront_id, "143441");
    wait_until("the session to be valid", || {
        m.status().state.session == SessionState::Valid
    });
    assert_eq!(m.status().state.authentication, AuthState::SignedIn);
}

#[test]
fn callers_that_arrive_together_share_one_token_renewal() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    assert!(!m.refresh_tokens(), "a stopped backend is not started for this");
    backend.set_running(true);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| assert!(m.refresh_tokens()));
        }
    });
    assert_eq!(backend.st.lock().unwrap().refresh_called, 1);
    assert_eq!(backend.start_called(), 0);
}

#[test]
fn a_backend_start_error_reaches_the_caller() {
    let backend = MockBackend::new();
    backend.st.lock().unwrap().start_err = Some("mock: binary not found".into());
    let dir = tempfile::tempdir().unwrap();
    make_session(dir.path());
    let m = manager_over(&backend, dir.path(), policy());
    assert!(m.get_account(&ctx()).is_err());
    assert_eq!(m.status().state.manager, ManagerState::Failed);
}

#[test]
fn authenticate_stops_a_running_backend_and_forwards_the_credentials() {
    let backend = MockBackend::new();
    backend.set_running(true);
    let (m, _d) = new_unit_manager(&backend);
    let _ = m.authenticate(
        &ctx(),
        Credentials {
            email: "test@example.com".into(),
            password: "hunter2".into(),
            unattended: false,
        },
    );
    assert!(
        backend.stop_called() > 0,
        "a running backend is stopped before the fresh start"
    );
    let cfg = backend.st.lock().unwrap().last_start_cfg.clone().unwrap();
    assert_eq!(
        (cfg.credentials.email.as_str(), cfg.credentials.password.as_str()),
        ("test@example.com", "hunter2")
    );
}

#[test]
fn logout_resets_the_state_and_removes_the_session() {
    let backend = MockBackend::new();
    backend.set_running(true);
    let dir = tempfile::tempdir().unwrap();
    make_session(dir.path());
    let m = manager_over(&backend, dir.path(), RestartPolicy::default());
    let (_, r) = m.logout(&ctx());
    r.unwrap();
    let s = m.status();
    assert_eq!(
        (s.state.authentication, s.state.session, s.state.process),
        (AuthState::SignedOut, SessionState::Empty, ProcessState::Stopped)
    );
    assert!(
        !dir.path().join("mpl_db/accounts.sqlitedb").exists(),
        "mpl_db must be removed after logout"
    );
}

#[test]
fn capabilities_follow_fairplay_and_logout_clears_them() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    backend.emit(ev(
        DrmState {
            fairplay: FairPlayState::Ready,
            ..Default::default()
        },
        "fair play ready",
        false,
    ));
    wait_until("capabilities", || m.status().capabilities.cbcs);
    let c = m.status().capabilities;
    assert!(c.cbcs && c.alac && c.atmos && c.hi_res);
    backend.set_running(true);
    m.logout(&ctx()).1.unwrap();
    assert_eq!(m.status().capabilities, CapabilityState::default());
}

#[test]
fn hi_res_can_be_switched_off_by_the_embedder() {
    let backend = MockBackend::new();
    let dir = tempfile::tempdir().unwrap();
    let cfg = BackendConfig {
        base_dir: dir.path().to_string_lossy().into_owned(),
        disable_hi_res: true,
        ..Default::default()
    };
    let m = DrmManager::new(
        backend.clone(),
        Arc::new(SessionManager::new(dir.path())),
        None,
        cfg,
        RestartPolicy::default(),
    );
    backend.emit(ev(
        DrmState {
            fairplay: FairPlayState::Ready,
            ..Default::default()
        },
        "",
        false,
    ));
    wait_until("capabilities", || m.status().capabilities.cbcs);
    let c = m.status().capabilities;
    assert!(c.alac && c.cbcs && !c.hi_res);
}

#[test]
fn a_challenge_stays_only_while_the_state_is_challenging() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    let challenge = AuthChallenge {
        id: 0,
        kind: AuthChallengeType::TwoFactor,
        title: "2FA".into(),
        description: String::new(),
        metadata: Default::default(),
    };
    backend.emit(DrmEvent {
        snapshot: DrmSnapshot {
            state: DrmState {
                authentication: AuthState::Challenging,
                ..Default::default()
            },
            challenge: Some(challenge),
            ..Default::default()
        },
        intentional: false,
    });
    wait_until("the challenge", || {
        m.status().state.authentication == AuthState::Challenging
    });
    assert!(m.status().challenge.is_some());
    backend.emit(ev(
        DrmState {
            authentication: AuthState::SignedIn,
            ..Default::default()
        },
        "",
        false,
    ));
    wait_until("signed in", || m.status().state.authentication == AuthState::SignedIn);
    assert!(m.status().challenge.is_none());
}

#[test]
fn a_crash_restarts_the_backend_and_too_many_give_up() {
    let backend = MockBackend::new();
    let dir = tempfile::tempdir().unwrap();
    make_session(dir.path());
    let mut p = policy();
    p.max_crash_restarts = 2;
    p.restart_backoff = vec![Duration::from_millis(5)];
    let m = manager_over(&backend, dir.path(), p);
    let crash = || {
        ev(
            DrmState {
                process: ProcessState::Stopped,
                ..Default::default()
            },
            "crash",
            false,
        )
    };
    for i in 0..=2 {
        backend.set_running(false);
        backend.emit(crash());
        if i < 2 {
            wait_until("a restart", || backend.st.lock().unwrap().running);
        }
    }
    wait_until("the manager to fail", || {
        m.status().state.manager == ManagerState::Failed
    });
    assert_eq!(backend.start_called(), 2, "two restarts, then it gives up");
}

#[test]
fn an_intentional_stop_is_not_a_crash() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    backend.set_running(true);
    backend.emit(ev(
        DrmState {
            process: ProcessState::Stopped,
            ..Default::default()
        },
        "",
        true,
    ));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(backend.start_called(), 0);
    assert_ne!(m.status().state.manager, ManagerState::Failed);
}

#[test]
fn without_a_session_nothing_starts() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    assert!(m.get_account(&ctx()).is_err() && m.get_m3u8(&ctx(), 12345).is_err() && m.dial_cbcs(&ctx()).is_err());
    assert_eq!(
        backend.start_called(),
        0,
        "the backend must never start without a session"
    );
    let e = m.get_account(&ctx()).unwrap_err();
    assert!(bad_apple_core::is::<NotAuthenticatedError>(&e), "{e}");
}

#[test]
fn shutdown_is_absorbing() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    m.set_manager_state(ManagerState::ShuttingDown);
    m.set_manager_state(ManagerState::Ready);
    assert_eq!(
        m.status().state.manager,
        ManagerState::Ready,
        "a logout-style transient can return to ready"
    );
    m.shutdown();
    for late in [
        ManagerState::Ready,
        ManagerState::Failed,
        ManagerState::Initializing,
        ManagerState::Disabled,
    ] {
        m.set_manager_state(late);
        m.merge_and_emit(DrmSnapshot {
            state: DrmState {
                manager: late,
                ..Default::default()
            },
            ..Default::default()
        });
        assert_eq!(
            m.status().state.manager,
            ManagerState::ShuttingDown,
            "a late {late} flipped the state"
        );
    }
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            process: ProcessState::Stopped,
            ..Default::default()
        },
        ..Default::default()
    });
    assert_eq!(
        m.status().state.process,
        ProcessState::Stopped,
        "other dimensions still update"
    );
}

#[test]
fn the_session_manager_validity_follows_has_session_and_recorded_successes() {
    let dir = tempfile::tempdir().unwrap();
    let sm = SessionManager::new(dir.path());
    assert!(!sm.has_session(), "an empty profile has no session");
    fs::create_dir_all(dir.path().join("mpl_db")).unwrap();
    fs::write(dir.path().join("mpl_db/accounts.sqlitedb"), vec![0u8; 4096]).unwrap();
    assert!(!sm.has_session(), "a login database alone is not a session");
    fs::write(dir.path().join("session-ready"), "1").unwrap();
    assert!(sm.has_session());
    fs::write(dir.path().join("STOREFRONT_ID"), "143441").unwrap();
    fs::write(dir.path().join("MUSIC_TOKEN"), "tok").unwrap();
    assert!(
        !sm.is_session_valid(&ctx(), None),
        "no success recorded and no live check"
    );
    sm.record_success();
    assert!(sm.is_session_valid(&ctx(), None));
    sm.clear_session().unwrap();
    make_session(dir.path());
    fs::write(dir.path().join("STOREFRONT_ID"), "143441").unwrap();
    fs::write(dir.path().join("MUSIC_TOKEN"), "tok").unwrap();
    assert!(!sm.is_session_valid(&ctx(), None), "a clear resets the success clock");
}

#[test]
fn every_state_has_a_name_and_zero_is_unknown() {
    assert_eq!(
        (
            ProcessState::Unknown.as_str(),
            AuthState::Unknown.as_str(),
            SessionState::Unknown.as_str(),
            ManagerState::Unknown.as_str()
        ),
        ("unknown", "unknown", "unknown", "unknown")
    );
    for n in [
        ManagerState::Disabled.as_str(),
        ManagerState::ShuttingDown.as_str(),
        AuthState::Challenging.as_str(),
        RecoveryState::Refreshing.as_str(),
        FairPlayState::Initializing.as_str(),
    ] {
        assert!(!n.is_empty());
    }
}

// ── sign-out (logout_test.go) ──

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::session::FileHooks;

type StartFn = Arc<dyn Fn(&Context, &FakeBackend) -> Result<()> + Send + Sync>;

/// Behaves like the real backend where sign-out depends on it: `start` holds the backend lock (a sign-in waiting for a
/// code keeps it), `stop` needs it.
pub(crate) struct FakeBackend {
    lock: Mutex<()>,
    running: AtomicBool,
    pub starts: AtomicUsize,
    pub stops: AtomicUsize,
    auth: Mutex<Option<Arc<dyn AuthSource>>>,
    pub start_fn: Mutex<Option<StartFn>>,
    stop_err: Mutex<Option<String>>,
    rx: Mutex<Option<Receiver<DrmEvent>>>,
    tx: SyncSender<DrmEvent>,
}

impl FakeBackend {
    fn new() -> Arc<FakeBackend> {
        let (tx, rx) = sync_channel(16);
        Arc::new(FakeBackend {
            lock: Mutex::new(()),
            running: AtomicBool::new(false),
            starts: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            auth: Mutex::new(None),
            start_fn: Mutex::new(None),
            stop_err: Mutex::new(None),
            rx: Mutex::new(Some(rx)),
            tx,
        })
    }

    fn emit(&self, ev: DrmEvent) {
        let _ = self.tx.try_send(ev);
    }

    fn challenge(&self, ctx: &Context, req: AuthChallenge) -> Result<String> {
        let a = self.auth.lock().unwrap().clone().expect("auth source set");
        a.challenge(ctx, &req)
    }
}

impl DrmBackend for FakeBackend {
    fn start(&self, ctx: &Context, _cfg: &BackendConfig) -> Result<()> {
        let _g = self.lock.lock().unwrap();
        self.starts.fetch_add(1, Ordering::SeqCst);
        let f = self.start_fn.lock().unwrap().clone();
        if let Some(f) = f {
            f(ctx, self)?;
        }
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn authenticate(&self, _ctx: &Context) -> Result<()> {
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let _g = self.lock.lock().unwrap();
        self.running.store(false, Ordering::SeqCst);
        self.stop_err
            .lock()
            .unwrap()
            .clone()
            .map_or(Ok(()), |e| Err(anyhow!("{e}")))
    }
    fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
    fn set_auth_source(&self, source: Arc<dyn AuthSource>) {
        *self.auth.lock().unwrap() = Some(source);
    }
    fn get_m3u8(&self, _: &Context, _: u64) -> Result<String> {
        Err(anyhow!("unused"))
    }
    fn get_account(&self, _: &Context) -> Result<AccountInfo> {
        Err(anyhow!("unused"))
    }
    fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn Conn>> {
        Err(anyhow!("unused"))
    }
    fn events(&self) -> Receiver<DrmEvent> {
        self.rx.lock().unwrap().take().unwrap_or_else(|| sync_channel(1).1)
    }
}

const FAST: SignOutTiming = SignOutTiming {
    route: Duration::from_secs(2),
    auth_wait: Duration::from_secs(1),
    replay_wait: Duration::from_secs(1),
};

fn fast_policy() -> RestartPolicy {
    RestartPolicy {
        startup_timeout: Duration::from_secs(1),
        auth_timeout: Duration::from_secs(5),
        ..Default::default()
    }
}

fn new_test_manager(dir: &Path, b: &Arc<FakeBackend>) -> Arc<DrmManager> {
    let m = DrmManager::new(
        b.clone(),
        Arc::new(SessionManager::new(dir)),
        None,
        BackendConfig::default(),
        fast_policy(),
    );
    m.set_timing(FAST);
    m
}

const ACCOUNT_NAMES: [&str; 5] = [
    "session-ready",
    "MUSIC_TOKEN",
    "STOREFRONT_ID",
    "drm-state",
    "33F633BF6AC7D676168B84C3594A7941AF2BEC09",
];
const DEVICE_NAMES: [&str; 4] = ["device-id", "adi.pb", "IC-Info.sids", "fsi.pdat"];
const LEGACY: &str = "dc28071e981c439e";

fn write(dir: &Path, name: &str, content: &str) {
    fs::write(dir.join(name), content).unwrap();
}

fn write_signed_in(dir: &Path, device_id: &str) {
    for n in ACCOUNT_NAMES {
        write(dir, n, "x");
    }
    for n in &DEVICE_NAMES[1..] {
        write(dir, n, "x");
    }
    write(dir, "device-id", &format!("{device_id}\n"));
    fs::create_dir_all(dir.join("mpl_db")).unwrap();
    write(dir, "mpl_db/accounts.sqlitedb", "x");
}

fn exists(dir: &Path, name: &str) -> bool {
    dir.join(name).exists()
}

fn assert_gone(dir: &Path, names: &[&str]) {
    for n in names {
        assert!(!exists(dir, n), "{n} survived");
    }
}

fn assert_kept(dir: &Path, names: &[&str]) {
    for n in names {
        assert!(exists(dir, n), "{n} was removed");
    }
}

fn no_requests(dir: &Path) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        assert!(
            !e.file_name().to_string_lossy().starts_with("logout-pending"),
            "sign-out request {:?} left behind",
            e.file_name()
        );
    }
}

fn creds() -> Credentials {
    Credentials {
        email: "a@b.c".into(),
        password: "p".into(),
        unattended: false,
    }
}

fn all(names: &[&str], extra: &[&str]) -> Vec<String> {
    names.iter().chain(extra).map(|s| s.to_string()).collect()
}

fn gone(dir: &Path, v: Vec<String>) {
    assert_gone(dir, &v.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn a_sign_out_keeps_the_device_identity() {
    for id in [LEGACY, "0123456789abcdef"] {
        let dir = tempfile::tempdir().unwrap();
        write_signed_in(dir.path(), id);
        let m = new_test_manager(dir.path(), &FakeBackend::new());
        let (res, r) = m.logout(&ctx());
        r.unwrap();
        assert!(!res.restart && res.server_sign_out == "skipped");
        gone(dir.path(), all(&ACCOUNT_NAMES, &["mpl_db"]));
        assert_kept(dir.path(), &DEVICE_NAMES);
        no_requests(dir.path());
        assert!(
            crate::deviceid::device_info(dir.path(), "").unwrap().ends_with(id),
            "the device ID changed after sign-out"
        );
        assert_eq!(m.gate_name(), "open");
    }
}

#[test]
fn forgetting_the_device_gives_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    m.forget_device(&ctx()).1.unwrap();
    gone(
        dir.path(),
        all(
            &ACCOUNT_NAMES,
            &["mpl_db", "device-id", "adi.pb", "IC-Info.sids", "fsi.pdat"],
        ),
    );
    no_requests(dir.path());
    assert!(!crate::deviceid::device_info(dir.path(), "").unwrap().ends_with(LEGACY));
}

#[test]
fn a_sign_out_during_the_verification_code_wait_returns_promptly_and_completely() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    let (wait_tx, wait_rx) = std::sync::mpsc::channel::<()>();
    let wait_tx = Mutex::new(wait_tx);
    *b.start_fn.lock().unwrap() = Some(Arc::new(move |_, b: &FakeBackend| {
        wait_tx.lock().unwrap().send(()).unwrap();
        b.challenge(
            &Context::background(),
            AuthChallenge {
                id: 0,
                kind: AuthChallengeType::TwoFactor,
                title: String::new(),
                description: String::new(),
                metadata: Default::default(),
            },
        )
        .map(|_| ())
    }));
    let m = new_test_manager(dir.path(), &b);
    let m2 = m.clone();
    let sign_in = std::thread::spawn(move || m2.authenticate(&Context::background(), creds()));
    wait_rx.recv().unwrap();
    wait_until("the challenge", || m.auth().pending());
    let m3 = m.clone();
    let started = Instant::now();
    let done = std::thread::spawn(move || m3.logout(&Context::background()).1);
    done.join().unwrap().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "logout blocked on the pending verification code"
    );
    assert!(sign_in.join().unwrap().is_err(), "the cancelled sign-in must fail");
    gone(dir.path(), all(&ACCOUNT_NAMES, &["mpl_db"]));
    assert_kept(dir.path(), &DEVICE_NAMES);
    assert_eq!(
        m.stored_credentials(),
        Credentials::default(),
        "sign-out must forget the credentials held in memory"
    );
    let st = m.status().state;
    assert_eq!(
        (st.session, st.authentication),
        (SessionState::Empty, AuthState::SignedOut)
    );
}

#[test]
fn a_sign_out_wipes_even_when_stop_fails() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    *b.stop_err.lock().unwrap() = Some("stuck".into());
    let m = new_test_manager(dir.path(), &b);
    assert!(m.logout(&ctx()).1.is_err(), "the stop failure must be reported");
    gone(dir.path(), all(&ACCOUNT_NAMES, &["mpl_db"]));
    no_requests(dir.path());
}

#[test]
fn a_stuck_sign_in_takes_the_restart_path() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = Mutex::new(entered_tx);
    let stuck = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let stuck2 = stuck.clone();
    *b.start_fn.lock().unwrap() = Some(Arc::new(move |_, _| {
        entered_tx.lock().unwrap().send(()).unwrap();
        let (m, cv) = &*stuck2;
        let mut open = m.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        Ok(())
    }));
    let m = new_test_manager(dir.path(), &b);
    m.set_timing(SignOutTiming {
        auth_wait: Duration::from_millis(50),
        ..FAST
    });
    let m2 = m.clone();
    let _sign_in = std::thread::spawn(move || m2.authenticate(&Context::background(), creds()));
    entered_rx.recv().unwrap();

    let (res, r) = m.logout(&ctx());
    assert!(
        r.is_err() && res.restart && m.restart_pending(),
        "want the restart path: {res:?}"
    );
    assert_eq!(
        b.stops.load(Ordering::SeqCst),
        0,
        "stop must be skipped while a start is stuck"
    );
    assert_kept(
        dir.path(),
        &all(&ACCOUNT_NAMES, &["logout-pending"])
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    // the "next process" replays the request when it starts
    let m_next = new_test_manager(dir.path(), &FakeBackend::new());
    let e = m.await_clear_gate(&ctx(), true).unwrap_err();
    assert!(
        bad_apple_core::is::<LogoutPending>(&e),
        "the gate must stay closed in the old process: {e}"
    );
    let (lock, cv) = &*stuck;
    *lock.lock().unwrap() = true;
    cv.notify_all();
    gone(dir.path(), all(&ACCOUNT_NAMES, &["logout-pending"]));
    assert_kept(dir.path(), &DEVICE_NAMES);
    let _ = m_next;
}

#[test]
fn a_stale_marker_is_consumed_before_a_sign_in_and_the_new_session_survives() {
    let dir = tempfile::tempdir().unwrap();
    let b = FakeBackend::new();
    let m = new_test_manager(dir.path(), &b);
    write_signed_in(dir.path(), LEGACY);
    write(dir.path(), "logout-pending", "account"); // appears after construction
    let d = dir.path().to_path_buf();
    *b.start_fn.lock().unwrap() = Some(Arc::new(move |_, _| {
        if exists(&d, "logout-pending") {
            return Err(anyhow!("started with a request still on disk"));
        }
        write(&d, "session-ready", "1");
        Ok(())
    }));
    m.authenticate(&ctx(), creds()).unwrap();
    assert_kept(dir.path(), &["session-ready"]);
    no_requests(dir.path());
}

#[test]
fn a_failed_replay_blocks_sign_in_until_it_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    write(dir.path(), "logout-pending", "account");
    let fail = Arc::new(AtomicBool::new(true));
    let s = Arc::new(SessionManager::new(dir.path()));
    let f2 = fail.clone();
    s.set_hooks(FileHooks {
        remove_all: Arc::new(move |p| {
            if f2.load(Ordering::SeqCst) && p.file_name().is_some_and(|n| n == "mpl_db") {
                return Err(std::io::Error::other("busy"));
            }
            if p.is_dir() {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p).or_else(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
            }
        }),
        ..Default::default()
    });
    let b = FakeBackend::new();
    let m = DrmManager::new(b.clone(), s, None, BackendConfig::default(), fast_policy());
    m.set_timing(FAST);
    assert_eq!(m.status().message, "sign-out incomplete");
    let e = m.authenticate(&ctx(), creds()).unwrap_err();
    assert!(bad_apple_core::is::<LogoutPending>(&e), "{e}");
    assert!(bad_apple_core::is::<LogoutPending>(
        &m.ensure_running(&ctx()).unwrap_err()
    ));
    assert!(
        b.starts.load(Ordering::SeqCst) == 0 && m.stored_credentials() == Credentials::default(),
        "no start and no stored credentials while the sign-out is incomplete"
    );
    assert_kept(dir.path(), &["logout-pending"]);
    fail.store(false, Ordering::SeqCst);
    m.authenticate(&ctx(), creds()).unwrap();
    assert_eq!(
        b.starts.load(Ordering::SeqCst),
        1,
        "the sign-in runs once the sign-out completed"
    );
    no_requests(dir.path());
}

#[test]
fn the_gate_and_the_marker_are_one_step_for_a_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    let m = new_test_manager(dir.path(), &b);
    let (in_write_tx, in_write_rx) = std::sync::mpsc::channel::<()>();
    let in_write_tx = Mutex::new(in_write_tx);
    let proceed = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (p2, once) = (proceed.clone(), Arc::new(AtomicBool::new(false)));
    m.session().set_hooks(FileHooks {
        write_marker: Arc::new(move |path, data| {
            if !once.swap(true, Ordering::SeqCst) {
                in_write_tx.lock().unwrap().send(()).unwrap();
                let (l, cv) = &*p2;
                let mut open = l.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
            }
            std::fs::write(path, data)
        }),
        ..Default::default()
    });
    let m1 = m.clone();
    let logout = std::thread::spawn(move || m1.logout(&Context::background()).1);
    in_write_rx.recv().unwrap();
    let m2 = m.clone();
    let sign_in = std::thread::spawn(move || m2.authenticate(&Context::background(), creds()));
    std::thread::sleep(Duration::from_millis(20));
    let (l, cv) = &*proceed;
    *l.lock().unwrap() = true;
    cv.notify_all();
    let e = sign_in.join().unwrap().unwrap_err();
    assert!(
        bad_apple_core::is::<LogoutPending>(&e),
        "a sign-in during the gate close must be refused, got {e}"
    );
    logout.join().unwrap().unwrap();
    assert_eq!(b.starts.load(Ordering::SeqCst), 0, "no start during the sign-out");
}

#[test]
fn a_second_sign_out_waits_and_runs_its_own_scope() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    let (blocked_tx, blocked_rx) = std::sync::mpsc::channel::<()>();
    let blocked_tx = Mutex::new(blocked_tx);
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (r2, once) = (release.clone(), Arc::new(AtomicBool::new(false)));
    m.session().set_hooks(FileHooks {
        remove_all: Arc::new(move |p| {
            if p.file_name().is_some_and(|n| n == "mpl_db") && !once.swap(true, Ordering::SeqCst) {
                blocked_tx.lock().unwrap().send(()).unwrap();
                let (l, cv) = &*r2;
                let mut open = l.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
            }
            if p.is_dir() {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p).or_else(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
            }
        }),
        ..Default::default()
    });
    let m1 = m.clone();
    let first = std::thread::spawn(move || m1.logout(&Context::background()).1);
    blocked_rx.recv().unwrap();
    let m2 = m.clone();
    let second = std::thread::spawn(move || m2.forget_device(&Context::background()).1);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        fs::read_to_string(dir.path().join("logout-pending")).unwrap(),
        "account",
        "the second request must not touch the marker during the first"
    );
    let (l, cv) = &*release;
    *l.lock().unwrap() = true;
    cv.notify_all();
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();
    assert_gone(dir.path(), &DEVICE_NAMES);
    no_requests(dir.path());
}

#[test]
fn a_backstop_written_during_cleanup_is_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    let (blocked_tx, blocked_rx) = std::sync::mpsc::channel::<()>();
    let blocked_tx = Mutex::new(blocked_tx);
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let (r2, once) = (release.clone(), Arc::new(AtomicBool::new(false)));
    m.session().set_hooks(FileHooks {
        remove_all: Arc::new(move |p| {
            if p.file_name().is_some_and(|n| n == "mpl_db") && !once.swap(true, Ordering::SeqCst) {
                blocked_tx.lock().unwrap().send(()).unwrap();
                let (l, cv) = &*r2;
                let mut open = l.lock().unwrap();
                while !*open {
                    open = cv.wait(open).unwrap();
                }
            }
            if p.is_dir() {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p).or_else(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
            }
        }),
        ..Default::default()
    });
    let m1 = m.clone();
    let done = std::thread::spawn(move || m1.logout(&Context::background()).1);
    blocked_rx.recv().unwrap();
    write(
        dir.path(),
        &format!("logout-pending.backstop-{}", "d".repeat(32)),
        "device",
    );
    let (l, cv) = &*release;
    *l.lock().unwrap() = true;
    cv.notify_all();
    done.join().unwrap().unwrap();
    assert_gone(dir.path(), &DEVICE_NAMES);
    no_requests(dir.path());
    assert_eq!(
        m.gate_name(),
        "open",
        "the gate opens only after the late backstop was completed"
    );
}

#[test]
fn a_backstop_is_recovered_by_the_next_process() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    write(
        dir.path(),
        &format!("logout-pending.backstop-{}", "e".repeat(32)),
        "device",
    );
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    assert_gone(dir.path(), &DEVICE_NAMES);
    no_requests(dir.path());
    assert!(m.status().state.session == SessionState::Empty && m.gate_name() == "open");
}

#[test]
fn a_directory_sync_failure_keeps_the_gate_closed() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    write(dir.path(), "logout-pending", "account");
    let fail = Arc::new(AtomicBool::new(true));
    let s = Arc::new(SessionManager::new(dir.path()));
    let f2 = fail.clone();
    s.set_hooks(FileHooks {
        sync_dir: Arc::new(move |d| {
            if f2.load(Ordering::SeqCst) {
                Err(std::io::Error::other("EIO"))
            } else if cfg!(windows) {
                // A directory cannot be opened for syncing on Windows; the engine skips it there too.
                Ok(())
            } else {
                fs::File::open(d)?.sync_all()
            }
        }),
        ..Default::default()
    });
    let b = FakeBackend::new();
    let m = DrmManager::new(b.clone(), s, None, BackendConfig::default(), fast_policy());
    m.set_timing(FAST);
    assert_eq!(
        m.gate_name(),
        "replaying",
        "the gate must stay closed after a failed sync"
    );
    let e = m.authenticate(&ctx(), creds()).unwrap_err();
    assert!(bad_apple_core::is::<LogoutPending>(&e), "{e}");
    fail.store(false, Ordering::SeqCst);
    m.authenticate(&ctx(), creds()).unwrap();
    assert!(m.gate_name() == "open" && b.starts.load(Ordering::SeqCst) == 1);
}

#[test]
fn a_failed_wipe_leaves_the_sign_out_replaying() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    let fail = Arc::new(AtomicBool::new(true));
    let f2 = fail.clone();
    m.session().set_hooks(FileHooks {
        remove_all: Arc::new(move |p| {
            if f2.load(Ordering::SeqCst) && p.file_name().is_some_and(|n| n == "mpl_db") {
                return Err(std::io::Error::other("busy"));
            }
            if p.is_dir() {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p).or_else(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
            }
        }),
        ..Default::default()
    });
    assert!(m.logout(&ctx()).1.is_err(), "the failed wipe must be reported");
    assert_eq!(m.gate_name(), "replaying");
    fail.store(false, Ordering::SeqCst);
    m.await_clear_gate(&ctx(), true).unwrap();
    no_requests(dir.path());
}

#[test]
fn nothing_starts_during_a_sign_out() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    b.running.store(true, Ordering::SeqCst);
    let m = DrmManager::new(
        b.clone(),
        Arc::new(SessionManager::new(dir.path())),
        None,
        BackendConfig::default(),
        RestartPolicy {
            restart_backoff: vec![Duration::from_millis(1)],
            ..fast_policy()
        },
    );
    m.set_gate_signing_out();
    let e = m.ensure_running(&ctx()).unwrap_err();
    assert!(
        bad_apple_core::is::<LogoutPending>(&e),
        "a running backend must not be reused during sign-out: {e}"
    );
    b.running.store(false, Ordering::SeqCst);
    m.handle_crash();
    assert_eq!(
        b.starts.load(Ordering::SeqCst),
        0,
        "a crash restart must not run during sign-out"
    );
}

#[test]
fn the_marker_cannot_be_recorded_so_nothing_changes() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    let b = FakeBackend::new();
    let m = new_test_manager(dir.path(), &b);
    m.session().set_hooks(FileHooks {
        write_marker: Arc::new(|_, _| Err(std::io::Error::other("disk full"))),
        ..Default::default()
    });
    let before = m.status();
    assert!(
        m.logout(&ctx()).1.is_err(),
        "a sign-out that cannot be recorded must fail"
    );
    assert_eq!(before.state, m.status().state);
    assert_eq!(b.stops.load(Ordering::SeqCst), 0, "the backend must not be stopped");
    assert_kept(
        dir.path(),
        &all(
            &ACCOUNT_NAMES,
            &["mpl_db", "device-id", "adi.pb", "IC-Info.sids", "fsi.pdat"],
        )
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>(),
    );
    assert_eq!(m.gate_name(), "open", "the gate must be restored");
}

#[test]
fn the_crash_budget_counts_only_consecutive_crashes() {
    let b = FakeBackend::new();
    let dir = tempfile::tempdir().unwrap();
    let m = DrmManager::new(
        b.clone(),
        Arc::new(SessionManager::new(dir.path())),
        None,
        BackendConfig::default(),
        RestartPolicy {
            max_crash_restarts: 2,
            restart_backoff: vec![Duration::from_millis(1)],
            startup_timeout: Duration::from_secs(1),
            ..Default::default()
        },
    );
    // a crash loop: each restart "succeeds" but the backend is never running when the next crash is handled
    let restart = |b: &Arc<FakeBackend>| b.running.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        restart(&b);
        m.handle_crash();
    }
    assert_eq!(b.starts.load(Ordering::SeqCst), 2, "two restarts, then failed");
    assert_eq!(m.status().state.manager, ManagerState::Failed);
    // a crash after a long healthy run gets a fresh budget
    m.set_manager_state(ManagerState::Ready);
    m.set_last_start_nanos(1); // the distant past
    restart(&b);
    m.handle_crash();
    assert_eq!(
        b.starts.load(Ordering::SeqCst),
        3,
        "the budget resets after a healthy run"
    );
}

// ── the auth coordinator (auth_test.go, merge_state_test.go, crash_budget_test.go) ──

use std::sync::OnceLock;

use crate::auth::AuthCoordinator;
use crate::signin::{FailureKind, classify_sign_in_error};

fn two_factor() -> AuthChallenge {
    AuthChallenge {
        id: 0,
        kind: AuthChallengeType::TwoFactor,
        title: String::new(),
        description: String::new(),
        metadata: Default::default(),
    }
}

fn challenge_of(kind: AuthChallengeType) -> AuthChallenge {
    AuthChallenge { kind, ..two_factor() }
}

/// A coordinator whose emitter can call back into it.
fn coordinator(f: impl Fn(&AuthCoordinator, DrmSnapshot) + Send + Sync + 'static) -> Arc<AuthCoordinator> {
    let cell: Arc<OnceLock<std::sync::Weak<AuthCoordinator>>> = Arc::default();
    let c2 = cell.clone();
    let a = Arc::new(AuthCoordinator::new(Some(Arc::new(move |s| {
        if let Some(a) = c2.get().and_then(|w| w.upgrade()) {
            f(&a, s);
        }
    }))));
    let _ = cell.set(Arc::downgrade(&a));
    a
}

#[test]
fn the_coordinator_rejects_unsolicited_and_duplicate_replies() {
    let auth = coordinator(|a, s| {
        if s.challenge.is_none() {
            return; // the "answered" update that withdraws the challenge
        }
        a.submit_reply("123456").expect("a reply immediately after the prompt");
        assert!(a.submit_reply("654321").is_err(), "duplicate reply accepted");
    });
    assert!(auth.submit_reply("stale").is_err(), "unsolicited reply accepted");
    for _ in 0..2 {
        assert_eq!(auth.challenge(&ctx(), &two_factor()).unwrap(), "123456");
    }
    assert!(
        auth.submit_reply("stale").is_err(),
        "a completed challenge accepted a reply"
    );
}

#[test]
fn a_cancelled_challenge_does_not_leak_a_reply() {
    let (c, cancel) = ctx().with_cancel();
    let cancel = Arc::new(cancel);
    let auth = coordinator(move |_, _| cancel.cancel());
    assert!(auth.challenge(&c, &two_factor()).is_err());
    assert!(
        auth.submit_reply("123456").is_err(),
        "a cancelled challenge accepted a reply"
    );
}

#[test]
fn an_unattended_sign_in_never_prompts_for_a_code() {
    let announced = Arc::new(AtomicUsize::new(0));
    let a2 = announced.clone();
    let auth = coordinator(move |_, s| {
        if s.challenge.is_some() {
            a2.fetch_add(1, Ordering::SeqCst);
        }
    });
    auth.set_credentials(Credentials {
        email: "a@b.c".into(),
        password: "pw".into(),
        unattended: true,
    });
    assert_eq!(
        auth.challenge(&ctx(), &challenge_of(AuthChallengeType::Credentials))
            .unwrap(),
        "a@b.c\0pw",
        "the password step still works"
    );
    for kind in [AuthChallengeType::TwoFactor, AuthChallengeType::DialogChoice] {
        assert!(
            auth.challenge(&ctx(), &challenge_of(kind)).is_err(),
            "an unattended sign-in was asked for input"
        );
    }
    assert!(announced.load(Ordering::SeqCst) == 0 && !auth.pending());
    // the next, attended sign-in prompts as usual: the flag does not outlive the attempt
    auth.clear_credentials();
    auth.set_credentials(Credentials {
        email: "a@b.c".into(),
        password: "pw".into(),
        unattended: false,
    });
    let a3 = auth.clone();
    std::thread::spawn(move || {
        while !a3.pending() {
            std::thread::yield_now();
        }
        let _ = a3.submit_reply("123456");
    });
    assert_eq!(auth.challenge(&ctx(), &two_factor()).unwrap(), "123456");
    assert_eq!(announced.load(Ordering::SeqCst), 1);
}

#[test]
fn a_challenge_that_ends_is_withdrawn() {
    let (c, cancel) = ctx().with_cancel();
    let cancel = Arc::new(cancel);
    let snaps: Arc<Mutex<Vec<DrmSnapshot>>> = Arc::default();
    let s2 = snaps.clone();
    let auth = coordinator(move |_, s| {
        let prompt = s.challenge.is_some();
        s2.lock().unwrap().push(s);
        if prompt {
            cancel.cancel(); // the wait ends right after the prompt is shown
        }
    });
    assert!(auth.challenge(&c, &two_factor()).is_err());
    let last = snaps.lock().unwrap().last().cloned().unwrap();
    assert!(
        last.challenge.is_none() && last.state.authentication == AuthState::SigningIn,
        "the form was left asking for a code"
    );
}

#[test]
fn an_aborted_sign_in_raises_no_credential_form() {
    let announced = Arc::new(AtomicUsize::new(0));
    let a2 = announced.clone();
    let auth = coordinator(move |_, _| {
        a2.fetch_add(1, Ordering::SeqCst);
    });
    auth.abort();
    assert_eq!(
        auth.challenge(&ctx(), &challenge_of(AuthChallengeType::Credentials))
            .unwrap(),
        "\0"
    );
    assert_eq!(announced.load(Ordering::SeqCst), 0);
}

#[test]
fn a_reply_sent_right_after_the_announcement_is_kept() {
    let auth = coordinator(|a, _| {
        let _ = a.submit_reply("123456"); // the browser answers as soon as it sees the prompt
    });
    let (c, _g) = ctx().with_timeout(Duration::from_secs(1));
    assert_eq!(
        auth.challenge(&c, &two_factor()).unwrap(),
        "123456",
        "the immediate reply was discarded"
    );
}

#[test]
fn a_wrong_verification_code_is_not_a_wrong_password() {
    let f = classify_sign_in_error("The verification code is incorrect.");
    assert_eq!(f.kind, FailureKind::BadCode);
    let dir = tempfile::tempdir().unwrap();
    let s = SessionManager::new(dir.path());
    s.note_sign_in_outcome(false, &f);
    s.note_sign_in_outcome(false, &f);
    assert!(s.sign_in_paused_until().is_none(), "wrong codes paused sign-ins");
}

#[test]
fn cancel_sign_in_only_acts_on_a_running_sign_in() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    assert!(!m.cancel_sign_in(), "cancelled a sign-in that was not running");
    // an idle cancel must not poison the next sign-in's challenges
    m.auth().set_credentials(Credentials {
        email: "a@b.c".into(),
        password: "pw".into(),
        unattended: false,
    });
    assert_eq!(
        m.auth()
            .challenge(&ctx(), &challenge_of(AuthChallengeType::Credentials))
            .unwrap(),
        "a@b.c\0pw"
    );
    m.set_signing_in_for_test(true);
    assert!(m.cancel_sign_in(), "a running sign-in is not cancelled");
    assert!(
        m.auth().challenge(&ctx(), &two_factor()).is_err(),
        "a verification code was still requested after the cancel"
    );
}

#[test]
fn an_unrelated_update_keeps_a_waiting_challenge_and_a_failed_fairplay_clears_capabilities() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            authentication: AuthState::Challenging,
            ..Default::default()
        },
        challenge: Some(two_factor()),
        ..Default::default()
    });
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            process: ProcessState::Running,
            ..Default::default()
        },
        ..Default::default()
    });
    let s = m.status();
    assert!(
        s.challenge.is_some() && s.state.authentication == AuthState::Challenging,
        "the challenge was lost after an unrelated update"
    );
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            authentication: AuthState::SignedIn,
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(
        m.status().challenge.is_none(),
        "the challenge clears once authentication moves on"
    );

    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            fairplay: FairPlayState::Ready,
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(m.status().capabilities.cbcs);
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            fairplay: FairPlayState::Failed,
            ..Default::default()
        },
        ..Default::default()
    });
    let c = m.status().capabilities;
    assert!(!c.cbcs && !c.alac, "capabilities retained after a FairPlay failure");
}

#[test]
fn the_fairplay_ready_event_carries_the_capabilities_and_the_emit_order_never_regresses_them() {
    let got: Arc<Mutex<Vec<DrmSnapshot>>> = Arc::default();
    let g2 = got.clone();
    let dir = tempfile::tempdir().unwrap();
    let m = DrmManager::new(
        MockBackend::new(),
        Arc::new(SessionManager::new(dir.path())),
        Some(Arc::new(move |s| g2.lock().unwrap().push(s))),
        BackendConfig::default(),
        RestartPolicy::default(),
    );
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            fairplay: FairPlayState::Ready,
            process: ProcessState::Running,
            ..Default::default()
        },
        ..Default::default()
    });
    let last = got.lock().unwrap().last().cloned().unwrap();
    assert!(last.state.fairplay == FairPlayState::Ready && last.capabilities.alac && last.capabilities.cbcs);

    for _ in 0..100 {
        let seq: Arc<Mutex<Vec<bool>>> = Arc::default();
        let s2 = seq.clone();
        let dir = tempfile::tempdir().unwrap();
        let m = DrmManager::new(
            MockBackend::new(),
            Arc::new(SessionManager::new(dir.path())),
            Some(Arc::new(move |s| s2.lock().unwrap().push(s.capabilities.alac))),
            BackendConfig::default(),
            RestartPolicy::default(),
        );
        let (a, b) = (m.clone(), m.clone());
        let t1 = std::thread::spawn(move || {
            a.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    session: SessionState::Valid,
                    ..Default::default()
                },
                ..Default::default()
            })
        });
        let t2 = std::thread::spawn(move || {
            b.merge_and_emit(DrmSnapshot {
                state: DrmState {
                    fairplay: FairPlayState::Ready,
                    ..Default::default()
                },
                ..Default::default()
            })
        });
        t1.join().unwrap();
        t2.join().unwrap();
        let mut seen = false;
        for v in seq.lock().unwrap().iter() {
            assert!(!(seen && !v), "capabilities regressed after being delivered");
            seen |= v;
        }
    }
}

// ── the web session (web_session_test.go) ──

#[test]
fn a_web_token_is_read_but_is_not_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let s = SessionManager::new(dir.path());
    assert!(
        !s.has_session() && s.read_music_token().is_empty(),
        "an empty profile has no session"
    );
    s.set_web_session(|| ("web-token".into(), "us".into()));
    assert!(!s.has_session(), "a web-player token alone must not count as a sign-in");
    assert_eq!(
        (s.read_music_token().as_str(), s.read_storefront_id().as_str()),
        ("web-token", "us")
    );
    // credential files, when present, still win over the web token
    write(dir.path(), "MUSIC_TOKEN", "file-token\n");
    write(dir.path(), "STOREFRONT_ID", "143467-2,31\n");
    assert_eq!(
        (s.read_music_token().as_str(), s.read_storefront_id().as_str()),
        ("file-token", "143467-2,31")
    );
}

#[test]
fn the_login_database_alone_is_not_a_session() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("mpl_db")).unwrap();
    fs::write(dir.path().join("mpl_db/accounts.sqlitedb"), vec![0u8; 4096]).unwrap();
    assert!(!SessionManager::new(dir.path()).has_session());
}

#[test]
fn clearing_the_session_leaves_no_marker_and_a_pending_logout_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "session-ready", "1");
    write(dir.path(), "MUSIC_TOKEN", "tok");
    SessionManager::new(dir.path()).clear_session().unwrap();
    assert_gone(dir.path(), &["logout-pending", "session-ready", "MUSIC_TOKEN"]);

    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "logout-pending", "1");
    write(dir.path(), "session-ready", "1");
    fs::create_dir_all(dir.path().join("mpl_db")).unwrap();
    let s = SessionManager::new(dir.path());
    s.complete_pending_logout().unwrap();
    assert_gone(dir.path(), &["logout-pending", "session-ready", "mpl_db"]);
    assert!(!s.has_session(), "the interrupted logout must leave no session");

    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "session-ready", "1");
    let s = SessionManager::new(dir.path());
    s.complete_pending_logout().unwrap();
    assert!(
        s.has_session(),
        "without a logout-pending marker the session must be left alone"
    );
}

fn web_manager(dir: &Path, token: Arc<Mutex<Option<String>>>) -> (Arc<DrmManager>, Arc<MockBackend>) {
    let backend = MockBackend::new();
    let m = DrmManager::new(
        backend.clone(),
        Arc::new(SessionManager::new(dir)),
        None,
        BackendConfig::default(),
        RestartPolicy {
            startup_timeout: Duration::from_secs(1),
            ..Default::default()
        },
    );
    m.set_web_session(move || (token.lock().unwrap().clone().unwrap_or_default(), String::new()));
    (m, backend)
}

#[test]
fn the_initial_status_is_stopped_not_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (m, _b) = web_manager(dir.path(), Arc::default());
    let st = m.status().state;
    assert_eq!(
        st.process,
        ProcessState::Stopped,
        "an idle, lazily started backend is stopped"
    );
    assert_eq!(
        (st.session, st.authentication),
        (SessionState::Empty, AuthState::SignedOut)
    );
}

#[test]
fn a_web_token_starts_the_backend_only_when_signed_in() {
    let dir = tempfile::tempdir().unwrap();
    let token: Arc<Mutex<Option<String>>> = Arc::default();
    let (m, b) = web_manager(dir.path(), token.clone());
    *token.lock().unwrap() = Some("web-token".into());
    m.note_web_session();
    std::thread::sleep(Duration::from_millis(50));
    let st = m.status().state;
    assert!(
        b.start_called() == 0 && st.session == SessionState::Empty && st.authentication == AuthState::SignedOut,
        "a web token without a sign-in must not start the backend or report a session"
    );

    write(dir.path(), "session-ready", "1");
    m.note_web_session();
    wait_until("the start", || b.start_called() > 0);
    assert_eq!(
        b.start_called(),
        1,
        "a signed-in engine starts once the web token appears"
    );
    wait_until("the session", || m.status().state.session == SessionState::Valid);
    assert_eq!(m.status().state.authentication, AuthState::SignedIn);
}

#[test]
fn a_web_session_after_shutdown_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let token: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(Some("t".into())));
    let (m, b) = web_manager(dir.path(), token);
    write(dir.path(), "session-ready", "1");
    m.shutdown();
    m.note_web_session();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(b.start_called(), 0, "a closed manager must not start the backend");
}

#[test]
fn challenges_are_numbered_and_an_answered_one_is_withdrawn() {
    let ids: Arc<Mutex<Vec<u64>>> = Arc::default();
    let last: Arc<Mutex<Option<DrmSnapshot>>> = Arc::default();
    let (i2, l2) = (ids.clone(), last.clone());
    let a = coordinator(move |a, s| {
        *l2.lock().unwrap() = Some(s.clone());
        if let Some(c) = &s.challenge {
            i2.lock().unwrap().push(c.id);
            let _ = a.submit_reply("123456");
        }
    });
    for _ in 0..2 {
        let (c, _g) = ctx().with_timeout(Duration::from_secs(1));
        a.challenge(&c, &two_factor()).unwrap();
    }
    let ids = ids.lock().unwrap().clone();
    assert!(ids.len() == 2 && ids[0] != 0 && ids[1] != ids[0], "{ids:?}");
    let l = last.lock().unwrap().clone().unwrap();
    assert!(
        l.challenge.is_none() && l.state.authentication == AuthState::SigningIn,
        "after the reply the snapshot still asks for a code"
    );
}

#[test]
fn a_sign_out_removes_the_account_and_keeps_the_device_identity() {
    let dir = tempfile::tempdir().unwrap();
    let mut account = vec![
        "33F633BF6AC7D676168B84C3594A7941AF2BEC09",
        "2fa.txt",
        "session-ready",
        "MUSIC_TOKEN",
    ];
    let mut keep = vec![
        "adi.pb",
        "IC-Info.sids",
        "fsi.pdat",
        "device-id",
        "engine-session.lock",
        "33f633bf6ac7d676168b84c3594a7941af2bec09",
        "notes.txt",
    ];
    if cfg!(windows) {
        // case-insensitive names: the upper- and lower-case hash are one file there
        keep = vec![
            "adi.pb",
            "IC-Info.sids",
            "fsi.pdat",
            "device-id",
            "engine-session.lock",
            "notes.txt",
        ];
        account.remove(0);
    }
    for n in account.iter().chain(&keep) {
        write(dir.path(), n, "x");
    }
    SessionManager::new(dir.path()).clear_session().unwrap();
    assert_gone(dir.path(), &account);
    assert_kept(dir.path(), &keep);
}

// ── login hardening (login_hardening_test.go) ──

use crate::signin::{SignInPausedError, is_setup_error, setup_error, verification_digits};

#[test]
fn verification_codes_keep_only_their_digits() {
    for (input, want) in [
        ("123456", "123456"),
        ("123 456", "123456"),
        ("123-456\n", "123456"),
        (" 12 3456", "123456"),
        ("abc", ""),
        ("", ""),
        ("١٢٣", "١٢٣"),
    ] {
        assert_eq!(verification_digits(input), want, "{input:?}");
    }
}

#[test]
fn setup_errors_are_recognised_by_their_message() {
    let err = setup_error("the FairPlay libraries are not installed (/x)");
    assert!(is_setup_error(&err.to_string()));
    assert!(
        is_setup_error(&format!("authenticate: {err}")),
        "a wrapped setup error is still recognised from its message"
    );
    assert!(!is_setup_error("Apple rejected the sign-in") && !is_setup_error(""));
}

#[test]
fn a_finished_sign_in_forgets_the_credentials() {
    for (name, start_err) in [("success", None), ("failure", Some("Apple rejected the sign-in"))] {
        let b = FakeBackend::new();
        let seen: Arc<Mutex<String>> = Arc::default();
        let s2 = seen.clone();
        *b.start_fn.lock().unwrap() = Some(Arc::new(move |ctx, b: &FakeBackend| {
            *s2.lock().unwrap() = b
                .challenge(ctx, challenge_of(AuthChallengeType::Credentials))
                .unwrap_or_default();
            start_err.map_or(Ok(()), |e| Err(anyhow!("{e}")))
        }));
        let dir = tempfile::tempdir().unwrap();
        let m = new_test_manager(dir.path(), &b);
        let _ = m.authenticate(
            &ctx(),
            Credentials {
                email: "a@b.c".into(),
                password: "pw".into(),
                unattended: false,
            },
        );
        assert_eq!(
            *seen.lock().unwrap(),
            "a@b.c\0pw",
            "{name}: the backend was not offered the credentials during sign-in"
        );
        assert_eq!(
            b.challenge(&ctx(), challenge_of(AuthChallengeType::Credentials))
                .unwrap(),
            "\0",
            "{name}: credentials still stored after the sign-in"
        );
    }
}

#[test]
fn the_web_token_does_not_answer_for_a_running_or_queued_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "session-ready", "1");
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            authentication: AuthState::SigningIn,
            ..Default::default()
        },
        ..Default::default()
    });
    m.note_web_session();
    assert_eq!(
        m.status().state.authentication,
        AuthState::SigningIn,
        "a web session overwrote the running sign-in"
    );
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            authentication: AuthState::Failed,
            ..Default::default()
        },
        ..Default::default()
    });
    m.note_web_session();
    assert_eq!(
        m.status().state.authentication,
        AuthState::SignedIn,
        "with no sign-in running the marker reports logged in"
    );

    // a queued sign-in (the flag is set, the snapshot does not say so yet) is not answered either
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "session-ready", "1");
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            authentication: AuthState::SignedOut,
            ..Default::default()
        },
        ..Default::default()
    });
    m.set_signing_in_for_test(true);
    m.note_web_session();
    assert_ne!(
        m.status().state.authentication,
        AuthState::SignedIn,
        "a web session answered a queued sign-in"
    );
}

#[test]
fn only_one_sign_in_runs_at_a_time() {
    let b = FakeBackend::new();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let started_tx = Mutex::new(started_tx);
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let r2 = release.clone();
    *b.start_fn.lock().unwrap() = Some(Arc::new(move |_, _| {
        started_tx.lock().unwrap().send(()).unwrap();
        let (l, cv) = &*r2;
        let mut open = l.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        Ok(())
    }));
    let dir = tempfile::tempdir().unwrap();
    let m = new_test_manager(dir.path(), &b);
    let m2 = m.clone();
    let done = std::thread::spawn(move || m2.authenticate(&Context::background(), creds()));
    started_rx.recv().unwrap();
    assert!(
        m.sign_in_running(),
        "sign_in_running is false while a sign-in is running"
    );
    let e = m.authenticate(&ctx(), creds()).unwrap_err();
    assert!(bad_apple_core::is::<SignInRunning>(&e), "second sign-in got {e}");
    let (l, cv) = &*release;
    *l.lock().unwrap() = true;
    cv.notify_all();
    done.join().unwrap().unwrap();
    assert!(
        !m.sign_in_running(),
        "sign_in_running stays true after the sign-in ended"
    );
}

#[test]
fn classification_of_outages_and_the_pause_after_rejections() {
    for (msg, want) in [
        (
            "Forgot Your Password?: It has been incorrectly entered more than once. Tap Get Password to retrieve or reset it.",
            FailureKind::Locked,
        ),
        (
            "authenticate: Check the account information you entered and try again.",
            FailureKind::InvalidCredentials,
        ),
        ("You must agree to the Terms and Conditions", FailureKind::Terms),
        (
            "This Apple Account has not yet been used with the iTunes Store",
            FailureKind::NotStoreAccount,
        ),
        ("sign-in timed out: context deadline exceeded", FailureKind::Timeout),
        ("Apple rejected the sign-in", FailureKind::Unknown),
    ] {
        assert_eq!(classify_sign_in_error(msg).kind, want, "{msg}");
    }
    let setup = classify_sign_in_error(&setup_error("the FairPlay libraries are not installed").to_string());
    assert_eq!(
        (setup.kind, setup.message.as_str()),
        (FailureKind::Setup, "the FairPlay libraries are not installed")
    );
    let f = classify_sign_in_error("Forgot Your Password?");
    assert!(
        !f.url.is_empty() && !f.message.is_empty(),
        "a locked account must say what to do and where"
    );
    assert_ne!(
        classify_sign_in_error("authenticate: The service is temporarily unavailable").kind,
        FailureKind::Locked,
        "an outage is not a locked account"
    );
    assert_eq!(
        classify_sign_in_error("authenticate: This Apple Account is temporarily locked").kind,
        FailureKind::Locked
    );

    let dir = tempfile::tempdir().unwrap();
    let s = SessionManager::new(dir.path());
    let fail = |kind| crate::signin::SignInFailure {
        kind,
        message: String::new(),
        url: String::new(),
    };
    s.note_sign_in_outcome(false, &fail(FailureKind::Unknown));
    s.note_sign_in_outcome(false, &fail(FailureKind::Setup));
    s.note_sign_in_outcome(false, &fail(FailureKind::InvalidCredentials));
    assert!(s.sign_in_paused_until().is_none(), "paused after one wrong password");
    s.note_sign_in_outcome(false, &fail(FailureKind::InvalidCredentials));
    assert!(
        s.sign_in_paused_until().is_some(),
        "not paused after the second wrong password"
    );
    assert!(
        SessionManager::new(dir.path()).sign_in_paused_until().is_some(),
        "the pause must survive a restart"
    );
    s.note_sign_in_outcome(true, &fail(FailureKind::Unknown));
    assert!(
        s.sign_in_paused_until().is_none(),
        "a successful sign-in must lift the pause"
    );
    s.note_sign_in_outcome(false, &fail(FailureKind::Locked));
    assert!(
        s.sign_in_paused_until().is_some(),
        "a locked account must pause at once"
    );
}

#[test]
fn authenticate_refuses_while_paused_and_a_cancel_is_not_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let b = FakeBackend::new();
    let m = new_test_manager(dir.path(), &b);
    let fail = |kind| crate::signin::SignInFailure {
        kind,
        message: String::new(),
        url: String::new(),
    };
    m.session().note_sign_in_outcome(false, &fail(FailureKind::Locked));
    let e = m.authenticate(&ctx(), creds()).unwrap_err();
    assert!(
        e.downcast_ref::<SignInPausedError>().is_some(),
        "got {e}, want a SignInPausedError"
    );
    assert_eq!(
        b.starts.load(Ordering::SeqCst),
        0,
        "a paused sign-in reached the backend"
    );

    m.session().note_sign_in_outcome(true, &fail(FailureKind::Unknown));
    *b.start_fn.lock().unwrap() = Some(Arc::new(|_, _| Err(crate::signin::SignInCancelled.into())));
    let _ = m.authenticate(&ctx(), creds());
    let st = m.status();
    assert!(
        st.state.authentication == AuthState::SignedOut && st.failure.is_none(),
        "a cancelled sign-in must end signed out without a failure"
    );
    assert!(
        m.session().sign_in_paused_until().is_none(),
        "a cancelled sign-in counted against the account"
    );

    *b.start_fn.lock().unwrap() = Some(Arc::new(|_, _| {
        Err(anyhow!("Check the account information you entered and try again."))
    }));
    let _ = m.authenticate(&ctx(), creds());
    assert_eq!(
        m.status().failure.map(|f| f.kind),
        Some(FailureKind::InvalidCredentials),
        "the failure is published with the snapshot"
    );
}

// ── wrong password flow, state strings, vocabulary, identity change ──

#[test]
fn a_wrong_password_dialog_never_reports_signed_in() {
    let b = FakeBackend::new();
    let seen: Arc<Mutex<Vec<DrmSnapshot>>> = Arc::default();
    let s2 = seen.clone();
    let b2 = b.clone();
    *b.start_fn.lock().unwrap() = Some(Arc::new(move |ctx, backend: &FakeBackend| {
        // what the wrapper does: state WAITING_DIALOG, ask the user, then fail the attempt
        b2.emit(ev(
            DrmState {
                process: ProcessState::Starting,
                authentication: AuthState::Challenging,
                ..Default::default()
            },
            "state change: WAITING_DIALOG",
            false,
        ));
        let reply = backend.challenge(
            ctx,
            AuthChallenge {
                id: 0,
                kind: AuthChallengeType::DialogChoice,
                title: "Check the account information you entered and try again.".into(),
                description: String::new(),
                metadata: [("buttons".to_string(), "Cancel\nRetry".to_string())].into(),
            },
        )?;
        assert_eq!(reply, "0");
        b2.emit(ev(
            DrmState {
                process: ProcessState::Failed,
                ..Default::default()
            },
            "state change: FAILED",
            false,
        ));
        Err(anyhow!(
            "authenticate: Check the account information you entered and try again."
        ))
    }));
    let dir = tempfile::tempdir().unwrap();
    let m = DrmManager::new(
        b.clone(),
        Arc::new(SessionManager::new(dir.path())),
        Some(Arc::new(move |s| s2.lock().unwrap().push(s))),
        BackendConfig::default(),
        fast_policy(),
    );
    m.set_timing(FAST);
    let m2 = m.clone();
    let done = std::thread::spawn(move || {
        m2.authenticate(
            &Context::background(),
            Credentials {
                email: "a@b.c".into(),
                password: "wrong".into(),
                unattended: false,
            },
        )
    });
    wait_until("the dialog challenge", || m.auth().pending());
    m.auth().submit_reply("0").unwrap();
    assert!(done.join().unwrap().is_err(), "expected the sign-in to fail");
    std::thread::sleep(Duration::from_millis(100)); // let the event loop drain
    for (i, s) in seen.lock().unwrap().iter().enumerate() {
        assert_ne!(
            s.state.authentication,
            AuthState::SignedIn,
            "snapshot {i} reports signed_in during a failed sign-in (msg {:?})",
            s.message
        );
    }
}

#[test]
fn state_strings_only_report_signed_in_once_fairplay_is_up() {
    let now = time::OffsetDateTime::now_utc();
    for state in ["RUNNING", "INITIALIZING_FAIRPLAY"] {
        let early = snapshot_for_state_string(state, false, now);
        assert_ne!(
            early.state.authentication,
            AuthState::SignedIn,
            "{state} before hybris is ready reports signed_in"
        );
        assert_ne!(
            early.state.fairplay,
            FairPlayState::Ready,
            "{state} before hybris is ready reports FairPlay ready"
        );
        assert_eq!(
            snapshot_for_state_string(state, true, now).state.authentication,
            AuthState::SignedIn,
            "{state} after hybris is ready"
        );
    }
    for state in ["WAITING_DIALOG", "WAITING_2FA", "LOGIN"] {
        for ready in [false, true] {
            assert_eq!(
                snapshot_for_state_string(state, ready, now).state.authentication,
                AuthState::Unknown,
                "{state} carries authentication"
            );
        }
    }
    assert_eq!(
        snapshot_for_state_string("FAILED", false, now).state.process,
        ProcessState::Failed
    );
}

#[test]
fn the_state_vocabularies_do_not_overlap() {
    let neutral = ["unknown", "failed", "initializing"];
    let auth = [
        AuthState::Unknown,
        AuthState::SignedOut,
        AuthState::SigningIn,
        AuthState::Challenging,
        AuthState::SignedIn,
        AuthState::Failed,
    ]
    .map(AuthState::as_str);
    let fp = [
        FairPlayState::Unknown,
        FairPlayState::Initializing,
        FairPlayState::Ready,
        FairPlayState::Failed,
    ]
    .map(FairPlayState::as_str);
    let mgr = [
        ManagerState::Unknown,
        ManagerState::Disabled,
        ManagerState::Initializing,
        ManagerState::Ready,
        ManagerState::ShuttingDown,
        ManagerState::Failed,
    ]
    .map(ManagerState::as_str);
    for w in auth {
        assert!(
            neutral.contains(&w) || !(fp.contains(&w) || mgr.contains(&w)),
            "{w:?} names the account and a service"
        );
    }
    assert!(
        auth.contains(&"signed_in") && !fp.contains(&"signed_in") && !mgr.contains(&"signed_in"),
        "signed_in is the account's word only"
    );
    assert!(
        !auth.contains(&"ready") && fp.contains(&"ready") && mgr.contains(&"ready"),
        "ready is a service's word only"
    );
}

use crate::identity::{IdentityError, IdentityStore};

fn identity_manager() -> (Arc<DrmManager>, std::path::PathBuf, IdentityStore, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().join("files");
    fs::create_dir_all(&base).unwrap();
    let m = new_test_manager(&base, &FakeBackend::new());
    let store = IdentityStore::with_env(&base, String::new);
    (m, base, store, tmp)
}

fn put_identity(base: &Path, android_id: &str, profile: &str, records: bool) {
    for n in ["device-profile", "adi.pb", "IC-Info.sids", "fsi.pdat"] {
        let _ = fs::remove_file(base.join(n));
    }
    write(base, "device-id", &format!("{android_id}\n"));
    if !profile.is_empty() {
        write(base, "device-profile", &format!("{profile}\n"));
    }
    if records {
        write(base, "adi.pb", &format!("adi-{android_id}"));
        write(base, "IC-Info.sids", &format!("ic-{android_id}"));
        write(base, "fsi.pdat", &format!("fsi-{android_id}"));
    }
}

#[test]
fn an_identity_change_refuses_unless_signed_out() {
    for (name, state) in [
        ("signed in", AuthState::SignedIn),
        ("signing in", AuthState::SigningIn),
        ("waiting for a code", AuthState::Challenging),
    ] {
        let (m, base, _s, _t) = identity_manager();
        write_signed_in(&base, "aaaaaaaaaaaaaaaa");
        m.set_auth_for_test(state);
        let ran = AtomicBool::new(false);
        let e = m.change_identity(&ctx(), &|| {
            ran.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert!(
            matches!(
                e.as_ref().err().and_then(|e| e.downcast_ref::<IdentityError>()),
                Some(IdentityError::Locked)
            ) && !ran.load(Ordering::SeqCst),
            "{name}: {e:?}"
        );
        assert_kept(&base, &["adi.pb", "device-id", "MUSIC_TOKEN"]);
        assert!(matches!(m.identity_locked(), Err(IdentityError::Locked)), "{name}");
    }
}

#[test]
fn an_identity_change_refuses_while_a_sign_in_runs_or_a_sign_out_is_pending() {
    let (m, _base, _s, _t) = identity_manager();
    m.set_signing_in_for_test(true);
    assert!(m.change_identity(&ctx(), &|| Ok(())).is_err());
    assert!(
        m.signing_in_for_test(),
        "a refused change must leave the sign-in flag as it was"
    );
    m.set_signing_in_for_test(false);
    m.session()
        .mark_logout_pending(crate::session::LogoutScope::Account)
        .unwrap();
    assert!(
        m.change_identity(&ctx(), &|| Ok(())).is_err(),
        "with a sign-out pending"
    );
}

#[test]
fn an_identity_change_wipes_then_applies_before_the_gate_reopens() {
    let (m, base, s, _t) = identity_manager();
    write_signed_in(&base, "aaaaaaaaaaaaaaaa");
    m.set_auth_for_test(AuthState::SignedOut);
    let during: Arc<Mutex<(String, Vec<String>)>> = Arc::default();
    let d2 = during.clone();
    let (m2, base2) = (m.clone(), base.clone());
    m.change_identity(&ctx(), &move || {
        let files: Vec<String> = DEVICE_NAMES
            .iter()
            .chain(ACCOUNT_NAMES.iter())
            .filter(|n| exists(&base2, n))
            .map(|n| n.to_string())
            .collect();
        *d2.lock().unwrap() = (m2.gate_name().to_string(), files);
        s.set_preset("pixel-8").map_err(Into::into)
    })
    .unwrap();
    let (gate, files) = during.lock().unwrap().clone();
    assert_eq!(gate, "signing_out", "the step must run while the gate is closed");
    assert!(
        files.is_empty(),
        "the step must run after the wipe, but these existed: {files:?}"
    );
    assert_eq!(m.gate_name(), "open");
    assert_gone(
        &base,
        &["adi.pb", "IC-Info.sids", "fsi.pdat", "MUSIC_TOKEN", "session-ready"],
    );
    let s = IdentityStore::with_env(&base, String::new);
    let a = s.active();
    assert!(a.profile == "pixel-8" && !a.registered, "{a:?}");
    let info = crate::deviceid::device_info(&base, "").unwrap();
    assert!(
        info.contains("/Android/14/Google Pixel 8/") && !info.ends_with("aaaaaaaaaaaaaaaa"),
        "the next start must use the new model and a new Android ID: {info}"
    );
    assert!(!m.signing_in_for_test(), "the sign-in flag must be released");
}

#[test]
fn an_identity_change_can_restore_a_saved_identity() {
    let (m, base, s, _t) = identity_manager();
    put_identity(&base, "aaaaaaaaaaaaaaaa", "pixel-8", true);
    let saved = s.save("Mine").unwrap();
    let s2 = IdentityStore::with_env(&base, String::new);
    m.change_identity(&ctx(), &|| s2.set_preset("nothing-2").map_err(Into::into))
        .unwrap();
    assert_ne!(
        fs::read_to_string(base.join("device-id")).unwrap_or_default().trim(),
        "aaaaaaaaaaaaaaaa",
        "the wipe must have removed the old Android ID"
    );
    let id = saved.id.clone();
    m.change_identity(&ctx(), &|| s.restore(&id).map_err(Into::into))
        .unwrap();
    assert_eq!(
        fs::read_to_string(base.join("device-id")).unwrap().trim(),
        "aaaaaaaaaaaaaaaa"
    );
    let a = s.active();
    assert!(
        a.profile == "pixel-8" && a.registered && a.saved_as == saved.id,
        "{a:?}"
    );
    let info = crate::deviceid::device_info(&base, "").unwrap();
    assert!(
        info.ends_with("aaaaaaaaaaaaaaaa") && info.contains("Google Pixel 8"),
        "{info}"
    );
}

#[test]
fn a_failed_identity_step_is_reported_and_the_gate_still_reopens() {
    let (m, base, _s, _t) = identity_manager();
    write_signed_in(&base, "aaaaaaaaaaaaaaaa");
    let e = m.change_identity(&ctx(), &|| Err(anyhow!("boom"))).unwrap_err();
    assert!(
        e.to_string().contains("boom"),
        "the step's error must reach the caller: {e}"
    );
    assert!(
        m.gate_name() == "open" && !m.signing_in_for_test(),
        "a failed step must not leave the manager closed"
    );
    assert_gone(&base, &["adi.pb", "device-id"]); // the wipe happened
}

#[test]
fn an_identity_change_keeps_sign_ins_out_while_it_runs() {
    let (m, base, _s, _t) = identity_manager();
    write_signed_in(&base, "aaaaaaaaaaaaaaaa");
    let (in_step_tx, in_step_rx) = std::sync::mpsc::channel::<()>();
    let in_step_tx = Mutex::new(in_step_tx);
    let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let r2 = release.clone();
    let m1 = m.clone();
    let s = IdentityStore::with_env(&base, String::new);
    let done = std::thread::spawn(move || {
        m1.change_identity(&Context::background(), &|| {
            in_step_tx.lock().unwrap().send(()).unwrap();
            let (l, cv) = &*r2;
            let mut open = l.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
            s.set_preset("xiaomi-13").map_err(Into::into)
        })
    });
    in_step_rx.recv().unwrap();
    let e = m.authenticate(&ctx(), Credentials::default()).unwrap_err();
    assert!(
        bad_apple_core::is::<SignInRunning>(&e),
        "a sign-in during a change must be refused, got {e}"
    );
    assert!(
        m.change_identity(&ctx(), &|| Ok(())).is_err(),
        "a second change must be refused"
    );
    assert!(m.identity_locked().is_err(), "identity_locked during a change");
    let (l, cv) = &*release;
    *l.lock().unwrap() = true;
    cv.notify_all();
    done.join().unwrap().unwrap();
    m.identity_locked().unwrap();
}

#[test]
fn concurrent_identity_changes_run_one_at_a_time() {
    let (m, base, _s, _t) = identity_manager();
    write_signed_in(&base, "aaaaaaaaaaaaaaaa");
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (m, base) = (m.clone(), base.clone());
            std::thread::spawn(move || {
                let s = IdentityStore::with_env(&base, String::new);
                m.change_identity(&Context::background(), &|| {
                    std::thread::sleep(Duration::from_millis(20));
                    s.set_preset("pixel-8").map_err(Into::into)
                })
            })
        })
        .collect();
    let results: Vec<Result<()>> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let locked = results
        .iter()
        .filter(|r| {
            r.as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<IdentityError>())
                .is_some_and(|e| matches!(e, IdentityError::Locked))
        })
        .count();
    assert!(ok >= 1 && ok + locked == 8, "ok {ok} locked {locked}");
}

#[test]
fn a_closed_manager_refuses_a_change_and_plain_sign_outs_pass_through_unchanged() {
    let (m, _base, _s, _t) = identity_manager();
    m.close_for_test();
    assert!(m.change_identity(&ctx(), &|| Ok(())).is_err());

    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), "bbbbbbbbbbbbbbbb");
    let m = new_test_manager(dir.path(), &FakeBackend::new());
    m.logout(&ctx()).1.unwrap();
    assert_kept(dir.path(), &["device-id", "adi.pb"]);
    m.forget_device(&ctx()).1.unwrap();
    assert_gone(dir.path(), &["device-id", "adi.pb"]);
}

// ── manager_unit_test.go, crash_budget_test.go, shutdown_signedin_test.go, deviceid_test.go: the rest ──

#[test]
fn status_is_safe_to_read_while_events_merge() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                for _ in 0..200 {
                    let _ = m.status();
                }
            });
        }
        s.spawn(|| {
            for _ in 0..200 {
                backend.emit(ev(
                    DrmState {
                        process: ProcessState::Running,
                        fairplay: FairPlayState::Ready,
                        ..Default::default()
                    },
                    "concurrent write",
                    false,
                ));
                std::thread::sleep(Duration::from_millis(1));
            }
        });
    });
    let _ = m.status();
}

#[test]
fn a_logout_works_with_no_event_sink_and_a_recovery_in_progress() {
    let backend = MockBackend::new();
    let (m, _d) = new_unit_manager(&backend); // `new_unit_manager` gives the manager no sink
    m.merge_and_emit(DrmSnapshot {
        state: DrmState {
            recovery: RecoveryState::Refreshing,
            ..Default::default()
        },
        ..Default::default()
    });
    m.logout(&ctx()).1.unwrap();
}

fn snapshot_dir(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, p: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if let Ok(b) = fs::read(&path) {
                out.insert(path.strip_prefix(base).unwrap().to_string_lossy().into_owned(), b);
            }
        }
    }
    let mut out = Default::default();
    walk(dir, dir, &mut out);
    out
}

/// A signed-in profile must come through a normal shutdown untouched (the next start reuses it), with no partial files
/// left and the session lock free again.
#[test]
fn a_shutdown_while_signed_in_keeps_the_session_and_frees_the_lock() {
    use crate::sessionlock::acquire_session_lock;
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), "device-1");
    let mut lock = acquire_session_lock(dir.path()).unwrap().expect("the lock");
    let b = FakeBackend::new();
    let m = new_test_manager(dir.path(), &b);
    b.start(&ctx(), &BackendConfig::default()).unwrap();
    let mut before = snapshot_dir(dir.path());
    before.remove("engine-session.lock"); // it holds the owner's pid, which legitimately changes

    m.shutdown();
    lock.release().unwrap();

    let after = snapshot_dir(dir.path());
    for (name, want) in &before {
        assert_eq!(
            after.get(name),
            Some(want),
            "{name} changed or vanished across shutdown"
        );
    }
    for name in after.keys() {
        assert!(
            !name.ends_with(".tmp") && !name.ends_with(".part"),
            "partial file left behind: {name}"
        );
    }
    assert!(
        SessionManager::new(dir.path()).has_session(),
        "the signed-in session must still be there for the next start"
    );
    let mut next = acquire_session_lock(dir.path())
        .expect("the next start could not take the session lock")
        .expect("the lock");
    next.release().unwrap();
    assert!(!b.running(), "the backend was left running");
}

/// A hard kill never releases anything by itself: the operating system drops the lock with the process, and the profile
/// on disk is exactly as it was, so the next start proceeds without any repair. The holder is this test binary run again
/// on this test, told by an environment variable to take the lock and wait.
#[test]
fn a_hard_killed_owner_leaves_the_session_usable() {
    use crate::sessionlock::acquire_session_lock;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    if let Some(dir) = std::env::var_os("ADAM_TEST_LOCK_HOLDER") {
        let Ok(Some(_held)) = acquire_session_lock(Path::new(&dir)) else {
            std::process::exit(3);
        };
        println!("held");
        std::thread::sleep(Duration::from_secs(60));
        std::process::exit(0);
    }
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), "device-2");
    let before = snapshot_dir(dir.path());

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "manager_tests::a_hard_killed_owner_leaves_the_session_usable",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("ADAM_TEST_LOCK_HOLDER", dir.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // the harness prints "test <name> ... " first, on the same line
    let held = lines.any(|l| l.is_ok_and(|l| l.trim_end().ends_with("held")));
    assert!(held, "the holder did not take the lock");
    assert!(
        acquire_session_lock(dir.path()).is_err(),
        "the lock must be held by the other process"
    );
    child.kill().unwrap();
    child.wait().unwrap();

    let mut got = None;
    for _ in 0..50 {
        // the OS releases the lock as the process goes away
        match acquire_session_lock(dir.path()) {
            Ok(l) => {
                got = l;
                break;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    let mut l = got.expect("a killed owner still holds the lock");
    l.release().unwrap();
    let mut after = snapshot_dir(dir.path());
    let mut before = before;
    after.remove("engine-session.lock");
    before.remove("engine-session.lock");
    for (name, want) in &before {
        assert_eq!(after.get(name), Some(want), "{name} changed after the owner was killed");
    }
    assert!(
        SessionManager::new(dir.path()).has_session(),
        "the signed-in session must survive a hard kill"
    );
}

#[test]
fn forgetting_the_device_never_removes_the_profile_choice() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("device-profile"), "oneplus-11\n").unwrap();
    for p in SessionManager::new(dir.path()).device_files() {
        assert_ne!(
            p.file_name().and_then(|n| n.to_str()),
            Some("device-profile"),
            "device-profile must survive Forget This Device"
        );
    }
}

/// A process that does not own the session yet must not delete its files: the replay of a recorded sign-out waits for
/// `begin_service`, which the engine calls only once it holds the session lock.
#[test]
fn a_deferred_manager_leaves_the_session_until_begin_service() {
    let dir = tempfile::tempdir().unwrap();
    write_signed_in(dir.path(), LEGACY);
    write(dir.path(), "logout-pending", "account");
    let cfg = BackendConfig {
        base_dir: dir.path().to_string_lossy().into_owned(),
        ..Default::default()
    };
    let backend = FakeBackend::new();
    let m = DrmManager::new_deferred(
        backend.clone(),
        Arc::new(SessionManager::new(dir.path())),
        None,
        cfg,
        policy(),
    );
    m.set_timing(FAST);
    assert_kept(dir.path(), &ACCOUNT_NAMES);
    m.begin_service();
    assert_gone(dir.path(), &ACCOUNT_NAMES);
    assert_gone(dir.path(), &["mpl_db"]);
    m.begin_service(); // runs once
}

#[test]
fn provider_calls_start_the_backend_and_a_web_token_reaches_a_running_one() {
    let b = MockBackend::new();
    let (m, dir) = new_unit_manager(&b);
    make_session(dir.path());
    b.st.lock().unwrap().m3u8_url = "https://x/list.m3u8".into();
    assert_eq!(m.base_dir(), dir.path());
    assert_eq!(m.get_m3u8(&ctx(), 1).unwrap(), "https://x/list.m3u8");
    assert_eq!(b.start_called(), 1);
    m.get_account(&ctx()).unwrap();
    assert!(m.dial_cbcs(&ctx()).is_err());
    let _ = m.in_process();
    assert_eq!(m.sign_in_paused_for(), Duration::ZERO);
    m.set_web_session(|| ("web-token".into(), "us".into()));
    m.set_mut_source(|| "web-token".into());
    m.note_web_session();
    assert_eq!(m.status().state.authentication, AuthState::SignedIn);
    assert_eq!(b.start_called(), 1, "a running backend is not started again");
}

#[test]
fn a_restart_that_cannot_start_the_backend_reports_failure() {
    let b = MockBackend::new();
    let (m, dir) = new_unit_manager(&b);
    make_session(dir.path());
    m.get_m3u8(&ctx(), 1).unwrap();
    {
        let mut s = b.st.lock().unwrap();
        s.running = false;
        s.start_err = Some("no library".into());
    }
    b.emit(ev(
        DrmState {
            process: ProcessState::Stopped,
            ..Default::default()
        },
        "crashed",
        false,
    ));
    wait_until("the failure", || m.status().state.manager == ManagerState::Failed);
}

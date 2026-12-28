//! `NewAPIServer`, `Start` and `Stop`: wires every subsystem into an [`Engine`], builds the route table and runs the server.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use bad_apple_core::context::Context;
use bad_apple_core::media::Provider;
use bad_apple_diskcache::Cache as DiskCache;
use bad_apple_drm::backend::BackendConfig;
use bad_apple_drm::manager::{DrmManager, RestartPolicy};
use bad_apple_drm::session::SessionManager;
use bad_apple_drm::sessionlock::{SessionLock, acquire_session_lock};
use bad_apple_drm::state::FairPlayState;
use bad_apple_export::Options as ExportOptions;
use bad_apple_library::Store;
use bad_apple_playback::Manager as PlaybackManager;
use bad_apple_prefetch::{DEFAULT_WORKERS, Scheduler};

use crate::adapters::{DiskAudioCache, DrmAccountAdapter, DrmDialer, FairPlayAdapter};
use crate::app::{App, Handler};
use crate::engine::Engine;
use crate::router::Mux;
use crate::serve::{self, Server};
use crate::tls::{LoopbackCert, loopback_cert, publish_loopback_cert};

/// `ServerConfig`: infrastructure values resolved once at start-up. Zero values select the defaults.
#[derive(Debug, Clone, Default)]
pub struct ServerConfig {
    pub drm_binary_path: String,
    pub drm_base_dir: String,
    /// The minimum export rate (KiB/s) while playback streams; 0 selects the export default.
    pub export_floor_kbps: i64,
    /// `alac-max`: the highest ALAC sample rate played (0: no bound).
    pub alac_max: i64,
    /// `get-m3u8-from-device` and `get-m3u8-mode` (`all` asks for every lossless track).
    pub get_m3u8_from_device: bool,
    pub get_m3u8_all: bool,
}

/// `loopbackCertDirEnv`.
pub const LOOPBACK_CERT_DIR_ENV: &str = "ADAM_LOOPBACK_CERT_DIR";

/// The running engine: its state, the route table and the listener.
pub struct ApiServer {
    pub engine: Arc<Engine>,
    app: Arc<App>,
    session_dir: PathBuf,
    /// A DRM backend was constructed (native build and the library found).
    drm_ready: bool,
    /// Launch the DRM layer at start when a session exists.
    session_lock: Mutex<Option<SessionLock>>,
    server: Mutex<Option<Server>>,
}

/// `pickedExportRoots`: the folders the user chose in the app's native folder dialog. The Electron main process writes them,
/// one per line, to the file named by `ADAM_EXPORT_PICKED`; the page cannot write it, so it cannot widen the roots itself.
pub fn picked_export_roots() -> Vec<String> {
    picked_export_roots_from(std::env::var_os("ADAM_EXPORT_PICKED"))
}

/// [`picked_export_roots`] over the value of `ADAM_EXPORT_PICKED`.
pub fn picked_export_roots_from(file: Option<std::ffi::OsString>) -> Vec<String> {
    let Some(f) = file.filter(|f| !f.is_empty()) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(f) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && Path::new(l).is_absolute())
        .map(str::to_owned)
        .collect()
}

/// `exportRoots`: the directories exports may write into. The request that names the output directory comes from a web page,
/// so by default it is confined to the user's home; `ADAM_EXPORT_ROOTS` (a platform path list) replaces that.
pub fn export_roots() -> Vec<String> {
    export_roots_from(&|k| std::env::var_os(k))
}

/// [`export_roots`] over an environment lookup (a test supplies its own).
pub fn export_roots_from(get: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Vec<String> {
    if let Some(v) = get("ADAM_EXPORT_ROOTS").filter(|v| !v.is_empty()) {
        return std::env::split_paths(&v)
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
    }
    match get(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        Some(h) if !h.is_empty() => vec![PathBuf::from(h).to_string_lossy().into_owned()],
        _ => Vec::new(),
    }
}

/// `loadConfig`: `config.yaml` from `dir`. A missing or malformed file is an error (the caller then uses the defaults); a
/// storefront that is not two letters becomes `us`.
pub fn load_config(dir: &Path) -> Result<bad_apple_core::config::ConfigSet, String> {
    let text = std::fs::read_to_string(dir.join("config.yaml")).map_err(|e| format!("open config.yaml: {e}"))?;
    bad_apple_core::config::ConfigSet::parse(&text)
}

/// Where the DRM session lives when no directory is configured. It holds the Apple session, so it must not be a name in the
/// shared temp directory that another user could have created first.
pub fn private_temp_dir() -> PathBuf {
    match bad_apple_appdir::private_temp() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("no private directory for the DRM session: {e}");
            std::process::exit(1);
        }
    }
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Loads `libdrm_client` and builds the in-process backend, or says why there is none.
fn adamplay_backend(drm_dir: &Path) -> Option<Arc<dyn bad_apple_drm::backend::DrmBackend>> {
    let name = if cfg!(windows) {
        "libdrm_client.dll"
    } else {
        "libdrm_client.so"
    };
    let exe = exe_dir();
    let candidates = exe.iter().map(|d| d.join(name)).chain([drm_dir.join(name)]);
    let mut last = String::new();
    for path in candidates {
        match bad_apple_drm_sys::HybrisLib::load(&path) {
            Ok(lib) => {
                // The linker directory sits next to the library that was loaded (the executable's own directory in a
                // packaged engine, the resources directory for a client that embeds the engine).
                let linker = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default()
                    .join("hybris-linker");
                let profile = std::env::var("ADAM_DEVICE_PROFILE").unwrap_or_default();
                return Some(bad_apple_drm::adamplay::AdamplayBackend::new(
                    lib,
                    drm_dir.to_path_buf(),
                    linker,
                    profile,
                ));
            }
            Err(e) => last = format!("{}: {e}", path.display()),
        }
    }
    eprintln!("WARN DRM backend unavailable ({last}); DRM features disabled");
    None
}

/// The disk cache as it is set up before the engine holds the session lock and the port. Unfinished downloads are left
/// alone here: they may belong to an engine that is still running (see [`ApiServer::start`]).
fn open_disk_cache(dir: &Path) -> Option<DiskCache> {
    let dc = DiskCache::new(dir).ok()?;
    crate::gates::invalidate_alac_cache_if_stale(dir);
    Some(dc)
}

impl ApiServer {
    /// `NewAPIServer`: wires all subsystems and routes.
    pub fn new(port: u16, cfg: &ServerConfig) -> ApiServer {
        let setup_start = std::time::Instant::now();
        let session_dir_out = Mutex::new(PathBuf::new());
        let flags = Mutex::new((false, false)); // (drm_ready, eager_start)
        let cfg = cfg.clone();
        let engine = Arc::new_cyclic(|weak: &Weak<Engine>| {
            let mut e = Engine::bare(port);
            let weak = weak.clone();

            // The DRM subsystem comes first: its manager is the PlaybackManager's CBCS dialer, so decryption is in-process.
            let mut drm_binary_path = cfg.drm_binary_path.clone();
            if drm_binary_path.is_empty()
                && let Ok(abs) = std::path::absolute("drm")
                && abs.exists()
            {
                drm_binary_path = abs.to_string_lossy().into_owned();
            }
            // The session directory: the `files/` folder next to libdrm_client when none is configured.
            let mut drm_base_dir = cfg.drm_base_dir.clone();
            if drm_base_dir.is_empty() && !drm_binary_path.is_empty() {
                drm_base_dir = Path::new(&drm_binary_path).join("files").to_string_lossy().into_owned();
            }
            if drm_base_dir.is_empty() {
                drm_base_dir = private_temp_dir()
                    .join("adam-drm")
                    .join("files")
                    .to_string_lossy()
                    .into_owned();
            }
            let session = Arc::new(SessionManager::new(Path::new(&drm_base_dir)));
            let drm_dir = if drm_binary_path.is_empty() {
                private_temp_dir().join("adam-drm")
            } else {
                PathBuf::from(&drm_binary_path)
            };

            let get_mut: Arc<dyn Fn() -> String + Send + Sync> = {
                let w = weak.clone();
                Arc::new(move || w.upgrade().map(|e| e.music_user_token()).unwrap_or_default())
            };
            let mut dialer: Option<Arc<dyn bad_apple_core::cbcs::CbcsDialer>> = None;
            let mut acct: Option<Arc<dyn bad_apple_apple::AccountTokenSource>> = None;
            if let Some(backend) = adamplay_backend(&drm_dir) {
                e.backend_name = "adamplay".into();
                eprintln!("INFO DRM backend name=adamplay");
                let sink: bad_apple_drm::manager::EventSink = {
                    let w = weak.clone();
                    Arc::new(move |snap| {
                        let Some(e) = w.upgrade() else { return };
                        e.lifecycle.on_drm_state_changed(&snap.state.session.to_string());
                        if !matches!(snap.state.fairplay, FairPlayState::Ready | FairPlayState::Unknown) {
                            // Unknown is "no change" in a partial update, not a loss.
                            e.lifecycle.on_fair_play_lost();
                        }
                        if snap.state.fairplay == FairPlayState::Ready {
                            let w2 = w.clone();
                            e.lifecycle.on_fair_play_ready(move || {
                                // Fired about five minutes before the expected 24 h FairPlay session expiry: the page can
                                // pre-warm a session while the current one is still valid, avoiding the stall after expiry.
                                if let Some(e) = w2.upgrade()
                                    && let Some(since) = e.lifecycle.drm_ready_since()
                                {
                                    e.events
                                        .emit("drm.refresh_due", &crate::handlers::drm::refresh_due_payload(since));
                                }
                            });
                        }
                        e.events.emit("drm", &snap);
                    })
                };
                // Deferred: the sign-out replay deletes account files, so it waits for `start` to take the session lock.
                let dm = DrmManager::new_deferred(
                    backend,
                    session.clone(),
                    Some(sink),
                    BackendConfig {
                        base_dir: drm_base_dir.clone(),
                        disable_hi_res: std::env::var("ADAM_DISABLE_HIRES").as_deref() == Ok("1"),
                        ..Default::default()
                    },
                    RestartPolicy::default(),
                );
                // The web player's token counts as the account: no separate DRM sign-in exists.
                {
                    let w = weak.clone();
                    dm.set_web_session(move || {
                        (
                            w.upgrade().map(|e| e.web_music_token()).unwrap_or_default(),
                            String::new(),
                        )
                    });
                }
                // The Music-User-Token source, so a web session can write MUSIC_TOKEN and retry FairPlay init when the backend
                // started before the page loaded.
                {
                    let g = get_mut.clone();
                    dm.set_mut_source(move || g());
                }
                dialer = Some(Arc::new(DrmDialer(dm.clone())));
                acct = Some(Arc::new(DrmAccountAdapter {
                    dm: dm.clone(),
                    get_mut: get_mut.clone(),
                }));
                e.dm = Some(dm);
            }
            e.session = Some(session.clone());
            let drm_ready = e.dm.is_some();
            *flags.lock().unwrap_or_else(|x| x.into_inner()) = (drm_ready, false);
            *session_dir_out.lock().unwrap_or_else(|x| x.into_inner()) = PathBuf::from(&drm_base_dir);

            // The playback manager gets nil interfaces when there is no DRM layer: ALAC and Atmos then fail cleanly.
            // Opening a song asks the network for the catalog entry and the playlists; a replay can skip those. Off with
            // ADAM_NO_FAST_START=1.
            let fast_start = (std::env::var("ADAM_NO_FAST_START").as_deref() != Ok("1")).then(|| {
                Arc::new(bad_apple_apple::FastStart::new(
                    Some(bad_apple_appdir::cache().join("fast-start")),
                    bad_apple_apple::DEFAULT_TTL,
                ))
            });
            e.fast_start = fast_start.clone();
            let http = Arc::new(bad_apple_http::Client::new(Duration::from_secs(30)));
            let provider: Arc<dyn Provider> = bad_apple_apple::new_provider_with_spatial(
                http,
                Arc::new(FairPlayAdapter::new()),
                dialer,
                acct,
                fast_start,
                bad_apple_apple::ProviderOptions {
                    alac_max: cfg.alac_max,
                    device_hls: cfg.get_m3u8_from_device,
                    device_hls_all: cfg.get_m3u8_all,
                },
                Arc::new(crate::spatial::DspSpatial),
            );
            let pm = PlaybackManager::new_with_provider(provider);
            e.pm = Some(pm.clone());

            // The prefetch scheduler resolves credentials at submit time, so token rotations are picked up.
            let sched = {
                let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
                Scheduler::new(
                    pm.clone(),
                    move || w1.upgrade().map(|e| e.token()).unwrap_or_default(),
                    move || w2.upgrade().map(|e| e.music_user_token()).unwrap_or_default(),
                    // The event kind is the SSE event name, so clients can subscribe to a phase without filtering JSON.
                    Some(Arc::new(move |ev: bad_apple_prefetch::Event| {
                        if let Some(e) = w3.upgrade() {
                            e.events.emit(ev.kind.as_str(), &ev);
                        }
                    })),
                    DEFAULT_WORKERS,
                )
            };
            e.scheduler = Some(sched.clone());
            {
                let ctx = e.shutdown_ctx.clone();
                std::thread::spawn(move || {
                    while ctx.sleep(Duration::from_secs(5 * 60)).is_ok() {
                        sched.prune_expired_pre_warmed();
                    }
                });
            }
            // Pre-warm the TLS connection to Apple's FairPlay licence server so the first key fetch skips the handshake.
            {
                let ctx = e.shutdown_ctx.clone();
                std::thread::spawn(move || bad_apple_fairplay::license::warm_license_pool(&ctx));
            }

            // A run killed while it held a sound card left the card switched off.
            #[cfg(target_os = "linux")]
            bad_apple_sink_alsa::pipewire::restore_orphaned();

            // The disk cache: decrypted per-track audio. Limits are pushed by the page at start through PUT /cache/config.
            let cache_base = bad_apple_appdir::cache();
            if !cache_base.as_os_str().is_empty() {
                let playback_dir = cache_base.join("playback");
                if let Some(dc) = open_disk_cache(&playback_dir) {
                    let (ctx, dc2) = (e.shutdown_ctx.clone(), dc.clone());
                    std::thread::spawn(move || {
                        while ctx.sleep(Duration::from_secs(3600)).is_ok() {
                            dc2.evict_expired();
                        }
                    });
                    e.disk_cache = Some(dc);
                }
                // The library metadata cache holds library.key, so its folder is private.
                if create_private_dir(&cache_base) {
                    e.lib_store = Some(Arc::new(Store::new(&cache_base)));
                }
            }

            let export_cache: Option<Arc<dyn bad_apple_export::AudioCache>> = e
                .disk_cache
                .as_ref()
                .map(|dc| Arc::new(DiskAudioCache(dc.clone())) as Arc<dyn bad_apple_export::AudioCache>);
            let w = weak.clone();
            e.export = Some(bad_apple_export::Manager::new(
                Some(pm),
                Some(Arc::new(move |ev| {
                    if let Some(e) = w.upgrade() {
                        e.events.emit("export", &ev);
                    }
                })),
                ExportOptions {
                    cache: export_cache,
                    floor_bps: cfg.export_floor_kbps << 10,
                    output_roots: export_roots(),
                    more_roots: Some(Arc::new(picked_export_roots)),
                    ..Default::default()
                },
            ));

            // The clients that reach Apple.
            e.with_network_in_place();
            e.autoeq = Some(Arc::new(bad_apple_dsp::autoeq::AutoEq::new()));
            e.spatial_dir = Some(bad_apple_appdir::config());
            e.direct = Arc::new(crate::direct::Direct::new(crate::direct::platform_factory()));
            // The engine's own player answers the playback routes wherever the platform has an audio output.
            e.direct.set_enabled(e.direct.supported());
            // Fill this machine's AutoEQ preset cache in the background, a couple of minutes after start so playback is not
            // competed with. Resumable and polite (one request at a time); ADAM_AUTOEQ_WARM=0 turns it off.
            if let Some(eq) = e.autoeq.clone()
                && std::env::var("ADAM_AUTOEQ_WARM").as_deref() != Ok("0")
            {
                let ctx = e.shutdown_ctx.clone();
                std::thread::spawn(move || {
                    if ctx.sleep(Duration::from_secs(120)).is_ok() {
                        eq.warm(&ctx, Duration::from_millis(750));
                    }
                });
            }
            e
        });

        crate::handlers::vseg::install_release_hook(&engine);
        let mut app = App::new(port);
        app.api_token = std::env::var("ADAM_API_TOKEN").unwrap_or_default();
        app.allow_local_origins = std::env::var("ADAM_ALLOW_LOCAL_ORIGINS").as_deref() == Ok("1");
        let mut mux: Mux<Handler> = Mux::new();
        // fonts/ next to the engine binary, so the web view can load SF Pro through @font-face.
        let fonts = exe_dir().map(|d| d.join("fonts"));
        crate::handlers::register_all(&engine, &mut mux, fonts);
        app.mux = mux;
        eprintln!(
            "INFO engine setup total={:?} player={}",
            setup_start.elapsed(),
            engine.direct.supported()
        );
        let (drm_ready, _) = *flags.lock().unwrap_or_else(|x| x.into_inner());
        let session_dir = session_dir_out.lock().unwrap_or_else(|x| x.into_inner()).clone();
        ApiServer {
            engine,
            app: Arc::new(app),
            session_dir,
            drm_ready,
            session_lock: Mutex::new(None),
            server: Mutex::new(None),
        }
    }

    /// An engine that is already built, with its routes: what [`ApiServer::new`] ends with, and what a test starts from.
    pub fn with_engine(engine: Arc<Engine>, app: App, session_dir: PathBuf, drm_ready: bool) -> ApiServer {
        ApiServer {
            engine,
            app: Arc::new(app),
            session_dir,
            drm_ready,
            session_lock: Mutex::new(None),
            server: Mutex::new(None),
        }
    }

    /// `Start`: acquires the exclusive session lock, binds the listener and serves in the background. When another engine
    /// instance already owns the session this fails, so two never share the single-user Apple session.
    pub fn start(&self) -> Result<(), String> {
        self.start_with_cert_dir(std::env::var_os(LOOPBACK_CERT_DIR_ENV).map(PathBuf::from))
    }

    /// [`start`](Self::start) publishing the loopback certificate into `cert_dir` (`ADAM_LOOPBACK_CERT_DIR`).
    pub fn start_with_cert_dir(&self, cert_dir: Option<PathBuf>) -> Result<(), String> {
        let e = &self.engine;
        if self.drm_ready {
            let lock = acquire_session_lock(&self.session_dir).map_err(|err| format!("acquire session lock: {err}"))?;
            *self.session_lock.lock().unwrap_or_else(|x| x.into_inner()) = lock;
        }
        // With the lock held this process owns the session: only now may a sign-out left on disk be completed.
        if let Some(dm) = &e.dm {
            dm.begin_service();
        }
        // As the Go engine does after applying the saved EQ at start (the player reads it when a track loads).
        e.events.emit("eq", &serde_json::json!({"target": "active"}));
        let eager_start = self.drm_ready && e.session.as_ref().is_some_and(|s| s.has_session());
        let release_lock = || {
            if let Some(mut l) = self.session_lock.lock().unwrap_or_else(|x| x.into_inner()).take() {
                let _ = l.release();
            }
        };
        // All internal engine communication is encrypted on localhost. Electron trusts this loopback certificate.
        let cert: LoopbackCert = match loopback_cert() {
            Ok(c) => c,
            Err(err) => {
                eprintln!("ERROR loopback TLS setup failed err={err}");
                release_lock();
                return Err(format!("TLS setup failed: {err}"));
            }
        };
        // The process that started the engine pins this certificate, so the files must exist before the first handshake.
        if let Some(dir) = cert_dir.filter(|d| !d.as_os_str().is_empty())
            && let Err(err) = publish_loopback_cert(&dir, &cert)
        {
            eprintln!(
                "ERROR cannot publish the loopback certificate dir={} err={err}",
                dir.display()
            );
            release_lock();
            return Err(format!("publish loopback certificate: {err}"));
        }
        let check_peers = std::env::var("ADAM_ALLOW_OTHER_USERS").as_deref() != Ok("1");
        // A previous run killed outright left its unfinished downloads. They are swept only now, with the session lock and the
        // port taken and before the first request: an engine that fails to start must not delete a running one's downloads.
        let sweep = || {
            if let Some(dc) = &e.disk_cache {
                dc.remove_in_flight();
            }
        };
        let server = match serve::start_after_bind(self.app.clone(), e.port, &cert, check_peers, sweep) {
            Ok(s) => s,
            Err(err) => {
                release_lock();
                return Err(err.to_string());
            }
        };
        eprintln!("INFO Apple Music API (TLS) ready addr=https://127.0.0.1:{}", e.port);
        *self.server.lock().unwrap_or_else(|x| x.into_inner()) = Some(server);

        // Eager start now that the session lock is held: the backend initialises asynchronously and FairPlay may not be ready
        // at once, so retry with a growing delay until ready or 30 s have passed.
        if eager_start && let Some(dm) = e.dm.clone() {
            std::thread::spawn(move || {
                let (ctx, _c) = Context::background().with_timeout(Duration::from_secs(30));
                let mut delay = Duration::from_millis(500);
                loop {
                    use bad_apple_drm::backend::DrmProvider;
                    match dm.get_account(&ctx) {
                        Ok(_) => return,
                        Err(err) => {
                            if ctx.sleep(delay).is_err() {
                                eprintln!("WARN DRM auto-start: backend not ready after 30s err={err}");
                                return;
                            }
                            if delay < Duration::from_secs(5) {
                                delay *= 2;
                            }
                        }
                    }
                }
            });
        }
        Ok(())
    }

    /// Answers a request in this process, through the same guard and routes as the loopback server, for a client that embeds
    /// the engine. `target` is the path with its query. Returns the status and the body (a streamed body is read to its end).
    pub fn call(&self, method: &str, target: &str, body: Option<&[u8]>) -> (u16, Vec<u8>) {
        self.call_with(method, target, None, body)
    }

    /// Closes the loopback port to every other program, for an app that only uses [`ApiServer::call`]: unless
    /// `ADAM_API_TOKEN` names one, a secret is made that nobody is told. Call it before the server is shared.
    pub fn require_token(&mut self) {
        let Some(app) = Arc::get_mut(&mut self.app) else {
            return;
        };
        if app.api_token.is_empty() {
            let mut raw = [0u8; 32];
            if getrandom::fill(&mut raw).is_ok() {
                app.api_token = raw.iter().map(|b| format!("{b:02x}")).collect();
            }
        }
    }

    /// [`ApiServer::call`] with one more request header (the identity routes want their change token).
    pub fn call_with(
        &self,
        method: &str,
        target: &str,
        header: Option<(&str, &str)>,
        body: Option<&[u8]>,
    ) -> (u16, Vec<u8>) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let req = crate::app::Request {
            method: method.to_owned(),
            path: path.to_owned(),
            raw_query: query.to_owned(),
            host: format!("127.0.0.1:{}", self.engine.port),
            headers: body
                .map(|_| ("content-type".to_owned(), "application/json".to_owned()))
                .into_iter()
                .chain(header.map(|(k, v)| (k.to_owned(), v.to_owned())))
                .chain((!self.app.api_token.is_empty()).then(|| ("x-api-token".to_owned(), self.app.api_token.clone())))
                .collect(),
            body: body.map(<[u8]>::to_vec).unwrap_or_default(),
            params: Vec::new(),
            ctx: Context::background(),
        };
        let resp = self.app.handle(req);
        let bytes = match resp.body {
            crate::app::Body::Empty => Vec::new(),
            crate::app::Body::Bytes(b) => b,
            crate::app::Body::Stream(mut r) => {
                let mut v = Vec::new();
                let _ = std::io::Read::read_to_end(&mut r, &mut v);
                v
            }
        };
        (resp.status, bytes)
    }

    /// `Stop`: shuts the HTTP server and the DRM backend down. The session files are kept, so the next start reuses the
    /// session.
    pub fn stop(&self) {
        let e = &self.engine;
        // The player first, so audio cuts off at once: the device is released and, on Linux, a card PipeWire freed is given back.
        e.direct.shutdown();
        // End the background work.
        e.shutdown_stop();
        if let Some(em) = &e.export {
            em.stop();
        }
        if let Some(s) = &e.scheduler {
            s.stop();
        }
        if let Some(pm) = &e.pm {
            pm.close();
        }
        // Stop the DRM layer so it does not keep running as an orphan.
        if let Some(dm) = &e.dm {
            dm.shutdown();
        }
        if let Some(s) = self.server.lock().unwrap_or_else(|x| x.into_inner()).take() {
            s.stop(Duration::from_secs(5));
        }
        // Nothing can write now: drop the unfinished downloads instead of leaving them for the next start.
        if let Some(dc) = &e.disk_cache {
            dc.remove_in_flight();
        }
        // The session lock goes last, after the backend is fully stopped. With no DRM layer Start never took it.
        if let Some(mut l) = self.session_lock.lock().unwrap_or_else(|x| x.into_inner()).take() {
            let _ = l.release();
        }
    }
}

fn create_private_dir(p: &Path) -> bool {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Pin, http1};
    use base64::Engine as _;
    use rustls::pki_types::ServerName;

    fn server(port: u16) -> ApiServer {
        let e = Arc::new(Engine::bare(port));
        let mut app = App::new(port);
        crate::handlers::system::register(&e, &mut app.mux);
        ApiServer::with_engine(e, app, PathBuf::new(), false)
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        l.local_addr().expect("addr").port()
    }

    fn pem_to_der(pem: &str) -> Vec<u8> {
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        base64::engine::general_purpose::STANDARD.decode(body).expect("base64")
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    #[test]
    fn start_serves_over_pinned_loopback_tls_and_stop_releases_the_port() {
        let certs = tempfile::tempdir().expect("tempdir");
        let port = free_port();
        let s = server(port);
        s.start_with_cert_dir(Some(certs.path().to_path_buf())).expect("start");
        let pem = std::fs::read_to_string(certs.path().join("loopback-cert.pem"))
            .expect("the certificate was not published before serving");
        let der = pem_to_der(&pem);
        let addr: std::net::SocketAddr = ([127, 0, 0, 1], port).into();
        let got = rt().block_on(http1(
            addr,
            &der,
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        ));
        assert!(
            got.starts_with("HTTP/1.1 200") && got.trim_end().ends_with("{\"status\":\"ok\"}"),
            "{got}"
        );

        // A client that does not hold the pinned certificate is refused at the handshake.
        let refused = rt().block_on(async {
            let cfg = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                rustls::crypto::aws_lc_rs::default_provider(),
            ))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(b"some other certificate".to_vec())))
            .with_no_client_auth();
            let tcp = tokio::net::TcpStream::connect(addr).await.expect("tcp");
            tokio_rustls::TlsConnector::from(Arc::new(cfg))
                .connect(ServerName::try_from("localhost").expect("name"), tcp)
                .await
                .is_err()
        });
        assert!(
            refused,
            "a client with another certificate pinned accepted the engine's"
        );

        s.stop();
        assert!(
            std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_err(),
            "the port still accepts connections after stop"
        );
    }

    #[test]
    fn a_required_token_refuses_other_callers_and_not_our_own() {
        let mut s = server(free_port());
        s.require_token();
        let outsider = crate::app::Request {
            method: "GET".into(),
            path: "/api/v1/status".into(),
            raw_query: String::new(),
            host: "127.0.0.1".into(),
            headers: Vec::new(),
            body: Vec::new(),
            params: Vec::new(),
            ctx: Context::background(),
        };
        assert_eq!(s.app.handle(outsider).status, 401);
        assert_eq!(s.call("GET", "/api/v1/status", None).0, 200);
    }

    #[test]
    fn start_fails_cleanly_when_the_port_is_taken() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let s = server(l.local_addr().expect("addr").port());
        assert!(
            s.start_with_cert_dir(None).is_err(),
            "start succeeded on a port that is already in use"
        );
    }

    #[test]
    fn start_releases_the_port_when_the_pinned_cert_cannot_be_published() {
        let d = tempfile::tempdir().expect("tempdir");
        let not_a_dir = d.path().join("file");
        std::fs::write(&not_a_dir, "x").expect("write");
        let port = free_port();
        let s = server(port);
        assert!(
            s.start_with_cert_dir(Some(not_a_dir.join("sub"))).is_err(),
            "start succeeded although the certificate could not be published for pinning"
        );
        std::net::TcpListener::bind(("127.0.0.1", port)).expect("a failed start left the port bound");
    }

    #[test]
    fn setting_up_the_disk_cache_leaves_unfinished_downloads_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tmp = dir.path().join("1-alac.m4a.tmp");
        let stale = dir.path().join("2-alac.m4a");
        std::fs::write(&tmp, "half").expect("write");
        std::fs::write(&stale, "old").expect("write");
        assert!(open_disk_cache(dir.path()).is_some());
        assert!(tmp.exists(), "building the server deleted a running engine's download");
        assert!(!stale.exists(), "the outdated lossless file was kept");
    }

    #[test]
    fn only_an_engine_that_takes_the_port_sweeps_unfinished_downloads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let tmp = dir.path().join("1-aac.m4a.tmp");
        std::fs::write(&tmp, "half").expect("write");
        let engine = |port: u16| {
            let mut e = Engine::bare(port);
            e.disk_cache = Some(bad_apple_diskcache::Cache::new(dir.path()).expect("cache"));
            ApiServer::with_engine(Arc::new(e), App::new(port), PathBuf::new(), false)
        };
        let running = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        assert!(
            engine(running.local_addr().expect("addr").port())
                .start_with_cert_dir(None)
                .is_err()
        );
        assert!(tmp.exists(), "a failed start deleted the running engine's download");
        let s = engine(free_port());
        s.start_with_cert_dir(None).expect("start");
        assert!(!tmp.exists(), "the orphaned download was not swept");
        s.stop();
    }
}

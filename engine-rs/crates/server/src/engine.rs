//! `APIServer`'s state: the subsystems the handlers use. Every optional piece is `None` where Go's is nil (no DRM layer, no disk
//! cache, no libvlc), and the handlers answer for that case.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bad_apple_ampapi::Api;
use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::ring::Buffer;
use bad_apple_diskcache::Cache;
use bad_apple_drm::manager::DrmManager;
use bad_apple_export::Manager as ExportManager;
use bad_apple_http::HttpGet;
use bad_apple_library::Store;
use bad_apple_lyrics::Lyrics;
use bad_apple_prefetch::Scheduler;
use bad_apple_vlc::Player;

use crate::breaker::CircuitBreaker;
use crate::events::{EpochManager, EventBus};
use crate::gates::{AlacGate, LoadOrder, VlcGate};
use crate::handlers::identity::IdentityApi;
use crate::lifecycle::Lifecycle;

pub struct Engine {
    pub port: u16,
    pub epoch: Arc<EpochManager>,
    pub events: Arc<EventBus>,
    /// Session-open latency (ms) of the last 100 opens.
    pub open_latency: Buffer,
    /// Fast-fails session opens after repeated failures.
    pub open_cb: CircuitBreaker,
    /// `None` in a build with no DRM layer.
    pub dm: Option<Arc<DrmManager>>,
    pub scheduler: Option<Arc<Scheduler>>,
    pub disk_cache: Option<Cache>,
    /// What resolving a song came to, kept so a replay starts without the lookups (`None`: `ADAM_NO_FAST_START=1`).
    pub fast_start: Option<Arc<bad_apple_apple::FastStart>>,
    /// `None` when libvlc is not available.
    pub vlc: Option<Arc<Player>>,
    /// The opt-in direct-output player (off until the app switches it on).
    pub direct: Arc<crate::direct::Direct>,
    /// `None` when the library store is not initialised.
    pub lib_store: Option<Arc<Store>>,
    /// The Apple catalog client (developer token lookup).
    pub amp: Option<Arc<Api>>,
    pub lyrics: Option<Arc<Lyrics>>,
    /// The headphone EQ client and its stored settings; `None` until the engine is assembled (a bare engine must not touch
    /// the user's config directory).
    pub autoeq: Option<Arc<bad_apple_dsp::autoeq::AutoEq>>,
    /// Where the Atmos output layout is saved; `None` on a bare engine, which must not write the user's config.
    pub spatial_dir: Option<std::path::PathBuf>,
    /// `artworkClient`: proxies artwork and the artist catalog (10 s timeout).
    pub artwork_http: Option<Arc<dyn HttpGet>>,
    /// Epoch advances and the FairPlay session-age clock.
    pub lifecycle: Arc<Lifecycle>,
    /// The configured DRM backend name (`adamplay`), empty when there is none.
    pub backend_name: String,
    /// The device identity store and the token its changes need.
    pub identity: IdentityApi,
    /// The playback session manager (`pm`).
    pub pm: Option<Arc<bad_apple_playback::Manager>>,
    /// Foreground-first scheduling of ALAC cache downloads.
    pub alac: Arc<AlacGate>,
    /// Which playback session owns the libvlc player.
    pub vlc_gate: VlcGate,
    /// `/vlc/load` requests in arrival order.
    pub vlc_loads: LoadOrder,
    /// The track playing through the exact EQ, if any (see `eqplay`).
    pub(crate) vlc_exact: Mutex<Option<Arc<crate::eqplay::Shared>>>,
    /// Asset ids of music videos whose faststart file was written with caching disabled, to be removed at release.
    pub mv_ephemeral: Mutex<HashSet<String>>,
    /// Segmented-video producers by playback session id.
    pub vseg_states: Mutex<HashMap<String, Arc<crate::handlers::vseg::VsegState>>>,
    /// The export job manager (`em`).
    pub export: Option<Arc<ExportManager>>,
    /// The bearer token cached from the most recent browser request.
    cached_token: Mutex<String>,
    /// The MusicKit JS Music-User-Token pushed by the renderer.
    mk_music_token: Mutex<String>,
    /// The session files (`mediaUserToken`, storefront); present even when there is no DRM layer.
    pub session: Option<Arc<bad_apple_drm::session::SessionManager>>,
    /// Cancelled by `stop`, to end background work and open event streams.
    pub shutdown_ctx: Context,
    shutdown: Canceller,
}

impl Engine {
    /// A server with nothing optional attached.
    pub fn bare(port: u16) -> Engine {
        let epoch = Arc::new(EpochManager::new());
        let (shutdown_ctx, shutdown) = Context::background().with_cancel();
        let lifecycle = Arc::new(Lifecycle::new(epoch.clone()));
        Engine {
            port,
            events: Arc::new(EventBus::new(epoch.clone())),
            epoch,
            open_latency: Buffer::new(100),
            open_cb: CircuitBreaker::new(3, Duration::from_secs(60)),
            dm: None,
            scheduler: None,
            disk_cache: None,
            fast_start: None,
            vlc: None,
            direct: Arc::new(crate::direct::Direct::unsupported()),
            lib_store: None,
            amp: None,
            lyrics: None,
            autoeq: None,
            spatial_dir: None,
            export: None,
            vseg_states: Mutex::new(HashMap::new()),
            lifecycle,
            backend_name: String::new(),
            identity: IdentityApi::default(),
            pm: None,
            alac: Arc::new(AlacGate::new()),
            vlc_gate: VlcGate::default(),
            vlc_loads: LoadOrder::default(),
            vlc_exact: Mutex::new(None),
            mv_ephemeral: Mutex::new(HashSet::new()),
            artwork_http: None,
            cached_token: Mutex::new(String::new()),
            mk_music_token: Mutex::new(String::new()),
            session: None,
            shutdown_ctx,
            shutdown,
        }
    }

    /// The clients that reach Apple: catalog, lyrics and the artwork proxy.
    pub fn with_network(mut self) -> Engine {
        self.with_network_in_place();
        self
    }

    /// [`with_network`](Self::with_network) on an engine that is still being built.
    pub fn with_network_in_place(&mut self) {
        let plain: Arc<dyn HttpGet> = Arc::new(bad_apple_http::Client::new(Duration::from_secs(30)));
        self.amp = Some(Arc::new(Api::new(plain.clone())));
        self.lyrics = Some(Arc::new(Lyrics::new(plain)));
        self.artwork_http = Some(Arc::new(bad_apple_http::Client::new(Duration::from_secs(10))));
    }

    /// `webSessionTokens`: only what the web player supplied (never the credential files, which the session manager consults
    /// itself): the token source for the DRM session.
    pub fn web_music_token(&self) -> String {
        self.mk_music_token.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// `mediaUserToken`: the token in the session files (empty when there is none).
    pub fn media_user_token(&self) -> String {
        self.session.as_ref().map(|s| s.read_music_token()).unwrap_or_default()
    }

    /// `storefront`: the session's storefront id, normalised (empty when there is none).
    pub fn storefront(&self) -> String {
        let Some(session) = &self.session else {
            return String::new();
        };
        let sf = session.read_storefront_id();
        if sf.is_empty() {
            return sf;
        }
        bad_apple_drm::session::normalize_storefront_id(&sf).to_owned()
    }

    /// `drmCapabilities`: what the DRM layer can decrypt right now (nothing without one).
    pub fn drm_capabilities(&self) -> bad_apple_drm::state::CapabilityState {
        self.dm.as_ref().map(|dm| dm.status().capabilities).unwrap_or_default()
    }

    /// Blocks while the DRM layer is still starting (FairPlay initialising, or the backend about to start), so a track asked for
    /// at launch is not opened as AAC just because the lossless layer has not finished coming up. Returns at once when it is
    /// ready, failed, off, or has not begun (a state it only leaves when a session is reported: waits `grace` for that).
    pub fn wait_drm_ready(&self, grace: std::time::Duration, limit: std::time::Duration) {
        use bad_apple_drm::state::{FairPlayState, ManagerState, ProcessState};
        let Some(dm) = &self.dm else { return };
        let start = std::time::Instant::now();
        loop {
            let st = dm.status().state;
            let done = matches!(st.fairplay, FairPlayState::Ready | FairPlayState::Failed)
                || matches!(st.manager, ManagerState::Disabled | ManagerState::Failed | ManagerState::ShuttingDown)
                || st.process == ProcessState::Failed;
            let starting = st.fairplay == FairPlayState::Initializing
                || st.process == ProcessState::Starting
                || st.manager == ManagerState::Initializing;
            let waited = start.elapsed();
            if done || waited >= limit || (!starting && waited >= grace) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// `token`: the cached bearer token.
    pub fn token(&self) -> String {
        self.cached_token.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// `setToken`: an empty token is ignored.
    pub fn set_token(&self, tok: &str) {
        if !tok.is_empty() {
            *self.cached_token.lock().unwrap_or_else(|e| e.into_inner()) = tok.to_owned();
        }
    }

    /// `musicUserToken`: the one the renderer pushed, else the session's.
    pub fn music_user_token(&self) -> String {
        let t = self.mk_music_token.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if t.is_empty() { self.media_user_token() } else { t }
    }

    /// `setMusicUserToken`: a changed token reports the web session to the DRM layer, which starts its backend.
    pub fn set_music_user_token(&self, tok: &str) {
        if tok.is_empty() {
            return;
        }
        let changed = {
            let mut g = self.mk_music_token.lock().unwrap_or_else(|e| e.into_inner());
            let c = *g != tok;
            *g = tok.to_owned();
            c
        };
        if changed && let Some(dm) = &self.dm {
            dm.note_web_session();
        }
    }

    /// Signals the background work and the event streams to end.
    pub fn shutdown_stop(&self) {
        self.shutdown.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build with no DRM layer reports no capabilities, so nothing lossless is ever opened.
    #[test]
    fn drm_capabilities_are_none_without_a_layer() {
        assert_eq!(
            Engine::bare(20025).drm_capabilities(),
            bad_apple_drm::state::CapabilityState::default()
        );
    }
}

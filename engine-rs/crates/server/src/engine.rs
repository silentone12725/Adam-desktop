//! `APIServer`'s state: the subsystems the handlers use. Every optional piece is `None` where Go's is nil (no DRM layer, no disk
//! cache, no libvlc), and the handlers answer for that case.

use std::sync::Arc;
use std::time::Duration;

use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::ring::Buffer;
use bad_apple_diskcache::Cache;
use bad_apple_drm::manager::DrmManager;
use bad_apple_prefetch::Scheduler;
use bad_apple_vlc::Player;

use crate::breaker::CircuitBreaker;
use crate::events::{EpochManager, EventBus};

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
    /// `None` when libvlc is not available.
    pub vlc: Option<Arc<Player>>,
    /// Cancelled by `stop`, to end background work and open event streams.
    pub shutdown_ctx: Context,
    shutdown: Canceller,
}

impl Engine {
    /// A server with nothing optional attached.
    pub fn bare(port: u16) -> Engine {
        let epoch = Arc::new(EpochManager::new());
        let (shutdown_ctx, shutdown) = Context::background().with_cancel();
        Engine {
            port,
            events: Arc::new(EventBus::new(epoch.clone())),
            epoch,
            open_latency: Buffer::new(100),
            open_cb: CircuitBreaker::new(3, Duration::from_secs(60)),
            dm: None,
            scheduler: None,
            disk_cache: None,
            vlc: None,
            shutdown_ctx,
            shutdown,
        }
    }

    /// Signals the background work and the event streams to end.
    pub fn shutdown_stop(&self) {
        self.shutdown.cancel();
    }
}

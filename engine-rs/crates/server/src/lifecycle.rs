//! `engineLifecycle`: the single coordinator through which subsystems signal authoritative engine state changes. Callers
//! name the change and the epoch advances with the right reason; the FairPlay session-age clock lives here too.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use crate::events::{EpochManager, EpochReason};

/// Apple's approximate FairPlay session lifetime.
pub const DRM_SESSION_TTL: Duration = Duration::from_secs(24 * 3600);
/// A proactive refresh event fires this long before the expected expiry.
pub const DRM_REFRESH_LEAD_TIME: Duration = Duration::from_secs(5 * 60);

struct Ready {
    /// FairPlay is ready now; further ready snapshots are the same session.
    active: bool,
    /// When FairPlay readiness was last achieved.
    since: Option<SystemTime>,
    /// Cancels the previous refresh timer.
    timer: Option<Arc<(Mutex<bool>, Condvar)>>,
}

pub struct Lifecycle {
    epoch: Arc<EpochManager>,
    /// Tracks session transitions.
    last_session: Mutex<String>,
    ready: Mutex<Ready>,
}

impl Lifecycle {
    pub fn new(epoch: Arc<EpochManager>) -> Lifecycle {
        Lifecycle {
            epoch,
            last_session: Mutex::new(String::new()),
            ready: Mutex::new(Ready {
                active: false,
                since: None,
                timer: None,
            }),
        }
    }

    /// `OnDRMStateChanged`: advances the epoch when the DRM session string changes. Repeated calls with the same value are
    /// no-ops.
    pub fn on_drm_state_changed(&self, session: &str) {
        let mut g = self.last_session.lock().unwrap_or_else(|e| e.into_inner());
        if *g != session {
            *g = session.to_owned();
            drop(g);
            self.epoch.advance(EpochReason::SessionChanged);
        }
    }

    /// `OnFairPlayReady`: resets the session-age clock and schedules `on_refresh_due` shortly before the session expires, so
    /// the page can pre-warm before it does and avoid the lossless stall.
    pub fn on_fair_play_ready(&self, on_refresh_due: impl FnOnce() + Send + 'static) {
        self.on_fair_play_ready_after(DRM_SESSION_TTL - DRM_REFRESH_LEAD_TIME, on_refresh_due);
    }

    /// [`on_fair_play_ready`](Self::on_fair_play_ready) with the refresh due after `delay` (a test makes it short).
    pub fn on_fair_play_ready_after(&self, delay: Duration, on_refresh_due: impl FnOnce() + Send + 'static) {
        let mut g = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        // Every DRM snapshot that carries "ready" arrives here, not only the transition into it: a later event must not
        // restart the session-age clock or push the refresh back.
        if g.active {
            return;
        }
        g.active = true;
        g.since = Some(SystemTime::now());
        if let Some(t) = g.timer.take() {
            cancel(&t);
        }
        let t = Arc::new((Mutex::new(false), Condvar::new()));
        g.timer = Some(t.clone());
        std::thread::spawn(move || {
            let (m, cv) = &*t;
            let mut cancelled = m.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + delay;
            while !*cancelled {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    drop(cancelled);
                    on_refresh_due();
                    return;
                }
                cancelled = cv.wait_timeout(cancelled, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        });
    }

    /// `OnFairPlayLost`: ends the ready period begun by `on_fair_play_ready`: the next ready snapshot is a new session.
    pub fn on_fair_play_lost(&self) {
        let mut g = self.ready.lock().unwrap_or_else(|e| e.into_inner());
        g.active = false;
        if let Some(t) = g.timer.take() {
            cancel(&t);
        }
    }

    /// `DRMReadySince`: when FairPlay readiness was last achieved (`None` if never).
    pub fn drm_ready_since(&self) -> Option<SystemTime> {
        self.ready.lock().unwrap_or_else(|e| e.into_inner()).since
    }
}

fn cancel(t: &Arc<(Mutex<bool>, Condvar)>) {
    *t.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    t.1.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_epoch_starts_at_generation_one_and_advances_with_its_reason() {
        let before = time::OffsetDateTime::now_utc();
        let em = EpochManager::new();
        let after = time::OffsetDateTime::now_utc();
        let cur = em.current();
        assert_eq!((cur.generation, cur.reason), (1, EpochReason::EngineStart));
        assert!(cur.since >= before && cur.since <= after, "since is a recent timestamp");
        let info = em.advance(EpochReason::SessionChanged);
        assert_eq!((info.generation, info.reason), (2, EpochReason::SessionChanged));
        assert_eq!(em.advance(EpochReason::SessionChanged).generation, 3);
        assert_eq!(em.current().generation, 3, "current reflects the latest advance");
    }

    #[test]
    fn the_epoch_advances_only_when_the_session_changes() {
        let epoch = Arc::new(EpochManager::new());
        let l = Lifecycle::new(epoch.clone());
        let g0 = epoch.current().generation;
        l.on_drm_state_changed("a");
        l.on_drm_state_changed("a");
        assert_eq!(epoch.current().generation, g0 + 1);
        l.on_drm_state_changed("b");
        assert_eq!(epoch.current().generation, g0 + 2);
    }

    #[test]
    fn the_ready_time_is_unset_before_ready_and_set_to_now_after() {
        let l = Lifecycle::new(Arc::new(EpochManager::new()));
        assert!(l.drm_ready_since().is_none(), "zero before OnFairPlayReady");
        let before = SystemTime::now();
        l.on_fair_play_ready(|| {});
        let after = SystemTime::now();
        let ts = l.drm_ready_since().expect("set");
        assert!(ts >= before && ts <= after, "{ts:?} not in [{before:?}, {after:?}]");
        l.on_fair_play_lost();
    }

    #[test]
    fn the_refresh_callback_fires_once_when_it_is_due() {
        let l = Lifecycle::new(Arc::new(EpochManager::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let tx2 = tx.clone();
        l.on_fair_play_ready_after(Duration::from_millis(10), move || {
            let _ = tx.send(());
        });
        // A second ready snapshot of the same session must not schedule a second timer.
        l.on_fair_play_ready_after(Duration::from_millis(10), move || {
            let _ = tx2.send(());
        });
        rx.recv_timeout(Duration::from_millis(500))
            .expect("the proactive refresh callback was not fired");
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the refresh fired twice"
        );
    }

    #[test]
    fn a_lost_session_cancels_its_timer() {
        let l = Lifecycle::new(Arc::new(EpochManager::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        l.on_fair_play_ready_after(Duration::from_millis(50), move || {
            let _ = tx.send(());
        });
        l.on_fair_play_lost();
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "a cancelled timer fired"
        );
    }

    #[test]
    fn a_second_ready_snapshot_does_not_restart_the_clock_and_loss_does() {
        let l = Lifecycle::new(Arc::new(EpochManager::new()));
        assert!(l.drm_ready_since().is_none());
        l.on_fair_play_ready(|| {});
        let first = l.drm_ready_since().expect("since");
        std::thread::sleep(Duration::from_millis(5));
        l.on_fair_play_ready(|| {});
        assert_eq!(l.drm_ready_since(), Some(first));
        l.on_fair_play_lost();
        std::thread::sleep(Duration::from_millis(5));
        l.on_fair_play_ready(|| {});
        assert!(l.drm_ready_since() > Some(first));
        l.on_fair_play_lost(); // stops the timer thread
    }
}

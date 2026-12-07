//! `throttle.go`: bandwidth scheduling between playback and exports.
//!
//! Playback owns the bandwidth budget; exports are opportunistic background consumers. While playback streams, the
//! export's network stream is throttled by an AIMD controller (additive increase, multiplicative decrease, the shape of
//! TCP and of LEDBAT-style "scavenger" transports) driven by how fast playback is actually fetching. The export never
//! pauses: every finite limit is clamped to the floor. A floor rather than a hard pause also keeps the CDN body flowing,
//! since the CBCS stall detector aborts a download whose body delivers fewer than 256 bytes in 30 s, which any sane floor
//! comfortably exceeds.
//!
//! Backpressure reaches the network because the pipeline joins its stages with pipes and sources read segments one after
//! the other: slowing the export's final writer slows its reads.

use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;

/// The export never goes below this rate (128 KiB/s).
pub const DEFAULT_FLOOR_BPS: f64 = (128 << 10) as f64;
/// The conservative rate when playback appears (1 MiB/s).
pub const DEFAULT_START_BPS: f64 = (1 << 20) as f64;
/// The additive increase per tick (256 KiB/s).
pub const DEFAULT_STEP_BPS: f64 = (256 << 10) as f64;
/// The limiter's burst; a wait is always for no more than this.
pub const THROTTLE_BURST: usize = 64 << 10;
pub const THROTTLE_TICK: Duration = Duration::from_millis(500);

/// The hysteresis band on measured foreground throughput, in multiples of the foreground need: below `DECREASE_AT` back
/// off, above `INCREASE_AT` grow, in between hold. The gap keeps the limit from oscillating every tick.
pub const DECREASE_AT: f64 = 3.0;
pub const INCREASE_AT: f64 = 4.0;

/// The raw counters of `playback.Manager::foreground_stats`: active foreground streams, cumulative foreground bytes, and
/// the summed required rate (bytes/s) of the active streams.
pub type FgStatsFunc = Arc<dyn Fn() -> (i64, i64, i64) + Send + Sync>;

/// A rate: bytes per second, or infinite.
pub const INF: f64 = f64::INFINITY;

// ── the token bucket (golang.org/x/time/rate, the part used) ──

struct Bucket {
    limit: f64,
    burst: usize,
    tokens: f64,
    last: Instant,
}

/// `rate.Limiter`: a token bucket that refills at `limit` tokens a second up to `burst`.
pub struct Limiter {
    st: Mutex<Bucket>,
}

impl Limiter {
    pub fn new(limit: f64, burst: usize) -> Limiter {
        Limiter {
            st: Mutex::new(Bucket {
                limit,
                burst,
                tokens: burst as f64,
                last: Instant::now(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Bucket> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn advance(b: &mut Bucket, now: Instant) {
        if b.limit.is_infinite() {
            b.tokens = b.burst as f64;
        } else {
            let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
            b.tokens = (b.tokens + elapsed * b.limit).min(b.burst as f64);
        }
        b.last = now;
    }

    pub fn limit(&self) -> f64 {
        self.lock().limit
    }

    /// `SetLimit`: the tokens earned so far at the old rate are kept.
    pub fn set_limit(&self, l: f64) {
        let mut b = self.lock();
        Self::advance(&mut b, Instant::now());
        b.limit = l;
    }

    /// `WaitN`: blocks until `n` tokens are available, or the context ends first. `n` above the burst is an error on a
    /// finite limit.
    pub fn wait_n(&self, ctx: &Context, n: usize) -> Result<()> {
        let delay = {
            let mut b = self.lock();
            if n > b.burst && b.limit.is_finite() {
                return Err(anyhow!("rate: Wait(n={n}) exceeds limiter's burst {}", b.burst));
            }
            ctx.check()?;
            Self::advance(&mut b, Instant::now());
            b.tokens -= n as f64;
            if b.tokens >= 0.0 || b.limit.is_infinite() {
                return Ok(());
            }
            let wait = Duration::from_secs_f64(-b.tokens / b.limit);
            // A wait that would outlast the context's deadline fails now, without taking the tokens.
            if ctx.deadline().is_some_and(|d| Instant::now() + wait > d) {
                b.tokens += n as f64;
                return Err(anyhow!("rate: Wait(n={n}) would exceed context deadline"));
            }
            wait
        };
        if let Err(e) = ctx.sleep(delay) {
            // Cancelled while waiting: hand the tokens back.
            let mut b = self.lock();
            Self::advance(&mut b, Instant::now());
            b.tokens = (b.tokens + n as f64).min(b.burst as f64);
            return Err(e.into());
        }
        Ok(())
    }
}

/// What a throttled writer waits on.
pub trait Waiter: Send + Sync {
    fn wait_n(&self, ctx: &Context, n: usize) -> Result<()>;
}

impl Waiter for Limiter {
    fn wait_n(&self, ctx: &Context, n: usize) -> Result<()> {
        Limiter::wait_n(self, ctx, n)
    }
}

/// `throttledWriter`: rate-limits writes in chunks no larger than the limiter's burst (a wait for more than the burst is
/// refused on a finite limit).
pub struct ThrottledWriter<W: Write> {
    pub ctx: Context,
    pub w: W,
    pub lim: Arc<dyn Waiter>,
    pub chunk: usize,
}

impl<W: Write> ThrottledWriter<W> {
    /// Go's `Write`: how many bytes went through, and why it stopped if it did (a short write is `WriteZero`).
    pub fn write_counted(&mut self, p: &[u8]) -> (usize, Option<io::Error>) {
        let mut written = 0;
        let mut p = p;
        while !p.is_empty() {
            let n = p.len().min(self.chunk);
            if let Err(e) = self.lim.wait_n(&self.ctx, n) {
                return (written, Some(io::Error::other(e)));
            }
            let m = match self.w.write(&p[..n]) {
                Ok(m) => m,
                Err(e) => return (written, Some(e)),
            };
            written += m;
            if m < n {
                return (written, Some(io::Error::new(io::ErrorKind::WriteZero, "short write")));
            }
            p = &p[n..];
        }
        (written, None)
    }
}

impl<W: Write> Write for ThrottledWriter<W> {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        match self.write_counted(p) {
            (n, None) => Ok(n),
            (_, Some(e)) => Err(e),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleState {
    /// No playback: the limit is infinite.
    Unlimited,
    /// Playback just appeared: the start rate, a baseline taken, no evaluation yet.
    Starting,
    /// AIMD with hysteresis.
    Adaptive,
}

struct Ctl {
    state: ThrottleState,
    /// Meaningful when the state is not `Unlimited`.
    limit_bps: f64,
    /// The last value handed to `apply`.
    applied: f64,
    last_fg_bytes: i64,
    last_time: Instant,
}

struct Runner {
    stop: Arc<(Mutex<bool>, Condvar)>,
    handle: JoinHandle<()>,
}

/// `bwController`: adapts the shared export limiter to foreground playback.
///
/// The foreground need is a protection threshold, NOT an estimate of available bandwidth: measured playback throughput is
/// observed consumption, not link capacity. Do not turn this into "spare = link - playback" arithmetic.
pub struct BwController {
    pub lim: Arc<Limiter>,
    apply: Box<dyn Fn(f64) + Send + Sync>,
    stats: Option<FgStatsFunc>,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
    floor_bps: f64,
    start_bps: f64,
    step_bps: f64,
    ctl: Mutex<Ctl>,
    run: Mutex<Option<Runner>>,
    running: AtomicBool,
}

impl BwController {
    pub fn new(stats: Option<FgStatsFunc>, floor_bps: f64) -> Arc<BwController> {
        let lim = Arc::new(Limiter::new(INF, THROTTLE_BURST));
        let l2 = lim.clone();
        BwController::with_hooks(
            lim,
            stats,
            floor_bps,
            Box::new(Instant::now),
            Box::new(move |l| l2.set_limit(l)),
        )
    }

    /// A controller with its clock and its `SetLimit` replaced (tests count the calls and drive time by hand).
    pub fn with_hooks(
        lim: Arc<Limiter>,
        stats: Option<FgStatsFunc>,
        floor_bps: f64,
        now: Box<dyn Fn() -> Instant + Send + Sync>,
        apply: Box<dyn Fn(f64) + Send + Sync>,
    ) -> Arc<BwController> {
        let floor_bps = if floor_bps <= 0.0 { DEFAULT_FLOOR_BPS } else { floor_bps };
        let t = now();
        Arc::new(BwController {
            lim,
            apply,
            stats,
            now,
            floor_bps,
            start_bps: DEFAULT_START_BPS.max(floor_bps),
            step_bps: DEFAULT_STEP_BPS,
            ctl: Mutex::new(Ctl {
                state: ThrottleState::Unlimited,
                limit_bps: 0.0,
                applied: INF,
                last_fg_bytes: 0,
                last_time: t,
            }),
            run: Mutex::new(None),
            running: AtomicBool::new(false),
        })
    }

    fn ctl(&self) -> std::sync::MutexGuard<'_, Ctl> {
        self.ctl.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> ThrottleState {
        self.ctl().state
    }

    /// `applyLocked`: hands `l` to the limiter only when it differs from the last value.
    fn apply_locked(&self, c: &mut Ctl, l: f64) {
        if l == c.applied {
            return;
        }
        c.applied = l;
        (self.apply)(l);
    }

    /// `tick`: one controller step. Throughput is measured per interval (delta bytes over delta time), never as
    /// cumulative bytes over total time.
    pub fn tick(&self) {
        let Some(stats) = &self.stats else { return };
        let (active, fg_bytes, need) = stats();
        let now = (self.now)();
        let mut c = self.ctl();

        if active == 0 {
            if c.state != ThrottleState::Unlimited {
                c.state = ThrottleState::Unlimited;
                self.apply_locked(&mut c, INF);
            }
            // Always re-baseline so a later playback never measures across the idle gap.
            c.last_fg_bytes = fg_bytes;
            c.last_time = now;
            return;
        }
        match c.state {
            ThrottleState::Unlimited => {
                // Playback appeared: drop to a conservative rate at once and take a fresh baseline. The interval so far
                // is incomplete, so skip evaluation.
                c.state = ThrottleState::Starting;
                self.set_limit_locked(&mut c, self.start_bps);
                c.last_fg_bytes = fg_bytes;
                c.last_time = now;
                return;
            }
            ThrottleState::Starting => c.state = ThrottleState::Adaptive, // the first complete interval: evaluate below
            ThrottleState::Adaptive => {}
        }
        let dt = now.saturating_duration_since(c.last_time).as_secs_f64();
        let delta = fg_bytes - c.last_fg_bytes;
        c.last_fg_bytes = fg_bytes;
        c.last_time = now;
        if dt <= 0.0 {
            return;
        }
        let fg_bps = delta as f64 / dt;
        let mut next = c.limit_bps;
        if need <= 0 {
            // No threshold to protect against (should not happen: playback falls back to per-kind rates). Never grow
            // without evidence of headroom.
            next *= 0.5;
        } else if fg_bps < DECREASE_AT * need as f64 {
            next *= 0.5;
        } else if fg_bps > INCREASE_AT * need as f64 {
            next += self.step_bps;
        }
        self.set_limit_locked(&mut c, next);
    }

    /// `setLimitLocked`: clamps to the floor and applies only real changes.
    fn set_limit_locked(&self, c: &mut Ctl, bps: f64) {
        let bps = bps.max(self.floor_bps);
        c.limit_bps = bps;
        self.apply_locked(c, bps);
    }

    /// `currentLimit`: the finite limit in force, or `None` when unlimited.
    pub fn current_limit(&self) -> Option<i64> {
        let c = self.ctl();
        (c.state != ThrottleState::Unlimited).then_some(c.limit_bps as i64)
    }

    /// `start`: begins ticking for the duration of one export's network stream. The first tick runs synchronously so an
    /// export that starts during playback is throttled from its first byte.
    pub fn start(self: &Arc<Self>) {
        let mut run = self.run.lock().unwrap_or_else(|e| e.into_inner());
        if run.is_some() || self.stats.is_none() {
            return;
        }
        self.tick();
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let (me, s2) = (self.clone(), stop.clone());
        let handle = std::thread::spawn(move || {
            let (m, cv) = &*s2;
            let mut stopped = m.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                let (g, t) = cv
                    .wait_timeout(stopped, THROTTLE_TICK)
                    .unwrap_or_else(|e| e.into_inner());
                stopped = g;
                if *stopped {
                    return;
                }
                if t.timed_out() {
                    drop(stopped);
                    me.tick();
                    stopped = m.lock().unwrap_or_else(|e| e.into_inner());
                }
            }
        });
        self.running.store(true, Ordering::SeqCst);
        *run = Some(Runner { stop, handle });
    }

    /// `stop`: ends ticking and waits for the thread to exit before resetting to unlimited, so a late tick can never apply
    /// a limit to stale state.
    pub fn stop(&self) {
        let mut run = self.run.lock().unwrap_or_else(|e| e.into_inner());
        let Some(r) = run.take() else { return };
        *r.stop.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        r.stop.1.notify_all();
        let _ = r.handle.join();
        self.running.store(false, Ordering::SeqCst);
        let mut c = self.ctl();
        c.state = ThrottleState::Unlimited;
        self.apply_locked(&mut c, INF);
    }

    /// `writer`: wraps `w` so every byte waits on the shared export limiter.
    pub fn writer<W: Write>(&self, ctx: &Context, w: W) -> ThrottledWriter<W> {
        ThrottledWriter {
            ctx: ctx.clone(),
            w,
            lim: self.lim.clone(),
            chunk: THROTTLE_BURST,
        }
    }
}

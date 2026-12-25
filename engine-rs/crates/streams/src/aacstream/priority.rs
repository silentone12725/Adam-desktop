//! `priority.go`: the seek-priority gate for MV segment downloads.
//!
//! The CDN's bandwidth is shared across connections (one connection already saturates it, and N parallel ranges are no
//! faster), so while a seek producer fetches the segment the player is waiting on, the long-running from-0 producer must
//! not compete for it. [`hold_background`] parks every download whose context was not marked with
//! [`with_seek_priority`] until released.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bad_apple_core::context::{Context, CtxError};

#[derive(Clone, Copy)]
struct SeekPriority;

/// `WithSeekPriority`: downloads made under the returned context are exempt from holds.
pub fn with_seek_priority(ctx: &Context) -> Context {
    ctx.with_value(SeekPriority)
}

fn has_seek_priority(ctx: &Context) -> bool {
    ctx.value::<SeekPriority>().is_some()
}

struct Hold {
    holds: Mutex<usize>,
    cv: Condvar,
    /// Mirrors the count for a lock-free fast path.
    n: AtomicI32,
}

static BG: Hold = Hold {
    holds: Mutex::new(0),
    cv: Condvar::new(),
    n: AtomicI32::new(0),
};

/// The number of holds in force (for tests).
pub fn background_holds() -> i32 {
    BG.n.load(Ordering::SeqCst)
}

/// The release function of one hold. Releasing twice releases once.
#[derive(Clone)]
pub struct Release(Arc<ReleaseInner>);

struct ReleaseInner {
    done: AtomicBool,
    /// Wakes the cap timer when the hold is released first.
    wake: (Mutex<()>, Condvar),
}

impl Release {
    pub fn release(&self) {
        if self.0.done.swap(true, Ordering::SeqCst) {
            return;
        }
        self.0.wake.1.notify_all();
        let mut h = BG.holds.lock().unwrap_or_else(|e| e.into_inner());
        *h -= 1;
        BG.n.store(*h as i32, Ordering::SeqCst);
        if *h == 0 {
            BG.cv.notify_all();
        }
    }
}

/// `HoldBackground`: parks non-priority MV downloads until the returned release is called or `max_hold` passes,
/// whichever is first. Holds nest. The cap means a lost release can never park the from-0 producer for good.
pub fn hold_background(max_hold: Duration) -> Release {
    {
        let mut h = BG.holds.lock().unwrap_or_else(|e| e.into_inner());
        *h += 1;
        BG.n.store(*h as i32, Ordering::SeqCst);
    }
    let rel = Release(Arc::new(ReleaseInner {
        done: AtomicBool::new(false),
        wake: (Mutex::new(()), Condvar::new()),
    }));
    let timer = rel.clone();
    std::thread::spawn(move || {
        let (m, cv) = &timer.0.wake;
        let g = m.lock().unwrap_or_else(|e| e.into_inner());
        // A released hold must not leave its cap timer pending for the full duration.
        let _ = cv.wait_timeout_while(g, max_hold, |_| !timer.0.done.load(Ordering::SeqCst));
        timer.release();
    });
    rel
}

/// `waitBackground`: blocks a non-priority download while any hold is active.
pub fn wait_background(ctx: &Context) -> Result<(), CtxError> {
    if BG.n.load(Ordering::SeqCst) == 0 || has_seek_priority(ctx) {
        return Ok(());
    }
    let mut h = BG.holds.lock().unwrap_or_else(|e| e.into_inner());
    while *h != 0 {
        ctx.check()?;
        h = BG
            .cv
            .wait_timeout(h, Duration::from_millis(20))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    Ok(())
}

/// `gatedReader`: pauses reads of a background download while a hold is active, so the kernel's receive window closes
/// and the connection stops taking bandwidth.
pub struct GatedReader<R> {
    ctx: Context,
    r: R,
}

impl<R: Read> Read for GatedReader<R> {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        wait_background(&self.ctx).map_err(io::Error::other)?;
        self.r.read(p)
    }
}

/// `gate`: a priority download is returned as it is.
pub fn gate<'a, R: Read + Send + 'a>(ctx: &Context, r: R) -> Box<dyn Read + Send + 'a> {
    if has_seek_priority(ctx) {
        Box::new(r)
    } else {
        Box::new(GatedReader { ctx: ctx.clone(), r })
    }
}

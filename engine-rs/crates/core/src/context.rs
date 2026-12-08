//! A cancellation, deadline and value carrier (the part of Go's `context.Context` the engine uses).
//!
//! Cancelling a context cancels every context derived from it. Values are looked up by type, which is
//! how Go code used private key types (`seekTargetKey{}`, the aacstream licence parameters).

use std::any::{Any, TypeId};
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

/// Why a context is done; the two errors Go's `context` package defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtxError {
    Canceled,
    DeadlineExceeded,
}

impl fmt::Display for CtxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CtxError::Canceled => "context canceled",
            CtxError::DeadlineExceeded => "context deadline exceeded",
        })
    }
}

impl std::error::Error for CtxError {}

struct State {
    err: Option<CtxError>,
    children: Vec<Weak<Node>>,
}

struct Node {
    parent: Option<Context>,
    state: Mutex<State>,
    cv: Condvar,
    deadline: Option<Instant>,
    value: Option<(TypeId, Arc<dyn Any + Send + Sync>)>,
}

/// A cancellable, deadline-carrying, value-carrying context. Cheap to clone.
#[derive(Clone)]
pub struct Context(Arc<Node>);

/// Cancels the context it was made with (and everything derived from it), explicitly or on drop.
pub struct Canceller(Option<Context>);

impl Canceller {
    pub fn cancel(&self) {
        if let Some(c) = &self.0 {
            c.cancel_with(CtxError::Canceled);
        }
    }

    /// Lets go of the context without cancelling it: it then ends only with its parent. For work that keeps using the
    /// context after the code that made it has returned.
    pub fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for Canceller {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Context {
    /// The root context: never cancelled, no deadline, no values.
    pub fn background() -> Context {
        Context(Arc::new(Node {
            parent: None,
            state: Mutex::new(State {
                err: None,
                children: Vec::new(),
            }),
            cv: Condvar::new(),
            deadline: None,
            value: None,
        }))
    }

    fn child(&self, deadline: Option<Instant>, value: Option<(TypeId, Arc<dyn Any + Send + Sync>)>) -> Context {
        let node = Arc::new(Node {
            parent: Some(self.clone()),
            state: Mutex::new(State {
                err: None,
                children: Vec::new(),
            }),
            cv: Condvar::new(),
            deadline,
            value,
        });
        {
            let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(e) = st.err {
                // The parent ended before this child was made: the cancel pass has come and gone, so the child would never
                // be told and its sleeps would run to the end.
                node.state.lock().unwrap_or_else(|e| e.into_inner()).err = Some(e);
            }
            st.children.retain(|w| w.strong_count() > 0);
            st.children.push(Arc::downgrade(&node));
        }
        Context(node)
    }

    /// A child that can be cancelled with the returned `Canceller` (also on its drop).
    pub fn with_cancel(&self) -> (Context, Canceller) {
        let c = self.child(None, None);
        (c.clone(), Canceller(Some(c)))
    }

    /// A child that ends with `DeadlineExceeded` after `d` (or earlier, when cancelled).
    pub fn with_timeout(&self, d: Duration) -> (Context, Canceller) {
        let c = self.child(Some(Instant::now() + d), None);
        (c.clone(), Canceller(Some(c)))
    }

    /// A child carrying `v`, found again with [`Context::value`].
    pub fn with_value<T: Any + Send + Sync>(&self, v: T) -> Context {
        self.child(None, Some((TypeId::of::<T>(), Arc::new(v))))
    }

    /// The nearest value of type `T` set with [`Context::with_value`].
    pub fn value<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        let mut cur = Some(self);
        while let Some(c) = cur {
            if let Some((id, v)) = &c.0.value
                && *id == TypeId::of::<T>()
            {
                return v.clone().downcast::<T>().ok();
            }
            cur = c.0.parent.as_ref();
        }
        None
    }

    fn cancel_with(&self, e: CtxError) {
        let children = {
            let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.err.is_some() {
                return;
            }
            st.err = Some(e);
            std::mem::take(&mut st.children)
        };
        self.0.cv.notify_all();
        for c in children.iter().filter_map(Weak::upgrade) {
            Context(c).cancel_with(e);
        }
    }

    /// `None` while the context is live; otherwise why it is done (Go's `ctx.Err()`).
    pub fn err(&self) -> Option<CtxError> {
        let mut cur = Some(self);
        let now = Instant::now();
        while let Some(c) = cur {
            if let Some(e) = c.0.state.lock().unwrap_or_else(|e| e.into_inner()).err {
                return Some(e);
            }
            if c.0.deadline.is_some_and(|d| now >= d) {
                return Some(CtxError::DeadlineExceeded);
            }
            cur = c.0.parent.as_ref();
        }
        None
    }

    /// `Ok(())` while live, else the error: `ctx.check()?` is Go's `if err := ctx.Err(); err != nil`.
    pub fn check(&self) -> Result<(), CtxError> {
        self.err().map_or(Ok(()), Err)
    }

    /// The earliest deadline of this context and its parents, if any.
    pub fn deadline(&self) -> Option<Instant> {
        self.earliest_deadline()
    }

    fn earliest_deadline(&self) -> Option<Instant> {
        let mut best: Option<Instant> = None;
        let mut cur = Some(self);
        while let Some(c) = cur {
            if let Some(d) = c.0.deadline {
                best = Some(best.map_or(d, |b| b.min(d)));
            }
            cur = c.0.parent.as_ref();
        }
        best
    }

    /// Sleeps for `d`, returning early with the error if the context ends first.
    pub fn sleep(&self, d: Duration) -> Result<(), CtxError> {
        let end = Instant::now() + d;
        let stop = self.earliest_deadline().map_or(end, |dl| dl.min(end));
        let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if st.err.is_some() {
                break;
            }
            let now = Instant::now();
            if now >= stop {
                break;
            }
            st = self
                .0
                .cv
                .wait_timeout(st, stop - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        drop(st);
        self.check()
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context").field("err", &self.err()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_is_never_done() {
        assert_eq!(Context::background().err(), None);
    }

    #[test]
    fn cancel_reaches_every_descendant() {
        let (a, cancel) = Context::background().with_cancel();
        let b = a.with_value(5u32);
        let (c, _cc) = b.with_cancel();
        assert_eq!(c.err(), None);
        cancel.cancel();
        assert_eq!(a.err(), Some(CtxError::Canceled));
        assert_eq!(b.err(), Some(CtxError::Canceled));
        assert_eq!(c.err(), Some(CtxError::Canceled));
    }

    #[test]
    fn a_disarmed_canceller_leaves_the_context_live() {
        let (c, cancel) = Context::background().with_cancel();
        cancel.disarm();
        assert_eq!(c.err(), None);
    }

    #[test]
    fn dropping_the_canceller_cancels() {
        let (c, cancel) = Context::background().with_cancel();
        drop(cancel);
        assert_eq!(c.err(), Some(CtxError::Canceled));
    }

    #[test]
    fn child_cancel_does_not_touch_the_parent() {
        let (p, _pc) = Context::background().with_cancel();
        let (c, cc) = p.with_cancel();
        cc.cancel();
        assert_eq!(c.err(), Some(CtxError::Canceled));
        assert_eq!(p.err(), None);
    }

    #[test]
    fn values_are_found_by_type_nearest_first() {
        #[derive(Debug, PartialEq)]
        struct A(i32);
        let ctx = Context::background().with_value(A(1)).with_value("s".to_string());
        assert_eq!(*ctx.value::<A>().unwrap(), A(1));
        assert_eq!(&*ctx.value::<String>().unwrap(), "s");
        let inner = ctx.with_value(A(2));
        assert_eq!(*inner.value::<A>().unwrap(), A(2));
        assert_eq!(*ctx.value::<A>().unwrap(), A(1));
        assert!(ctx.value::<u8>().is_none());
    }

    #[test]
    fn timeout_expires_and_wakes_sleepers() {
        let (c, _k) = Context::background().with_timeout(Duration::from_millis(40));
        assert_eq!(c.err(), None);
        let t = Instant::now();
        assert_eq!(c.sleep(Duration::from_secs(5)), Err(CtxError::DeadlineExceeded));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(c.err(), Some(CtxError::DeadlineExceeded));
    }

    #[test]
    fn cancel_wakes_a_sleeper_in_another_thread() {
        let (c, k) = Context::background().with_cancel();
        let c2 = c.with_value(1u8);
        let h = std::thread::spawn(move || c2.sleep(Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(30));
        k.cancel();
        assert_eq!(h.join().unwrap(), Err(CtxError::Canceled));
    }

    #[test]
    fn sleep_runs_to_completion_when_live() {
        let t = Instant::now();
        assert_eq!(Context::background().sleep(Duration::from_millis(20)), Ok(()));
        assert!(t.elapsed() >= Duration::from_millis(20));
    }

    #[test]
    fn a_child_made_after_its_parent_was_cancelled_is_already_done() {
        let (parent, cancel) = Context::background().with_cancel();
        cancel.cancel();
        let (child, _c) = parent.with_cancel();
        let t = Instant::now();
        assert_eq!(child.sleep(Duration::from_secs(5)), Err(CtxError::Canceled));
        assert!(t.elapsed() < Duration::from_secs(1));
    }
}

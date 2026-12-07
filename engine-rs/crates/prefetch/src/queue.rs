//! `queue.go`: the bounded priority queue of work items.
//!
//! A max-heap on the score fixed at submission. It is Go's `container/heap` step for step (`up`, `down`, `Remove`), so
//! items with equal scores come out in the order Go's heap gives them, not FIFO.

use std::sync::{Condvar, Mutex};

/// Bounds the pending warm items. Workers yield to playback for up to a cap per item, so without a bound every context
/// update (up to 25 items) would pile up while the user listens.
pub const MAX_QUEUE_DEPTH: usize = 512;

/// What the queue orders by.
pub trait Scored {
    fn base_score(&self) -> f64;
}

struct Heap<T>(Vec<T>);

impl<T: Scored> Heap<T> {
    fn less(&self, i: usize, j: usize) -> bool {
        self.0[i].base_score() > self.0[j].base_score() // max-heap
    }

    fn up(&mut self, mut j: usize) {
        while j > 0 {
            let i = (j - 1) / 2;
            if !self.less(j, i) {
                break;
            }
            self.0.swap(i, j);
            j = i;
        }
    }

    /// Returns whether the element moved down.
    fn down(&mut self, i0: usize, n: usize) -> bool {
        let mut i = i0;
        loop {
            let j1 = 2 * i + 1;
            if j1 >= n {
                break;
            }
            let mut j = j1;
            let j2 = j1 + 1;
            if j2 < n && self.less(j2, j1) {
                j = j2;
            }
            if !self.less(j, i) {
                break;
            }
            self.0.swap(i, j);
            i = j;
        }
        i > i0
    }

    fn push(&mut self, x: T) {
        self.0.push(x);
        let n = self.0.len() - 1;
        self.up(n);
    }

    fn pop(&mut self) -> Option<T> {
        let n = self.0.len().checked_sub(1)?;
        self.0.swap(0, n);
        self.down(0, n);
        self.0.pop()
    }

    fn remove(&mut self, i: usize) -> T {
        let n = self.0.len() - 1;
        if n != i {
            self.0.swap(i, n);
            if !self.down(i, n) {
                self.up(i);
            }
        }
        self.0.pop().expect("a non-empty heap")
    }
}

struct State<T> {
    h: Heap<T>,
    done: bool,
}

/// `workQueue`: a thread-safe priority queue. [`WorkQueue::pop`] blocks until an item is there or the queue is closed.
pub struct WorkQueue<T> {
    st: Mutex<State<T>>,
    cond: Condvar,
}

impl<T: Scored> Default for WorkQueue<T> {
    fn default() -> Self {
        WorkQueue::new()
    }
}

impl<T: Scored> WorkQueue<T> {
    pub fn new() -> WorkQueue<T> {
        WorkQueue {
            st: Mutex::new(State {
                h: Heap(Vec::with_capacity(64)),
                done: false,
            }),
            cond: Condvar::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State<T>> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `push`: enqueues `item`. When the queue is full the lowest-scored item, the new one or a queued one, is evicted and
    /// returned so the caller can account for it; otherwise `None`. A closed queue hands the item straight back: no worker
    /// will ever pop it, so its job must be able to finish.
    pub fn push(&self, item: T) -> Option<T> {
        let mut st = self.lock();
        if st.done {
            return Some(item);
        }
        let mut evicted = None;
        if st.h.0.len() >= MAX_QUEUE_DEPTH {
            let mut min_i = 0;
            for i in 0..st.h.0.len() {
                if st.h.0[i].base_score() < st.h.0[min_i].base_score() {
                    min_i = i;
                }
            }
            if item.base_score() <= st.h.0[min_i].base_score() {
                return Some(item);
            }
            evicted = Some(st.h.remove(min_i));
        }
        st.h.push(item);
        self.cond.notify_one();
        evicted
    }

    /// `pop`: the highest-scored item, blocking while there is none; `None` once the queue is closed and empty.
    pub fn pop(&self) -> Option<T> {
        let mut st = self.lock();
        while st.h.0.is_empty() && !st.done {
            st = self.cond.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        st.h.pop()
    }

    /// `close`: wakes every blocked `pop`; once the queue is drained `pop` reports it is closed.
    pub fn close(&self) {
        self.lock().done = true;
        self.cond.notify_all();
    }

    pub fn depth(&self) -> usize {
        self.lock().h.0.len()
    }

    /// Runs `f` over the queued items, in heap order (tests).
    pub fn with_items<R>(&self, f: impl FnOnce(&[T]) -> R) -> R {
        f(&self.lock().h.0)
    }
}

//! A thread-safe blocking priority queue keyed by id (port of `internal/pq`).
//!
//! Items pop in (priority descending, insertion sequence ascending) order, so equal priorities are
//! FIFO. `pop` blocks until an item is available or the queue is closed, and removes the item from
//! the order and the id index under one lock, so once an item has been popped `update` and `remove`
//! report it as no longer queued: callers use that to tell queued work from running work without a race.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Condvar, Mutex, MutexGuard};

/// One queued item as returned by [`Queue::snapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry<T> {
    pub id: String,
    pub item: T,
    pub prio: i64,
}

struct Slot<T> {
    item: T,
    prio: i64,
    seq: u64,
}

struct State<T> {
    /// Pop order: highest priority first, then oldest push.
    order: BTreeMap<(Reverse<i64>, u64), String>,
    by_id: HashMap<String, Slot<T>>,
    seq: u64,
    closed: bool,
}

/// A blocking max-priority queue with FIFO tie-breaking.
pub struct Queue<T> {
    st: Mutex<State<T>>,
    cond: Condvar,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Queue::new()
    }
}

impl<T> Queue<T> {
    pub fn new() -> Queue<T> {
        Queue {
            st: Mutex::new(State {
                order: BTreeMap::new(),
                by_id: HashMap::new(),
                seq: 0,
                closed: false,
            }),
            cond: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Enqueues `item` under `id`. The FIFO sequence number is assigned now, at push time. Returns
    /// false if `id` is already queued or the queue is closed.
    pub fn push(&self, id: &str, item: T, prio: i64) -> bool {
        let mut st = self.lock();
        if st.closed || st.by_id.contains_key(id) {
            return false;
        }
        st.seq += 1;
        let seq = st.seq;
        st.order.insert((Reverse(prio), seq), id.to_owned());
        st.by_id.insert(id.to_owned(), Slot { item, prio, seq });
        self.cond.notify_one();
        true
    }

    /// Blocks until an item is available and removes the highest-priority one. `None` once the queue
    /// is closed and drained.
    pub fn pop(&self) -> Option<T> {
        let mut st = self.lock();
        while st.order.is_empty() && !st.closed {
            st = self.cond.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        let (_, id) = st.order.pop_first()?;
        st.by_id.remove(&id).map(|s| s.item)
    }

    /// Changes the priority of a queued item, keeping its original sequence number. False if `id` is
    /// not queued (never pushed, removed, or already popped).
    pub fn update(&self, id: &str, prio: i64) -> bool {
        let mut st = self.lock();
        let State { order, by_id, .. } = &mut *st;
        let Some(slot) = by_id.get_mut(id) else { return false };
        if let Some(name) = order.remove(&(Reverse(slot.prio), slot.seq)) {
            slot.prio = prio;
            order.insert((Reverse(prio), slot.seq), name);
        }
        true
    }

    /// Deletes a queued item and returns it. `None` if `id` is not queued (for example, a worker
    /// already popped it).
    pub fn remove(&self, id: &str) -> Option<T> {
        let mut st = self.lock();
        let slot = st.by_id.remove(id)?;
        st.order.remove(&(Reverse(slot.prio), slot.seq));
        Some(slot.item)
    }

    /// Wakes all blocked `pop` calls; later pushes are rejected and `pop` returns `None` once the
    /// remaining items are drained.
    pub fn close(&self) {
        self.lock().closed = true;
        self.cond.notify_all();
    }

    /// The number of queued items.
    pub fn len(&self) -> usize {
        self.lock().by_id.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Clone> Queue<T> {
    /// The queued items in pop order.
    pub fn snapshot(&self) -> Vec<Entry<T>> {
        let st = self.lock();
        st.order
            .values()
            .map(|id| {
                let s = &st.by_id[id];
                Entry {
                    id: id.clone(),
                    item: s.item.clone(),
                    prio: s.prio,
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Drains the queue by closing it, then popping everything.
    fn pop_all(q: &Queue<String>) -> Vec<String> {
        q.close();
        std::iter::from_fn(|| q.pop()).collect()
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn priority_then_fifo() {
        let q = Queue::new();
        q.push("a", "0/1".to_owned(), 0);
        q.push("b", "5/2".to_owned(), 5);
        q.push("c", "10/3".to_owned(), 10);
        q.push("d", "10/4".to_owned(), 10);
        q.push("e", "0/5".to_owned(), 0);
        assert_eq!(pop_all(&q), s(&["10/3", "10/4", "5/2", "0/1", "0/5"]));
    }

    #[test]
    fn fifo_many_equal() {
        let q = Queue::new();
        let want: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        for w in &want {
            q.push(w, w.clone(), 1);
        }
        assert_eq!(pop_all(&q), want);
    }

    #[test]
    fn duplicate_push_rejected() {
        let q = Queue::new();
        assert!(q.push("a", "x", 0));
        assert!(!q.push("a", "y", 5), "duplicate id accepted");
    }

    #[test]
    fn update_queued_and_popped() {
        let q = Queue::new();
        for id in ["a", "b", "c"] {
            q.push(id, id.to_owned(), 0);
        }
        assert!(q.update("c", 9), "update of a queued item failed");
        assert_eq!(q.pop().unwrap(), "c");
        assert!(!q.update("c", 1), "update succeeded on a popped item");
        assert!(!q.update("zzz", 1), "update succeeded on an unknown item");
    }

    // Raising then lowering keeps the original sequence for tie-breaking.
    #[test]
    fn update_keeps_sequence() {
        let q = Queue::new();
        q.push("a", "a".to_owned(), 0);
        q.push("b", "b".to_owned(), 0);
        q.update("a", 5);
        q.update("a", 0);
        assert_eq!(pop_all(&q), s(&["a", "b"]));
    }

    #[test]
    fn remove_queued_and_popped() {
        let q = Queue::new();
        for id in ["a", "b", "c"] {
            q.push(id, id.to_owned(), 0);
        }
        assert_eq!(q.remove("b").as_deref(), Some("b"));
        assert_eq!(q.len(), 2);
        let v = q.pop().unwrap();
        assert!(q.remove(&v).is_none(), "remove succeeded on a popped item");
        assert_eq!(pop_all(&q), s(&["c"]));
    }

    #[test]
    fn snapshot_sorted() {
        let q = Queue::new();
        // Pushed in an order whose heap array would not be globally sorted.
        for (i, p) in [1, 7, 3, 7, 0, 9, 3].into_iter().enumerate() {
            q.push(&i.to_string(), i.to_string(), p);
        }
        let snap = q.snapshot();
        assert!(
            snap.windows(2).all(|w| w[0].prio >= w[1].prio),
            "not sorted by priority: {snap:?}"
        );
        let ids: Vec<String> = snap.iter().map(|e| e.id.clone()).collect();
        assert_eq!(pop_all(&q), ids, "snapshot order != pop order");
    }

    #[test]
    fn pop_blocks_until_push() {
        let q = Arc::new(Queue::new());
        let (tx, rx) = mpsc::channel();
        let q2 = q.clone();
        std::thread::spawn(move || tx.send(q2.pop()).unwrap());
        assert!(
            rx.recv_timeout(Duration::from_millis(30)).is_err(),
            "pop returned on an empty queue"
        );
        q.push("a", "a".to_owned(), 0);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2))
                .expect("pop did not wake on push")
                .as_deref(),
            Some("a")
        );
    }

    #[test]
    fn close_wakes_and_drains() {
        let q: Arc<Queue<String>> = Arc::new(Queue::new());
        let q2 = q.clone();
        let h = std::thread::spawn(move || q2.pop());
        std::thread::sleep(Duration::from_millis(10));
        q.close();
        assert!(
            h.join().unwrap().is_none(),
            "pop on a closed empty queue returned an item"
        );
        assert!(!q.push("a", "a".to_owned(), 0), "push accepted after close");

        let q2 = Queue::new();
        q2.push("a", "a".to_owned(), 0);
        q2.close();
        assert_eq!(q2.pop().as_deref(), Some("a"), "close dropped queued items");
        assert!(q2.pop().is_none(), "pop after drain returned an item");
    }

    #[test]
    fn concurrent_producers_and_consumers() {
        const N: usize = 500;
        let q: Arc<Queue<usize>> = Arc::new(Queue::new());
        let (tx, rx) = mpsc::channel();
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (q, tx) = (q.clone(), tx.clone());
                std::thread::spawn(move || {
                    while let Some(v) = q.pop() {
                        tx.send(v).unwrap();
                    }
                })
            })
            .collect();
        for i in 0..N {
            let q = q.clone();
            std::thread::spawn(move || q.push(&i.to_string(), i, (i % 3) as i64));
        }
        let mut got = HashSet::new();
        while got.len() < N {
            got.insert(
                rx.recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|_| panic!("only {}/{N} items popped", got.len())),
            );
        }
        q.close();
        workers.into_iter().for_each(|h| h.join().unwrap());
    }
}

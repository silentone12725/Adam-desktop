//! Fixed-capacity circular buffer of `i64` latency samples (port of `internal/ring`).

use std::sync::Mutex;

struct Inner {
    samples: Vec<i64>,
    pos: usize,
    n: usize,
}

impl Inner {
    /// The current window, oldest to newest.
    fn window(&self) -> Vec<i64> {
        let len = self.samples.len();
        let start = self.pos - self.n;
        (0..self.n).map(|i| self.samples[(start + i) % len]).collect()
    }
}

/// A thread-safe circular buffer of `i64` samples.
pub struct Buffer(Mutex<Inner>);

impl Buffer {
    /// Returns a buffer with the given capacity. Like the Go original, a zero capacity cannot record.
    pub fn new(capacity: usize) -> Self {
        Buffer(Mutex::new(Inner {
            samples: vec![0; capacity],
            pos: 0,
            n: 0,
        }))
    }

    /// Adds one sample, overwriting the oldest once full.
    pub fn record(&self, v: i64) {
        let mut b = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let len = b.samples.len();
        assert!(len > 0, "ring buffer has no capacity");
        let slot = b.pos % len;
        b.samples[slot] = v;
        b.pos += 1;
        if b.n < len {
            b.n += 1;
        }
    }

    /// A copy of the current window (oldest to newest); `None` when empty (Go returns nil).
    pub fn snapshot(&self) -> Option<Vec<i64>> {
        let b = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if b.n == 0 { None } else { Some(b.window()) }
    }

    /// The mean and p95 over the current window, `(0.0, 0.0)` when empty.
    pub fn stats(&self) -> (f64, f64) {
        let mut s = {
            let b = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if b.n == 0 {
                return (0.0, 0.0);
            }
            b.window()
        };
        let sum: i64 = s.iter().fold(0i64, |a, v| a.wrapping_add(*v));
        let avg = sum as f64 / s.len() as f64;
        s.sort_unstable();
        let idx = ((s.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(s.len() - 1);
        (avg, s[idx] as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn empty_snapshot() {
        assert_eq!(Buffer::new(4).snapshot(), None);
    }

    #[test]
    fn record_and_snapshot() {
        let b = Buffer::new(5);
        for v in 1..=3 {
            b.record(v);
        }
        assert_eq!(b.snapshot().unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn wraps() {
        let b = Buffer::new(3);
        for v in 1..=6 {
            b.record(v);
        }
        assert_eq!(b.snapshot().unwrap(), vec![4, 5, 6]);
    }

    #[test]
    fn stats() {
        let b = Buffer::new(10);
        for v in 1..=10 {
            b.record(v);
        }
        assert_eq!(b.stats(), (5.5, 10.0));
    }

    #[test]
    fn empty_stats() {
        assert_eq!(Buffer::new(4).stats(), (0.0, 0.0));
    }

    #[test]
    fn p95_index_is_ceil_minus_one() {
        let b = Buffer::new(100);
        for v in 1..=100 {
            b.record(v);
        }
        assert_eq!(b.stats().1, 95.0);
        let one = Buffer::new(3);
        one.record(7);
        assert_eq!(one.stats(), (7.0, 7.0));
    }

    #[test]
    fn concurrent_safe() {
        let b = Arc::new(Buffer::new(64));
        let hs: Vec<_> = (0..8)
            .map(|t| {
                let b = b.clone();
                std::thread::spawn(move || {
                    for i in 0..1000 {
                        b.record(t * 1000 + i);
                        let _ = b.stats();
                        let _ = b.snapshot();
                    }
                })
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        assert_eq!(b.snapshot().unwrap().len(), 64);
    }
}

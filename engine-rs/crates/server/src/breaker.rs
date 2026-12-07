//! `circuitBreaker`: a three-state breaker for session-open failures. Closed (normal), open (fast-fail), closed again after
//! the reset time.

use std::sync::Mutex;
use std::time::{Duration, Instant};

struct State {
    failures: u32,
    open_until: Option<Instant>,
}

pub struct CircuitBreaker {
    st: Mutex<State>,
    /// Consecutive failures that trip the breaker.
    threshold: u32,
    /// How long to stay open before the automatic reset.
    reset_after: Duration,
}

impl CircuitBreaker {
    pub fn new(threshold: u32, reset_after: Duration) -> CircuitBreaker {
        CircuitBreaker {
            st: Mutex::new(State {
                failures: 0,
                open_until: None,
            }),
            threshold,
            reset_after,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Allow`: false while the breaker is open (fast-fail).
    pub fn allow(&self) -> bool {
        !self.lock().open_until.is_some_and(|t| Instant::now() < t)
    }

    /// `RecordSuccess`: resets the failure counter and closes the breaker.
    pub fn record_success(&self) {
        let mut s = self.lock();
        s.failures = 0;
        s.open_until = None;
    }

    /// `RecordFailure`: counts a failure and trips the breaker at the threshold.
    pub fn record_failure(&self) {
        let mut s = self.lock();
        s.failures += 1;
        if s.failures >= self.threshold {
            s.open_until = Some(Instant::now() + self.reset_after);
        }
    }

    /// `State`: "closed", "open" or "half-open". Half-open is the cooldown elapsed with no success yet to reset the
    /// counter: the next request is a trial, and one more failure re-opens the breaker.
    pub fn state(&self) -> &'static str {
        let s = self.lock();
        if s.open_until.is_some_and(|t| Instant::now() < t) {
            "open"
        } else if s.failures >= self.threshold {
            "half-open"
        } else {
            "closed"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn it_starts_closed() {
        let cb = CircuitBreaker::new(3, Duration::from_secs(1));
        assert!(cb.allow(), "a new breaker must allow");
        assert_eq!(cb.state(), "closed");
    }

    #[test]
    fn it_trips_at_the_threshold() {
        let cb = CircuitBreaker::new(3, Duration::from_secs(3600));
        cb.record_failure();
        cb.record_failure();
        assert_eq!(cb.state(), "closed", "must stay closed below the threshold");
        cb.record_failure();
        assert_eq!(cb.state(), "open");
        assert!(!cb.allow(), "allow must be false while open");
    }

    #[test]
    fn it_resets_after_the_timeout() {
        let cb = CircuitBreaker::new(1, Duration::from_millis(10));
        cb.record_failure();
        assert_eq!(cb.state(), "open");
        std::thread::sleep(Duration::from_millis(20));
        // Cooldown over but no success yet: requests are a trial, and one more failure re-opens, so half-open, not closed.
        assert_eq!(cb.state(), "half-open");
        assert!(cb.allow());
    }

    #[test]
    fn a_success_clears_the_failures() {
        let cb = CircuitBreaker::new(3, Duration::from_secs(3600));
        cb.record_failure();
        cb.record_failure();
        cb.record_success();
        cb.record_failure();
        cb.record_failure();
        assert_eq!(cb.state(), "closed", "only two failures after the reset");
    }

    #[test]
    fn it_is_safe_to_share() {
        let cb = Arc::new(CircuitBreaker::new(100, Duration::from_secs(1)));
        let hs: Vec<_> = (0..50)
            .map(|_| {
                let cb = cb.clone();
                std::thread::spawn(move || {
                    cb.record_failure();
                    cb.record_success();
                    cb.allow();
                    cb.state();
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
    }

    #[test]
    fn the_states_through_a_trial() {
        let cb = CircuitBreaker::new(2, Duration::from_millis(20));
        cb.record_failure();
        assert!(cb.state() == "closed" && cb.allow(), "one failure should not trip");
        cb.record_failure();
        assert!(
            cb.state() == "open" && !cb.allow(),
            "the threshold should open the breaker"
        );
        std::thread::sleep(Duration::from_millis(30));
        assert!(cb.state() == "half-open" && cb.allow());
        cb.record_failure();
        assert_eq!(cb.state(), "open", "a failed trial must re-open");
        std::thread::sleep(Duration::from_millis(30));
        cb.record_success();
        assert_eq!(cb.state(), "closed", "success must close");
    }
}

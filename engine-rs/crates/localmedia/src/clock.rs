//! Media time. A source's frame 0 is its start, and each output frame stands for `speed` percent of a frame of the file, so
//! the time is computed from the start every time and no error adds up.

use std::time::Instant;

/// The media time after `frames` output frames at `rate` have been heard.
pub fn media_us(start_us: i64, frames: u64, rate: u32, speed: u32) -> i64 {
    let us = u128::from(frames) * u128::from(speed) * 10_000 / u128::from(rate.max(1));
    start_us.saturating_add(i64::try_from(us).unwrap_or(i64::MAX))
}

/// The clock of a picture with no sound (or whose sound has ended): wall time, pausable, at the playing speed.
#[derive(Debug, Clone, Copy)]
pub struct Monotonic {
    base_us: i64,
    since: Option<Instant>,
    speed: u32,
}

impl Monotonic {
    /// Paused at `start_us`.
    pub fn new(start_us: i64, speed: u32) -> Monotonic {
        Monotonic {
            base_us: start_us,
            since: None,
            speed,
        }
    }

    pub fn now_us(&self, now: Instant) -> i64 {
        let run = self.since.map_or(0, |s| {
            now.saturating_duration_since(s).as_micros() * u128::from(self.speed) / 100
        });
        self.base_us.saturating_add(i64::try_from(run).unwrap_or(i64::MAX))
    }

    pub fn play(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    pub fn pause(&mut self, now: Instant) {
        self.base_us = self.now_us(now);
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn media_time_is_exact_at_any_length_and_speed() {
        assert_eq!(media_us(0, 44_100, 44_100, 100), 1_000_000);
        assert_eq!(media_us(2_000_000, 48_000, 48_000, 150), 3_500_000);
        // Ten hours at 2x: still to the microsecond.
        assert_eq!(media_us(0, 96_000 * 36_000, 96_000, 200), 72_000 * 1_000_000);
    }

    #[test]
    fn the_silent_clock_pauses_and_scales() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut c = Monotonic::new(1_000_000, 200);
        assert_eq!(c.now_us(at(500)), 1_000_000, "not started");
        c.play(at(500));
        assert_eq!(c.now_us(at(750)), 1_500_000);
        c.pause(at(750));
        assert_eq!(c.now_us(at(9000)), 1_500_000);
    }
}

//! A source whose speed and sound can be changed while it plays, without stopping: the decoder underneath runs on the
//! file's own time and the stretching to another speed (pitch kept) happens here, so a change is heard as soon as the
//! player's short buffer has run through.
//!
//! The player counts the frames it is given ("output" frames); [`TapeControl::media`] says which frame of the file
//! each one stands for. A seek is asked for in the file's frames and starts the output count again from there.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::source::{AbortFn, PcmSource, SourceError, Track, TrackFormat};

/// Frames given out in one go at normal speed.
const BLOCK: usize = 4096;

/// From output frame `out` on, each output frame stands for `speed` percent of a frame of the file, the first at `media`.
#[derive(Clone, Copy)]
struct Mark {
    out: u64,
    media: u64,
    speed: u32,
}

#[derive(Default)]
struct Shared {
    speed: u32,
    marks: Vec<Mark>,
    next: Option<Track>,
    abort: Option<AbortFn>,
    aborted: bool,
}

/// Changes the tape while it plays; safe from any thread.
pub struct TapeControl {
    shared: Mutex<Shared>,
    rate: u32,
}

impl TapeControl {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plays on at `percent` of normal speed (50 to 200).
    pub fn set_speed(&self, percent: u32) {
        self.lock().speed = percent.clamp(50, 200);
    }

    pub fn speed(&self) -> u32 {
        self.lock().speed
    }

    /// Plays on from the same place with another sound of the same rate and channels.
    pub fn set_source(&self, track: Track) {
        let mut s = self.lock();
        if s.aborted
            && let Some(abort) = &track.abort
        {
            abort();
        }
        s.next = Some(track);
    }

    /// The file's frame that output frame `out` stands for.
    pub fn media(&self, out: u64) -> u64 {
        let s = self.lock();
        let Some(m) = s.marks.iter().rev().find(|m| m.out <= out).or(s.marks.first()) else {
            return out;
        };
        let along = (u128::from(out.saturating_sub(m.out)) * u128::from(m.speed) / 100) as u64;
        m.media + along
    }

    /// [`media`](Self::media) in milliseconds.
    pub fn media_ms(&self, out_ms: i64) -> i64 {
        let rate = u64::from(self.rate.max(1));
        let out = (out_ms.max(0) as u64).saturating_mul(rate) / 1000;
        (self.media(out) * 1000 / rate) as i64
    }

    fn abort(&self) {
        let mut s = self.lock();
        s.aborted = true;
        let waiting = s.next.as_ref().and_then(|t| t.abort.clone());
        for a in [s.abort.clone(), waiting].into_iter().flatten() {
            a();
        }
    }
}

struct Tape {
    inner: Box<dyn PcmSource>,
    ctl: Arc<TapeControl>,
    format: TrackFormat,
    /// Input read and still wanted, interleaved; its first frame is frame `at` of the file.
    buf: Vec<i32>,
    at: u64,
    ended: bool,
    /// The next input frame at normal speed.
    cursor: u64,
    /// While stretching: where the piece given out last would carry on, and where the next piece would start if the
    /// stretch were exact.
    splice: Option<(u64, f64)>,
    out: u64,
    speed: u32,
}

/// Wraps `track`, starting at `speed` percent.
pub fn tape(track: Track, speed: u32) -> (Track, Arc<TapeControl>) {
    let format = track.source.format();
    let speed = speed.clamp(50, 200);
    let ctl = Arc::new(TapeControl {
        shared: Mutex::new(Shared {
            speed,
            marks: vec![Mark {
                out: 0,
                media: 0,
                speed,
            }],
            abort: track.abort,
            ..Shared::default()
        }),
        rate: format.rate,
    });
    let source = Tape {
        inner: track.source,
        ctl: ctl.clone(),
        format,
        buf: Vec::new(),
        at: 0,
        ended: false,
        cursor: 0,
        splice: None,
        out: 0,
        speed,
    };
    let stop = ctl.clone();
    (Track::new(source).with_abort(Arc::new(move || stop.abort())), ctl)
}

impl Tape {
    fn channels(&self) -> usize {
        usize::from(self.format.channels.max(1))
    }

    /// Input frames held past `from`.
    fn held(&self, from: u64) -> usize {
        (self.at + (self.buf.len() / self.channels()) as u64).saturating_sub(from) as usize
    }

    /// Reads until `want` frames from `from` are held, or the input ends.
    fn fill(&mut self, from: u64, want: usize) -> Result<(), SourceError> {
        while !self.ended && self.held(from) < want {
            if self.inner.read_block(&mut self.buf)?.is_none() {
                self.ended = true;
            }
        }
        Ok(())
    }

    fn drop_before(&mut self, frame: u64) {
        let n = (frame.saturating_sub(self.at) as usize * self.channels()).min(self.buf.len());
        // In large steps: moving the rest down on every piece would copy it over and over.
        if n > BLOCK * self.channels() * 4 {
            self.buf.drain(..n);
            self.at += (n / self.channels()) as u64;
        }
    }

    fn frame(&self, frame: u64) -> &[i32] {
        let c = self.channels();
        let i = (frame - self.at) as usize * c;
        &self.buf[i..i + c]
    }

    /// Takes over a new sound at the place reached.
    fn swap(&mut self) -> Result<(), SourceError> {
        let next = {
            let mut s = self.ctl.lock();
            let next = s.next.take();
            if let Some(t) = &next {
                s.abort.clone_from(&t.abort);
            }
            next
        };
        let Some(next) = next else { return Ok(()) };
        let mut source = next.source;
        let format = source.format();
        if (format.rate, format.channels) != (self.format.rate, self.format.channels) {
            return Err(SourceError("the other sound has a different shape".into()));
        }
        let from = self.splice.map_or(self.cursor, |(tail, ideal)| tail.min(ideal as u64));
        let from = from.saturating_sub(self.reach() as u64);
        source.seek(from)?;
        self.inner = source;
        self.buf.clear();
        self.at = from;
        self.ended = false;
        Ok(())
    }

    /// How far to either side a piece may be moved to fit the one before.
    fn reach(&self) -> usize {
        self.format.rate as usize * 12 / 1000
    }

    /// The length of the pieces joined.
    fn hop(&self) -> usize {
        self.format.rate as usize * 20 / 1000
    }

    /// The start, near `ideal`, of the input that best carries on from `tail` (by likeness of the two waves).
    fn best(&self, tail: u64, ideal: u64, hop: usize) -> u64 {
        let c = self.channels();
        let mono = |frame: u64| self.frame(frame).iter().map(|&s| f64::from(s)).sum::<f64>() / c as f64;
        let wanted: Vec<f64> = (0..hop).step_by(4).map(|i| mono(tail + i as u64)).collect();
        let reach = self.reach() as u64;
        let first = ideal.saturating_sub(reach).max(self.at);
        let mut best = (f64::MIN, ideal);
        for start in (first..=ideal + reach).step_by(2) {
            if self.held(start) < hop {
                break;
            }
            let (mut dot, mut energy) = (0.0, 1.0);
            for (n, w) in wanted.iter().enumerate() {
                let s = mono(start + 4 * n as u64);
                dot += w * s;
                energy += s * s;
            }
            let score = dot / energy.sqrt();
            // Where nothing differs (silence, or the exact continuation), stay close to where it should be.
            if score > best.0 || (score == best.0 && start.abs_diff(ideal) < best.1.abs_diff(ideal)) {
                best = (score, start);
            }
        }
        best.1
    }

    /// One stretched piece: the last one's continuation fading into the input that fits it.
    fn stretched(&mut self, out: &mut Vec<i32>) -> Result<usize, SourceError> {
        let hop = self.hop();
        let (tail, ideal) = self.splice.unwrap_or((self.cursor, self.cursor as f64));
        let near = ideal as u64;
        self.fill(
            tail.min(near),
            (tail.max(near) - tail.min(near)) as usize + 2 * hop + self.reach(),
        )?;
        if self.held(near) < hop || self.held(tail) < hop {
            // The last of it: what is left goes out as it is.
            let n = self.held(tail);
            let from = (tail - self.at) as usize * self.channels();
            out.extend_from_slice(&self.buf[from..from + n * self.channels()]);
            self.cursor = tail + n as u64;
            self.splice = None;
            return Ok(n);
        }
        let start = if self.splice.is_none() {
            tail
        } else {
            self.best(tail, near, hop)
        };
        for i in 0..hop {
            let k = i as f64 / hop as f64;
            for ch in 0..self.channels() {
                let a = f64::from(self.frame(tail + i as u64)[ch]);
                let b = f64::from(self.frame(start + i as u64)[ch]);
                out.push((a + (b - a) * k) as i32);
            }
        }
        let next = ideal + hop as f64 * f64::from(self.speed) / 100.0;
        self.splice = Some((start + hop as u64, next));
        self.cursor = next as u64;
        self.drop_before((start + hop as u64).min((next as u64).saturating_sub(self.reach() as u64)));
        Ok(hop)
    }
}

impl PcmSource for Tape {
    fn format(&self) -> TrackFormat {
        // The file's length: the player only needs to know whether there is one to read twice.
        self.format
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        self.swap()?;
        let speed = self.ctl.lock().speed;
        if speed != self.speed {
            self.speed = speed;
            if speed == 100 {
                // Carries on exactly from the last piece.
                if let Some((tail, _)) = self.splice.take() {
                    self.cursor = tail;
                }
            }
            let mut s = self.ctl.lock();
            s.marks.retain(|m| m.out < self.out);
            s.marks.push(Mark {
                out: self.out,
                media: self.cursor,
                speed,
            });
        }
        let n = if self.speed == 100 {
            self.fill(self.cursor, BLOCK)?;
            let n = self.held(self.cursor).min(BLOCK);
            if n > 0 {
                let from = (self.cursor - self.at) as usize * self.channels();
                out.extend_from_slice(&self.buf[from..from + n * self.channels()]);
                self.cursor += n as u64;
                self.drop_before(self.cursor);
            }
            n
        } else {
            self.stretched(out)?
        };
        if n == 0 {
            return Ok(None);
        }
        let start = self.out;
        self.out += n as u64;
        Ok(Some((start, n)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.swap()?;
        self.inner.seek(frame)?;
        self.buf.clear();
        (self.at, self.cursor, self.out) = (frame, frame, frame);
        self.splice = None;
        self.ended = false;
        let mut s = self.ctl.lock();
        self.speed = s.speed;
        s.marks = vec![Mark {
            out: frame,
            media: frame,
            speed: s.speed,
        }];
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// A tone of `hz`, stereo, `frames` long, given out in blocks of 1000.
    struct Tone {
        hz: f64,
        frames: u64,
        next: u64,
    }

    fn sample(hz: f64, frame: u64) -> i32 {
        ((frame as f64 * hz * std::f64::consts::TAU / f64::from(RATE)).sin() * f64::from(1 << 30)) as i32
    }

    impl PcmSource for Tone {
        fn format(&self) -> TrackFormat {
            TrackFormat {
                rate: RATE,
                channels: 2,
                bits: 16,
                total_frames: Some(self.frames),
            }
        }

        fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
            let n = self.frames.saturating_sub(self.next).min(1000);
            if n == 0 {
                return Ok(None);
            }
            out.extend((self.next..self.next + n).flat_map(|f| [sample(self.hz, f); 2]));
            let start = self.next;
            self.next += n;
            Ok(Some((start, n as usize)))
        }

        fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
            self.next = frame;
            Ok(())
        }
    }

    fn tone(hz: f64, seconds: u64) -> Track {
        Track::new(Tone {
            hz,
            frames: seconds * u64::from(RATE),
            next: 0,
        })
    }

    /// Reads at least `frames` output frames (or to the end), checking the blocks follow on; the left channel.
    fn read(t: &mut Track, frames: usize, from: &mut u64) -> Vec<i32> {
        let mut all = Vec::new();
        while all.len() < frames * 2 {
            let Some((start, n)) = t.source.read_block(&mut all).unwrap() else {
                break;
            };
            assert_eq!(start, *from, "blocks are contiguous");
            *from += n as u64;
        }
        all.iter().step_by(2).copied().collect()
    }

    /// Waves per second, from the upward zero crossings.
    fn pitch(samples: &[i32]) -> f64 {
        let ups = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        ups as f64 * f64::from(RATE) / samples.len() as f64
    }

    /// The biggest step between two samples: a click shows as a step far bigger than the wave's own.
    fn worst_step(samples: &[i32]) -> i64 {
        samples
            .windows(2)
            .map(|w| (i64::from(w[1]) - i64::from(w[0])).abs())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn at_normal_speed_every_sample_is_the_files() {
        let (mut t, ctl) = tape(tone(440.0, 1), 100);
        let mut at = 0;
        let got = read(&mut t, usize::MAX / 4, &mut at);
        assert_eq!(got.len(), RATE as usize);
        assert!(got.iter().enumerate().all(|(i, &s)| s == sample(440.0, i as u64)));
        assert_eq!(ctl.media(12_345), 12_345);
    }

    #[test]
    fn another_speed_changes_the_length_and_not_the_pitch() {
        for speed in [50, 75, 125, 150, 200] {
            let (mut t, ctl) = tape(tone(440.0, 10), speed);
            let got = read(&mut t, usize::MAX / 4, &mut 0);
            let want = 10.0 * f64::from(RATE) * 100.0 / f64::from(speed);
            assert!(
                (got.len() as f64 - want).abs() < f64::from(RATE) * 0.1,
                "{speed}%: {} for {want}",
                got.len()
            );
            assert!((pitch(&got) - 440.0).abs() < 4.0, "{speed}%: {} Hz", pitch(&got));
            assert!(worst_step(&got) < worst_step(&(0..1000).map(|f| sample(440.0, f)).collect::<Vec<_>>()) * 2);
            assert_eq!(ctl.media(u64::from(RATE)), u64::from(RATE) * u64::from(speed) / 100);
        }
    }

    #[test]
    fn the_speed_changes_as_it_plays_with_no_break_in_the_wave() {
        let (mut t, ctl) = tape(tone(440.0, 30), 100);
        let mut at = 0;
        let mut all = read(&mut t, 48_000, &mut at);
        let step = worst_step(&all);
        let mut marks = Vec::new();
        for speed in [200, 100, 50, 150, 100] {
            ctl.set_speed(speed);
            let before = at;
            all.extend(read(&mut t, 48_000, &mut at));
            marks.push((before, at, speed));
        }
        assert!(
            worst_step(&all) < step * 2,
            "a click at a change: {} against {step}",
            worst_step(&all)
        );
        // Media time runs at the speed set, from each change on.
        for (from, to, speed) in marks {
            let ran = ctl.media(to - 1) - ctl.media(from);
            let want = (to - 1 - from) * u64::from(speed) / 100;
            assert!(ran.abs_diff(want) <= 2, "{speed}%: {ran} for {want}");
        }
        // And at normal speed again the samples are the file's own, at the time the clock says.
        let n = all.len() as u64;
        assert_eq!(all[all.len() - 1], sample(440.0, ctl.media(n - 1)));
    }

    #[test]
    fn another_sound_takes_over_at_the_same_place() {
        for speed in [100, 150] {
            let (mut t, ctl) = tape(tone(440.0, 30), speed);
            let mut at = 0;
            read(&mut t, 48_000, &mut at);
            ctl.set_source(tone(880.0, 30));
            let after = read(&mut t, 48_000, &mut at);
            assert!((pitch(&after) - 880.0).abs() < 9.0, "{speed}%: {} Hz", pitch(&after));
            if speed == 100 {
                let first = at - after.len() as u64;
                assert_eq!(
                    after[100],
                    sample(880.0, first + 100),
                    "the new sound is at the same time"
                );
            }
        }
    }

    #[test]
    fn a_seek_is_in_the_files_time_at_any_speed() {
        let (mut t, ctl) = tape(tone(440.0, 30), 200);
        t.source.seek(480_000).unwrap();
        let mut at = 480_000;
        read(&mut t, 4_800, &mut at);
        assert_eq!(ctl.media(480_000), 480_000);
        assert_eq!(ctl.media(484_800), 489_600, "from there at twice the speed");
        assert_eq!(ctl.media_ms(10_100), 10_200);
    }
}

//! The equalizer, loudness normalisation and crossfade through the whole player, driven by `FakeSink`.

use std::f64::consts::PI;
use std::time::Duration;

use bad_apple_player::*;
use bad_apple_sink::FakeSink;

const T: Duration = Duration::from_secs(20);

/// A sine (or constant, with `freq` 0) of known length, in blocks of 500 frames.
struct Tone {
    rate: u32,
    amp: f64,
    freq: f64,
    total: u64,
    pos: u64,
}

impl Tone {
    fn new(rate: u32, amp: f64, freq: f64, secs: f64) -> Tone {
        Tone {
            rate,
            amp,
            freq,
            total: (f64::from(rate) * secs) as u64,
            pos: 0,
        }
    }
    fn sample(&self, f: u64) -> i32 {
        let v = if self.freq == 0.0 {
            self.amp
        } else {
            (2.0 * PI * self.freq * f as f64 / f64::from(self.rate)).sin() * self.amp
        };
        (v * 2_147_483_647.0) as i32
    }
}

impl PcmSource for Tone {
    fn format(&self) -> TrackFormat {
        TrackFormat {
            rate: self.rate,
            channels: 2,
            bits: 24,
            total_frames: Some(self.total),
        }
    }
    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        if self.pos >= self.total {
            return Ok(None);
        }
        let n = 500.min(self.total - self.pos);
        for f in self.pos..self.pos + n {
            let s = self.sample(f);
            out.extend([s, s]);
        }
        let start = self.pos;
        self.pos += n;
        Ok(Some((start, n as usize)))
    }
    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.pos = frame.min(self.total);
        Ok(())
    }
}

fn player(sink: &FakeSink) -> Player {
    Player::new(
        sink.clone(),
        PlayerConfig {
            ring_ms: 200,
            period_frames: 256,
        },
    )
}

fn finish(p: &Player, sink: &FakeSink) {
    let end = std::time::Instant::now() + T;
    while p.state() != PlayerState::Stopped {
        sink.advance(512);
        assert!(std::time::Instant::now() < end, "state {:?}", p.state());
        std::thread::sleep(Duration::from_micros(100));
    }
}

fn rms(v: &[i32]) -> f64 {
    (v.iter().map(|s| (f64::from(*s) / 2_147_483_648.0).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b).log10()
}

fn eq(bands: Vec<EqBand>, preamp_db: f64) -> DspConfig {
    DspConfig {
        eq: EqConfig { preamp_db, bands },
    }
}

#[test]
fn with_everything_off_the_samples_are_exactly_the_decoded_ones() {
    let sink = FakeSink::new().manual_clock(300);
    let p = player(&sink);
    // A flat equalizer, no preamp, normalisation off: the same as never having set anything.
    p.set_dsp(eq(
        vec![EqBand {
            kind: BandKind::Peak,
            freq: 1000.0,
            gain_db: 0.0,
            q: 1.0,
        }],
        0.0,
    ));
    p.set_normalise(false);
    let reference = Tone::new(44100, 0.5, 440.0, 1.0);
    let want: Vec<i32> = (0..reference.total).flat_map(|f| [reference.sample(f); 2]).collect();
    p.play(Track::new(Tone::new(44100, 0.5, 440.0, 1.0))).unwrap();
    finish(&p, &sink);
    assert_eq!(sink.heard(), want);
}

#[test]
fn the_equalizer_changes_the_level_at_its_band_and_a_preamp_lowers_everything() {
    let run = |cfg: DspConfig| {
        let sink = FakeSink::new().manual_clock(300);
        let p = player(&sink);
        p.set_dsp(cfg);
        p.play(Track::new(Tone::new(48000, 0.25, 1000.0, 1.0))).unwrap();
        finish(&p, &sink);
        let h = sink.heard();
        rms(&h[h.len() / 2..])
    };
    let flat = run(DspConfig::default());
    let boosted = run(eq(
        vec![EqBand {
            kind: BandKind::Peak,
            freq: 1000.0,
            gain_db: 6.0,
            q: 1.0,
        }],
        0.0,
    ));
    assert!((db(boosted, flat) - 6.0).abs() < 0.1, "{}", db(boosted, flat));
    let lowered = run(eq(vec![], -6.0));
    assert!((db(lowered, flat) + 6.0).abs() < 0.05);
}

#[test]
fn a_change_made_while_playing_is_picked_up() {
    let sink = FakeSink::new().manual_clock(300);
    let p = player(&sink);
    p.play(Track::new(Tone::new(48000, 0.25, 1000.0, 2.0))).unwrap();
    // Let the first part play flat, then turn the preamp down.
    while sink.heard_frames() < 20_000 {
        sink.advance(512);
        std::thread::sleep(Duration::from_micros(100));
    }
    p.set_dsp(eq(vec![], -12.0));
    finish(&p, &sink);
    let h = sink.heard();
    let early = rms(&h[2000..20_000]);
    let late = rms(&h[h.len() - 40_000..]);
    assert!((db(late, early) + 12.0).abs() < 0.3, "{}", db(late, early));
}

#[test]
fn loudness_normalisation_brings_a_loud_and_a_quiet_track_to_one_level() {
    let level = |amp: f64, normalise: bool| {
        let sink = FakeSink::new().manual_clock(300);
        let p = player(&sink);
        p.set_normalise(normalise);
        p.play(Track::new(Tone::new(48000, amp, 997.0, 12.0))).unwrap();
        finish(&p, &sink);
        let h = sink.heard();
        rms(&h[h.len() / 2..])
    };
    let (loud, quiet) = (level(0.5, true), level(0.05, true));
    assert!(db(loud, quiet).abs() < 0.5, "{} dB apart", db(loud, quiet));
    // Off, they keep their own levels.
    let (l0, q0) = (level(0.5, false), level(0.05, false));
    assert!((db(l0, q0) - 20.0).abs() < 0.1);
}

#[test]
fn a_crossfade_overlaps_the_end_of_one_track_with_the_start_of_the_next() {
    let sink = FakeSink::new().manual_clock(300);
    let p = player(&sink);
    let (a, b) = (0.4, 0.2);
    let rate = 48000u64;
    p.play(Track::new(Tone::new(48000, a, 0.0, 2.0))).unwrap();
    p.queue_next_crossfade(Track::new(Tone::new(48000, b, 0.0, 2.0)), 500)
        .unwrap();
    finish(&p, &sink);
    let h = sink.heard();
    let fade = rate / 2;
    assert_eq!(h.len() as u64, (rate * 4 - fade) * 2, "the overlap is played once");
    let at = |frame: u64| f64::from(h[(frame * 2) as usize]) / 2_147_483_647.0;
    // Before the fade: the first track alone. After it: the second alone.
    assert!((at(rate) - a).abs() < 1e-6);
    assert!((at(rate * 3) - b).abs() < 1e-6);
    // The middle of an equal-power fade is both at 0.707.
    let mid = at(rate * 2 - fade / 2);
    assert!((mid - (a + b) * 0.5f64.sqrt()).abs() < 0.01, "{mid}");
    // The start of the fade is the first track, the end of it the second.
    assert!((at(rate * 2 - fade) - a).abs() < 0.01);
    assert!((at(rate * 2 - 1) - b).abs() < 0.01);
}

#[test]
fn a_seek_or_a_new_track_cuts_immediately_and_a_track_that_is_too_short_is_not_faded() {
    // Without crossfade the join is gapless and exact.
    let sink = FakeSink::new().manual_clock(300);
    let p = player(&sink);
    p.play(Track::new(Tone::new(48000, 0.4, 0.0, 1.0))).unwrap();
    p.queue_next(Track::new(Tone::new(48000, 0.2, 0.0, 1.0))).unwrap();
    finish(&p, &sink);
    assert_eq!(sink.heard().len(), 48000 * 2 * 2);
    // A next track of different rate is never mixed.
    let sink = FakeSink::new().manual_clock(300).with_rates(&[44100, 48000]);
    let p = player(&sink);
    p.play(Track::new(Tone::new(48000, 0.4, 0.0, 1.0))).unwrap();
    p.queue_next_crossfade(Track::new(Tone::new(44100, 0.2, 0.0, 1.0)), 500)
        .unwrap();
    finish(&p, &sink);
    assert_eq!(sink.heard().len(), (48000 + 44100) * 2);
}

#[test]
fn normalisation_does_not_disturb_a_crossfade_and_each_track_keeps_its_gain() {
    let sink = FakeSink::new().manual_clock(300);
    let p = player(&sink);
    p.set_normalise(true);
    p.play(Track::new(Tone::new(48000, 0.5, 997.0, 10.0))).unwrap();
    p.queue_next_crossfade(Track::new(Tone::new(48000, 0.05, 997.0, 10.0)), 1000)
        .unwrap();
    finish(&p, &sink);
    let h = sink.heard();
    assert_eq!(h.len() as u64, (48000 * 20 - 48000) * 2);
    let first = rms(&h[48000 * 2..48000 * 6]);
    let second = rms(&h[h.len() - 48000 * 4 * 2..]);
    assert!(db(first, second).abs() < 0.7, "{} dB apart", db(first, second));
}

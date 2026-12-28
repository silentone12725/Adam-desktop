//! The state machine, clock, seek and fault handling, driven by `FakeSink` (spec sections 5, 8, 9).

use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bad_apple_player::*;
use bad_apple_sink::{Call, Container, DeviceEvent, FakeSink, SinkError, StreamFormat};

const T: Duration = Duration::from_secs(10);

/// Frames whose channel `c` sample is `frame * 16 + c`: any heard sample says which frame it was.
struct Marker {
    fmt: TrackFormat,
    pos: u64,
    block: u64,
    fail_at: Option<u64>,
}

impl Marker {
    fn new(rate: u32, channels: u16, bits: u8, total: u64) -> Marker {
        Marker {
            fmt: TrackFormat {
                rate,
                channels,
                bits,
                total_frames: Some(total),
            },
            pos: 0,
            block: 700,
            fail_at: None,
        }
    }
    fn track(self) -> Track {
        Track::new(self)
    }
}

fn expect(channels: u16, from: u64, to: u64) -> Vec<i32> {
    let mut v = Vec::new();
    for f in from..to {
        for c in 0..channels {
            v.push((f as i32) * 16 + i32::from(c));
        }
    }
    v
}

impl PcmSource for Marker {
    fn format(&self) -> TrackFormat {
        self.fmt
    }
    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        let total = self.fmt.total_frames.unwrap();
        if self.fail_at.is_some_and(|f| self.pos >= f) {
            return Err(SourceError("injected read failure".into()));
        }
        if self.pos >= total {
            return Ok(None);
        }
        let n = self.block.min(total - self.pos);
        out.extend(expect(self.fmt.channels, self.pos, self.pos + n));
        let start = self.pos;
        self.pos += n;
        Ok(Some((start, n as usize)))
    }
    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.pos = frame.min(self.fmt.total_frames.unwrap());
        Ok(())
    }
}

fn player(sink: &FakeSink) -> (Player, Receiver<PlayerEvent>) {
    let p = Player::new(
        sink.clone(),
        PlayerConfig {
            ring_ms: 200,
            period_frames: 256,
        },
    );
    let rx = p.events().unwrap();
    (p, rx)
}

fn wait_state(p: &Player, want: PlayerState) {
    let end = std::time::Instant::now() + T;
    while p.state() != want {
        assert!(
            std::time::Instant::now() < end,
            "state {:?}, wanted {want:?}",
            p.state()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `stop` waits for the device to close; a manual-clock device blocked on a full queue only gets there when the clock runs.
fn stop(p: &Player, sink: &FakeSink) {
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d2 = done.clone();
    let s2 = sink.clone();
    let h = std::thread::spawn(move || {
        while !d2.load(std::sync::atomic::Ordering::Relaxed) {
            s2.advance_all();
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    p.stop();
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    h.join().unwrap();
}

/// Runs the manual clock until the player stops by itself.
fn finish(p: &Player, sink: &FakeSink) {
    let end = std::time::Instant::now() + T;
    while p.state() != PlayerState::Stopped {
        sink.advance(64);
        assert!(std::time::Instant::now() < end, "state {:?}", p.state());
        std::thread::sleep(Duration::from_micros(200));
    }
}

fn states(rx: &Receiver<PlayerEvent>) -> Vec<PlayerEvent> {
    rx.try_iter().collect()
}

fn st(s: PlayerState) -> PlayerEvent {
    PlayerEvent::StateChanged(s)
}

#[test]
fn plays_a_track_to_the_end_through_the_whole_state_machine() {
    let sink = FakeSink::new();
    let (p, rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 5000).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(2, 0, 5000));
    assert_eq!(
        states(&rx),
        vec![
            st(PlayerState::Opening),
            st(PlayerState::Playing),
            PlayerEvent::TrackStarted(0),
            st(PlayerState::Draining),
            st(PlayerState::Stopped),
            PlayerEvent::Finished,
        ]
    );
    assert_eq!(
        sink.control_calls(),
        vec![
            Call::Open(StreamFormat {
                rate: 48000,
                channels: 2,
                bits: 24,
                container: Container::I24In32
            }),
            Call::Drain,
            Call::Close
        ]
    );
    assert!(p.position().is_none());
    assert!(!p.status().active);
}

/// The position is frames written minus the device's delay, so it follows what the device has played, within a period.
#[test]
fn position_follows_the_device_clock() {
    let sink = FakeSink::new().manual_clock(512);
    let (p, _rx) = player(&sink);
    p.play(Marker::new(44100, 2, 16, 100_000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.queued_frames() == 512));
    assert_eq!(p.position().unwrap().frame, 0);
    let mut played = 0u64;
    for step in [100u64, 300, 7, 1000] {
        played += sink.advance(step);
        // converges to exactly the frames heard once the sink thread has refreshed its delay
        let ok = sink.wait_until(T, |_| {
            let pos = p.position().unwrap().frame;
            pos == played
        });
        assert!(ok, "position {:?}, heard {played}", p.position());
        assert_eq!(sink.heard_frames(), played);
    }
    // never ahead of what was written, never behind what was heard by more than the device's queue
    let pos = p.position().unwrap().frame;
    assert!(pos <= sink.frames_accepted() && pos >= played);
    stop(&p, &sink);
}

#[test]
fn pause_and_resume_neither_repeat_nor_skip_a_frame() {
    let sink = FakeSink::new().manual_clock(300);
    let (p, rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 4000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.queued_frames() == 300));
    sink.advance(120);
    p.pause().unwrap();
    assert_eq!(p.state(), PlayerState::Paused);
    assert!(sink.is_paused());
    // while paused the clock does not run, but the ring keeps filling
    assert_eq!(sink.advance(50), 0);
    let at = sink.heard_frames();
    assert_eq!(at, 120);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(p.position().unwrap().frame, 120);
    p.resume().unwrap();
    assert_eq!(p.state(), PlayerState::Playing);
    // let it run to the end
    let end = std::time::Instant::now() + T;
    while p.state() != PlayerState::Stopped {
        sink.advance(200);
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(sink.heard(), expect(2, 0, 4000));
    let ev = states(&rx);
    assert!(ev.contains(&st(PlayerState::Paused)));
    assert!(p.pause().is_err());
}

/// Runs the fake device's clock in the background while it exists, for steps that need a blocked write to return.
struct Clock {
    done: Arc<std::sync::atomic::AtomicBool>,
    h: Option<std::thread::JoinHandle<()>>,
}

impl Clock {
    fn run(sink: &FakeSink) -> Clock {
        Clock::run_until_flushes(sink, usize::MAX)
    }

    /// Stops advancing once the device has been flushed `n` times, so nothing after the flush is heard.
    fn run_until_flushes(sink: &FakeSink, n: usize) -> Clock {
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (d2, s2) = (done.clone(), sink.clone());
        let h = std::thread::spawn(move || {
            while !d2.load(std::sync::atomic::Ordering::Relaxed) {
                if flushes(&s2) >= n {
                    break;
                }
                s2.advance(8);
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        Clock { done, h: Some(h) }
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
        self.h.take().unwrap().join().unwrap();
    }
}

fn flushes(sink: &FakeSink) -> usize {
    sink.control_calls().iter().filter(|c| **c == Call::Flush).count()
}

#[test]
fn seek_lands_on_the_requested_frame_whatever_the_state() {
    for paused in [false, true] {
        let sink = FakeSink::new().manual_clock(256);
        let (p, _rx) = player(&sink);
        p.play(Marker::new(48000, 2, 24, 50_000).track()).unwrap();
        assert!(sink.wait_until(T, |s| s.queued_frames() == 256));
        sink.advance(100);
        if paused {
            let _c = Clock::run(&sink);
            p.pause().unwrap();
        }
        for (i, target) in [30_000u64, 5, 49_000, 12_345].into_iter().enumerate() {
            p.seek(target).unwrap();
            // the position reads the target at once, before any audio of it is heard
            assert_eq!(p.position().unwrap().frame, target);
            {
                // let a write that was blocked on the old audio return, so the flush can run
                let _c = Clock::run_until_flushes(&sink, i + 1);
                assert!(sink.wait_until(T, |s| flushes(s) > i), "flush after seek({target})");
            }
            if paused {
                assert!(sink.is_paused());
                assert_eq!(p.state(), PlayerState::Paused);
                // paused: the ring refills with audio from the target, but none reaches the device
                std::thread::sleep(Duration::from_millis(20));
                assert_eq!(sink.queued_frames(), 0);
                assert_eq!(p.position().unwrap().frame, target);
                p.resume().unwrap();
            }
            assert!(sink.wait_until(T, |s| s.queued_frames() > 0));
            let heard_before = sink.heard().len();
            sink.advance(10);
            let h = sink.heard();
            assert_eq!(
                &h[heard_before..heard_before + 20],
                &expect(2, target, target + 10)[..],
                "after seek({target})"
            );
            if paused {
                let _c = Clock::run(&sink);
                p.pause().unwrap();
            }
        }
        stop(&p, &sink);
    }
}

#[test]
fn same_format_tracks_are_gapless_with_no_device_call_between() {
    let sink = FakeSink::new().manual_clock(300);
    let (p, rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 3000).track()).unwrap();
    p.queue_next(Marker::new(48000, 2, 24, 2000).track()).unwrap();
    finish(&p, &sink);
    let mut want = expect(2, 0, 3000);
    want.extend(expect(2, 0, 2000));
    assert_eq!(sink.heard(), want);
    assert_eq!(
        sink.control_calls()
            .iter()
            .filter(|c| matches!(c, Call::Open(_)))
            .count(),
        1
    );
    assert_eq!(
        sink.control_calls().iter().filter(|c| matches!(c, Call::Close)).count(),
        1
    );
    let ev = states(&rx);
    assert!(ev.contains(&PlayerEvent::TrackStarted(0)) && ev.contains(&PlayerEvent::TrackStarted(1)));
    assert!(!ev.iter().any(|e| matches!(e, PlayerEvent::FormatChanging { .. })));
}

/// Decision D6: a rate change is drain, `FormatChanging`, `Paused`, reopen, resume, `Playing`, in that order, observable.
#[test]
fn a_rate_change_between_tracks_is_an_explicit_paused_step() {
    let sink = FakeSink::new().manual_clock(300);
    let (p, rx) = player(&sink);
    p.play(Marker::new(44100, 2, 16, 3000).track()).unwrap();
    p.queue_next(Marker::new(96000, 2, 24, 2000).track()).unwrap();
    finish(&p, &sink);
    let mut want = expect(2, 0, 3000);
    want.extend(expect(2, 0, 2000));
    assert_eq!(sink.heard(), want, "no frame lost or repeated across the reopen");
    let f44 = StreamFormat {
        rate: 44100,
        channels: 2,
        bits: 16,
        container: Container::I16,
    };
    let f96 = StreamFormat {
        rate: 96000,
        channels: 2,
        bits: 24,
        container: Container::I24In32,
    };
    let ev: Vec<_> = states(&rx)
        .into_iter()
        .filter(|e| !matches!(e, PlayerEvent::TrackStarted(_)))
        .collect();
    assert_eq!(
        ev,
        vec![
            st(PlayerState::Opening),
            st(PlayerState::Playing),
            st(PlayerState::Draining),
            PlayerEvent::FormatChanging { from: f44, to: f96 },
            st(PlayerState::Paused),
            st(PlayerState::Opening),
            st(PlayerState::Playing),
            st(PlayerState::Draining),
            st(PlayerState::Stopped),
            PlayerEvent::Finished,
        ]
    );
    let calls = sink.control_calls();
    assert_eq!(
        calls,
        vec![
            Call::Open(f44),
            Call::Drain,
            Call::Close,
            Call::Open(f96),
            Call::Resume,
            Call::Drain,
            Call::Close
        ]
    );
}

#[test]
fn position_is_continuous_across_a_gapless_boundary_and_a_reopen() {
    for rates in [(48000u32, 48000u32), (44100, 96000)] {
        let sink = FakeSink::new().manual_clock(400);
        let (p, _rx) = player(&sink);
        p.play(Marker::new(rates.0, 2, 24, 1000).track()).unwrap();
        p.queue_next(Marker::new(rates.1, 2, 24, 1000).track()).unwrap();
        let mut last = (0u64, 0u64);
        let end = std::time::Instant::now() + T;
        while p.state() != PlayerState::Stopped {
            sink.advance(37);
            if let Some(pos) = p.position() {
                // within a track the position only moves forward, and the track number never goes back
                assert!(pos.ordinal >= last.0, "ordinal went back");
                if pos.ordinal == last.0 {
                    assert!(pos.frame >= last.1, "position went back: {} -> {}", last.1, pos.frame);
                }
                last = (pos.ordinal, pos.frame);
            }
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_micros(300));
        }
        let mut want = expect(2, 0, 1000);
        want.extend(expect(2, 0, 1000));
        assert_eq!(sink.heard(), want);
        assert_eq!(last.0, 1);
    }
}

#[test]
fn a_busy_device_fails_play_with_the_reason_and_leaves_failed() {
    let sink = FakeSink::new();
    sink.fail_next_open(SinkError::Busy);
    let (p, _rx) = player(&sink);
    let e = p.play(Marker::new(48000, 2, 24, 1000).track()).unwrap_err();
    assert!(matches!(e, PlayerError::Sink(SinkError::Busy)), "{e}");
    assert!(matches!(p.state(), PlayerState::Failed(_)));
    let s = p.status();
    assert!(!s.active);
    assert!(s.fallback_reason.unwrap().contains("in use"));
    // and the player is usable again afterwards
    p.play(Marker::new(48000, 2, 24, 500).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(2, 0, 500));
}

#[test]
fn an_unsupported_rate_is_refused_not_converted() {
    let sink = FakeSink::new().with_rates(&[44100]);
    let (p, _rx) = player(&sink);
    let e = p.play(Marker::new(96000, 2, 24, 1000).track()).unwrap_err();
    assert!(matches!(e, PlayerError::Sink(SinkError::Unsupported)));
    assert_eq!(sink.heard_frames(), 0);
}

#[test]
fn a_write_failure_mid_track_fails_the_player_and_closes_the_device() {
    let sink = FakeSink::new();
    sink.fail_writes_after(1000, SinkError::Invalidated);
    let (p, rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 20_000).track()).unwrap();
    let end = std::time::Instant::now() + T;
    while !matches!(p.state(), PlayerState::Failed(_)) {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(sink.wait_until(T, |s| !s.is_open()));
    assert!(sink.heard_frames() >= 1000 && sink.heard_frames() < 20_000);
    assert!(
        states(&rx)
            .iter()
            .any(|e| matches!(e, PlayerEvent::StateChanged(PlayerState::Failed(_))))
    );
    assert!(p.position().is_none());
}

#[test]
fn short_writes_are_offered_again_not_dropped() {
    let sink = FakeSink::new().with_accept_limit(7);
    let (p, _rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 3000).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(2, 0, 3000));
}

#[test]
fn device_events_fail_the_player() {
    for ev in [DeviceEvent::Invalidated, DeviceEvent::FormatLost] {
        let sink = FakeSink::new().manual_clock(100);
        let (p, _rx) = player(&sink);
        p.play(Marker::new(48000, 2, 24, 50_000).track()).unwrap();
        assert!(sink.wait_until(T, |s| s.queued_frames() == 100));
        sink.inject_event(ev);
        let end = std::time::Instant::now() + T;
        while !matches!(p.state(), PlayerState::Failed(_)) {
            sink.advance(1);
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn a_source_error_fails_the_player() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let mut m = Marker::new(48000, 2, 24, 50_000);
    m.fail_at = Some(2000);
    // the failure may land before the device has answered, in which case play itself reports it
    let _ = p.play(m.track());
    let end = std::time::Instant::now() + T;
    while !matches!(p.state(), PlayerState::Failed(_)) {
        assert!(std::time::Instant::now() < end, "state {:?}", p.state());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(p.status().state, PlayerState::Failed(ref r) if r.contains("injected")));
}

/// A source that blocks until aborted.
struct Stall {
    fmt: TrackFormat,
    gate: Arc<(Mutex<bool>, Condvar)>,
}

impl PcmSource for Stall {
    fn format(&self) -> TrackFormat {
        self.fmt
    }
    fn read_block(&mut self, _out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        let (m, cv) = &*self.gate;
        let mut a = m.lock().unwrap();
        while !*a {
            a = cv.wait(a).unwrap();
        }
        Err(SourceError("aborted".into()))
    }
    fn seek(&mut self, _f: u64) -> Result<(), SourceError> {
        Ok(())
    }
}

fn stalled() -> (Track, Arc<(Mutex<bool>, Condvar)>) {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let g2 = gate.clone();
    let abort: AbortFn = Arc::new(move || {
        *g2.0.lock().unwrap() = true;
        g2.1.notify_all();
    });
    let src = Stall {
        fmt: TrackFormat {
            rate: 48000,
            channels: 2,
            bits: 24,
            total_frames: None,
        },
        gate: gate.clone(),
    };
    (Track::new(src).with_abort(abort), gate)
}

#[test]
fn stop_aborts_a_stalled_source_and_ends_stopped_not_failed() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let (t, _g) = stalled();
    p.play(t).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(p.state(), PlayerState::Playing);
    p.stop();
    assert_eq!(p.state(), PlayerState::Stopped);
    assert!(!sink.is_open());
    // the player still works
    p.play(Marker::new(48000, 2, 24, 300).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(2, 0, 300));
}

#[test]
fn a_stall_that_ends_in_an_error_without_a_stop_fails_the_player() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let (t, gate) = stalled();
    p.play(t).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    *gate.0.lock().unwrap() = true; // the download died
    gate.1.notify_all();
    let end = std::time::Instant::now() + T;
    while !matches!(p.state(), PlayerState::Failed(_)) {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacing_a_track_aborts_the_old_one() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let (t, _g) = stalled();
    p.play(t).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    p.play(Marker::new(48000, 2, 24, 400).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(2, 0, 400));
}

#[test]
fn mono_on_a_stereo_only_device_is_duplicated_and_labelled() {
    let sink = FakeSink::new()
        .manual_clock(300)
        .with_channels(2)
        .with_backend("direct hw, integer, native rate");
    let (p, _rx) = player(&sink);
    p.play(Marker::new(44100, 1, 16, 2000).track()).unwrap();
    assert_eq!(
        p.status().label.as_deref(),
        Some("direct hw, integer, native rate, mono duplicated")
    );
    finish(&p, &sink);
    let want: Vec<i32> = expect(1, 0, 2000).into_iter().flat_map(|s| [s, s]).collect();
    assert_eq!(sink.heard(), want);
}

#[test]
fn a_channel_count_the_player_cannot_adapt_is_refused() {
    let sink = FakeSink::new().with_channels(2);
    let (p, _rx) = player(&sink);
    let e = p.play(Marker::new(48000, 6, 24, 1000).track()).unwrap_err();
    assert!(matches!(e, PlayerError::ChannelMismatch { wanted: 6, got: 2 }));
    assert!(!sink.is_open());
}

#[test]
fn volume_is_applied_before_the_sink_and_unity_leaves_samples_alone() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    p.set_volume(100);
    p.play(Marker::new(48000, 1, 24, 1000).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(sink.heard(), expect(1, 0, 1000));
    assert_eq!(p.status().label, None);

    let sink = FakeSink::new().manual_clock(300);
    let (p, _rx) = player(&sink);
    p.set_volume(50);
    p.play(Marker::new(48000, 1, 24, 1000).track()).unwrap();
    assert!(p.status().label.unwrap().ends_with("software volume applied"));
    finish(&p, &sink);
    let g = bad_apple_sink::VolumeCurve::new(50).gain();
    let want: Vec<i32> = expect(1, 0, 1000)
        .into_iter()
        .map(|s| (f64::from(s) * g).round() as i32)
        .collect();
    assert_eq!(sink.heard(), want);
}

#[test]
fn queue_next_needs_something_playing_and_the_end_can_be_taken_back() {
    let sink = FakeSink::new().manual_clock(200);
    let (p, _rx) = player(&sink);
    assert!(matches!(
        p.queue_next(Marker::new(48000, 2, 24, 10).track()),
        Err(PlayerError::NotPlaying)
    ));
    p.play(Marker::new(48000, 2, 24, 500).track()).unwrap();
    // the whole first track is decoded and its End queued, but the device has played little: the queue can still grow
    assert!(sink.wait_until(T, |s| s.queued_frames() == 200));
    std::thread::sleep(Duration::from_millis(30));
    p.queue_next(Marker::new(48000, 2, 24, 300).track()).unwrap();
    let end = std::time::Instant::now() + T;
    while p.state() != PlayerState::Stopped {
        sink.advance(50);
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut want = expect(2, 0, 500);
    want.extend(expect(2, 0, 300));
    assert_eq!(sink.heard(), want);
}

#[test]
fn seek_and_pause_need_a_playing_track() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    assert!(matches!(p.seek(5), Err(PlayerError::NotPlaying)));
    assert!(matches!(p.pause(), Err(PlayerError::NotPlaying)));
    assert!(matches!(p.resume(), Err(PlayerError::NotPlaying)));
    p.stop(); // stopping while stopped is fine
}

#[test]
fn dropping_the_player_stops_it() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let (t, _g) = stalled();
    p.play(t).unwrap();
    drop(p);
    assert!(!sink.is_open());
}

/// The whole chain with a real ALAC file: reader, decoder, trim, ring, sink.
#[test]
fn plays_a_real_alac_fixture_bit_for_bit() {
    use bad_apple_alac::fixture::*;
    use bad_apple_alac::{PcmStream, SymphoniaDecoder};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../alac/testdata");
    let set = PacketSet::from_progressive_m4a(&std::fs::read(dir.join("s24_96000_stereo.m4a")).unwrap()).unwrap();
    let file = build_fmp4(&set, &BuildOpts::real(set.packets.len(), 2));
    let want = {
        let mut s = PcmStream::open(std::io::Cursor::new(file.clone()), SymphoniaDecoder::new()).unwrap();
        let mut out = Vec::new();
        while s.read_block(&mut out).unwrap().is_some() {}
        out
    };
    let sink = FakeSink::new().with_rates(&[96000]);
    let (p, _rx) = player(&sink);
    let s = PcmStream::open(std::io::Cursor::new(file), SymphoniaDecoder::new()).unwrap();
    p.play(Track::new(s)).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert!(sink.heard() == want);
    assert_eq!(sink.opens()[0].container, Container::I24In32);
}

/// A queued track can be taken back until it sounds, whether or not the decoder has already read into it.
#[test]
fn a_queued_track_taken_back_is_never_heard() {
    for first in [3000, 40_000] {
        let sink = FakeSink::new().manual_clock(256);
        let (p, _rx) = player(&sink);
        p.play(Marker::new(48000, 2, 24, first).track()).unwrap();
        assert!(!p.unqueue(), "nothing is queued");
        p.queue_next(Marker::new(48000, 2, 24, 2000).track()).unwrap();
        assert!(sink.wait_until(T, |s| s.queued_frames() == 256));
        assert!(p.unqueue(), "first {first}");
        finish(&p, &sink);
        assert_eq!(sink.heard(), expect(2, 0, first), "only the first is heard");
    }
}

/// A seek after the track has played to its end starts it again from there: the device is reopened and the audio heard is
/// the requested frames. (It used to answer `NotPlaying`, which the server turned into a 500.)
#[test]
fn a_seek_after_the_track_ended_restarts_it_from_there() {
    let sink = FakeSink::new();
    let (p, rx) = player(&sink);
    assert!(
        matches!(p.seek(0), Err(PlayerError::NotPlaying)),
        "nothing was ever played"
    );
    p.play(Marker::new(48000, 2, 24, 5000).track()).unwrap();
    wait_state(&p, PlayerState::Stopped);
    let before = sink.heard().len();
    let _ = states(&rx);

    p.seek(1000).unwrap();
    wait_state(&p, PlayerState::Stopped);
    assert_eq!(&sink.heard()[before..], &expect(2, 1000, 5000)[..]);
    let finished = states(&rx).iter().filter(|e| **e == PlayerEvent::Finished).count();
    assert_eq!(finished, 1, "it finishes again, once");

    p.stop();
    assert!(
        matches!(p.seek(10), Err(PlayerError::NotPlaying)),
        "a stop leaves nothing to restart"
    );
}

/// A seek while the device is playing out the last frames (Draining) restarts the track from there, and the old drain's
/// end does not stop the new playback.
#[test]
fn a_seek_while_the_device_drains_restarts_the_track() {
    let sink = FakeSink::new();
    sink.hold_drain();
    let (p, rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 5000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.is_draining()));
    assert_eq!(p.state(), PlayerState::Draining);
    let heard_before = sink.heard().len();
    p.seek(2000).unwrap();
    sink.release_drain();
    wait_state(&p, PlayerState::Stopped);
    let h = sink.heard();
    assert_eq!(
        &h[h.len() - expect(2, 2000, 5000).len()..],
        &expect(2, 2000, 5000)[..],
        "ends with frames 2000..5000"
    );
    assert!(h.len() > heard_before);
    let ev = states(&rx);
    assert_eq!(
        ev.iter().filter(|e| **e == PlayerEvent::Finished).count(),
        1,
        "one Finished, from the new playback: {ev:?}"
    );
}

/// A device call that never returns must not hang `stop` for ever: it gives up after its limit and reports Stopped.
#[test]
fn stop_gives_up_on_a_device_that_never_returns() {
    let sink = FakeSink::new();
    sink.hold_drain();
    let (p, _rx) = player(&sink);
    p.play(Marker::new(48000, 2, 24, 5000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.is_draining()));
    let t0 = std::time::Instant::now();
    p.stop();
    assert!(
        t0.elapsed() < Duration::from_secs(8),
        "stop returned after {:?}",
        t0.elapsed()
    );
    assert_eq!(p.state(), PlayerState::Stopped);
    assert!(p.is_stuck());
    sink.release_drain();
}

/// A seek while the device drains before a rate change seeks in the track still heard; the queued one follows as before.
/// (It used to answer `NotPlaying`, and one landing while the device was closed left the player paused with no device.)
#[test]
fn a_seek_during_a_format_change_drain_seeks_the_track_heard() {
    let sink = FakeSink::new();
    sink.hold_drain();
    let (p, _rx) = player(&sink);
    p.play(Marker::new(44100, 2, 16, 3000).track()).unwrap();
    p.queue_next(Marker::new(96000, 2, 24, 2000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.is_draining()));
    p.seek(1000).unwrap();
    sink.release_drain();
    wait_state(&p, PlayerState::Stopped);
    let mut want = expect(2, 1000, 3000);
    want.extend(expect(2, 0, 2000));
    let h = sink.heard();
    assert!(
        h.ends_with(&want),
        "heard {} samples, wanted the last {}",
        h.len(),
        want.len()
    );
}

/// Tracks of different depths need the device reopened between them, so they cannot be mixed: no crossfade is made.
#[test]
fn a_crossfade_between_bit_depths_plays_one_after_the_other() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    sink.hold_drain();
    p.play(Marker::new(48000, 2, 24, 48_000).track()).unwrap();
    p.queue_next_crossfade(Marker::new(48000, 2, 16, 48_000).track(), 500)
        .unwrap();
    sink.release_drain();
    wait_state(&p, PlayerState::Stopped);
    let mut want = expect(2, 0, 48_000);
    want.extend(expect(2, 0, 48_000));
    assert!(sink.heard() == want, "the tracks were mixed");
}

/// A source whose second block waits until the gate is opened.
struct Gated(Marker, Arc<(Mutex<bool>, Condvar)>);

impl PcmSource for Gated {
    fn format(&self) -> TrackFormat {
        self.0.format()
    }
    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        if self.0.pos > 0 {
            let (m, cv) = &*self.1;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
        }
        self.0.read_block(out)
    }
    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.0.seek(frame)
    }
}

/// `unqueue` that gave up on a stalled decoder must not be carried out later: the caller was told the track stays.
#[test]
fn an_unqueue_that_times_out_leaves_the_queue_as_it_was() {
    let sink = FakeSink::new();
    let (p, _rx) = player(&sink);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    p.play(Track::new(Gated(Marker::new(48000, 2, 24, 3000), gate.clone())))
        .unwrap();
    p.queue_next(Marker::new(48000, 2, 24, 2000).track()).unwrap();
    // The first block is heard; the decoder is now stuck reading the second.
    assert!(sink.wait_until(T, |s| !s.heard().is_empty()));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!p.unqueue());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    wait_state(&p, PlayerState::Stopped);
    let mut want = expect(2, 0, 3000);
    want.extend(expect(2, 0, 2000));
    assert_eq!(sink.heard(), want);
}

/// A pause pressed while the device is changing format holds the next track; it used to be dropped.
#[test]
fn a_pause_during_a_format_change_is_kept() {
    let sink = FakeSink::new();
    sink.hold_drain();
    let (p, _rx) = player(&sink);
    p.play(Marker::new(44100, 2, 16, 3000).track()).unwrap();
    p.queue_next(Marker::new(96000, 2, 24, 2000).track()).unwrap();
    assert!(sink.wait_until(T, |s| s.is_draining()));
    let s2 = sink.clone();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        s2.release_drain();
    });
    p.pause().expect("a pause in a format change");
    release.join().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(p.state(), PlayerState::Paused);
    assert_eq!(
        sink.heard(),
        expect(2, 0, 3000),
        "nothing of the next track is heard while paused"
    );
    p.resume().unwrap();
    wait_state(&p, PlayerState::Stopped);
    let mut want = expect(2, 0, 3000);
    want.extend(expect(2, 0, 2000));
    assert_eq!(sink.heard(), want);
}

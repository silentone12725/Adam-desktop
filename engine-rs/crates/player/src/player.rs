//! The route-facing API: load, queue, pause, resume, seek, stop, volume, position, status.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;

use bad_apple_sink::{AudioOutputSink, Negotiated, status_label};

use crate::core::{DecCmd, Shared, SinkCmd, Slot};
use crate::source::Track;
use crate::state::{PlayerError, PlayerEvent, PlayerState};

#[derive(Debug, Clone, Copy)]
pub struct PlayerConfig {
    /// Ring length in milliseconds of audio, 200 to 500 (clamped).
    pub ring_ms: u32,
    /// Frames offered to the sink per write: how often the player looks for a seek, pause or stop between writes.
    pub period_frames: usize,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        PlayerConfig {
            ring_ms: 300,
            period_frames: 1024,
        }
    }
}

/// Where playback is: the track (by the order it was given, from 0) and the frame in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub ordinal: u64,
    pub frame: u64,
    pub rate: u32,
}

impl Position {
    pub fn millis(&self) -> u64 {
        self.frame * 1000 / u64::from(self.rate.max(1))
    }
}

/// What `GET /api/v1/audio/output` reports (spec section 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub active: bool,
    pub state: PlayerState,
    pub negotiated: Option<Negotiated>,
    /// The spec's label with its `mono duplicated` and `software volume applied` suffixes.
    pub label: Option<String>,
    pub volume_percent: u8,
    pub fallback_reason: Option<String>,
}

pub struct Player {
    sh: Arc<Shared>,
    events: std::sync::Mutex<Option<Receiver<PlayerEvent>>>,
    threads: Vec<JoinHandle<()>>,
}

impl Player {
    pub fn new<S: AudioOutputSink + 'static>(sink: S, cfg: PlayerConfig) -> Player {
        let (tx, rx) = channel();
        let sh = Shared::new(tx, cfg.ring_ms.clamp(200, 500));
        let period = cfg.period_frames.max(1);
        let d = {
            let sh = sh.clone();
            std::thread::Builder::new()
                .name("adam-decode".into())
                .spawn(move || crate::decode::run(sh))
                .expect("spawn")
        };
        let s = {
            let sh = sh.clone();
            std::thread::Builder::new()
                .name("adam-sink".into())
                .spawn(move || crate::sinkthread::run(sh, Box::new(sink), period))
                .expect("spawn")
        };
        Player {
            sh,
            events: std::sync::Mutex::new(Some(rx)),
            threads: vec![d, s],
        }
    }

    /// The event receiver, once.
    pub fn events(&self) -> Option<Receiver<PlayerEvent>> {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn slot(g: &mut crate::core::Core, t: Track) -> (Slot, Option<crate::source::AbortFn>) {
        let info = t.source.format();
        let ordinal = g.next_ordinal;
        g.next_ordinal += 1;
        if let Some(a) = &t.abort {
            g.aborts.push((ordinal, a.clone()));
        }
        (
            Slot {
                ordinal,
                fmt: info.stream_format(),
                source: t.source,
                begin: 0,
                started: false,
                needs_seek: false,
                touched: false,
                next_expected: 0,
                total: info.total_frames,
                gain: None,
                xfade_ms: 0,
            },
            t.abort,
        )
    }

    /// Starts `track`, replacing whatever played. Returns once the device is open (so a refusal can fall back to VLC) or
    /// has failed; after `Err` the state is `Failed(reason)`.
    pub fn play(&self, track: Track) -> Result<(), PlayerError> {
        let aborts = self.take_aborts();
        for a in aborts {
            a();
        }
        let mut g = self.sh.lock();
        if g.shutdown {
            return Err(PlayerError::Shutdown);
        }
        let epoch = g.bump();
        g.fallback_reason = None;
        g.want_paused = false;
        g.finished = None;
        let (slot, _) = Self::slot(&mut g, track);
        let fmt = slot.fmt;
        g.heard_fmt = Some(fmt);
        g.base_hint = (slot.ordinal, 0);
        g.rate = fmt.rate;
        g.open_result = None;
        g.set_state(PlayerState::Opening);
        g.dec_cmds.push_back(DecCmd::Play(slot));
        g.sink_cmds.push_back(SinkCmd::Open { epoch, fmt });
        self.sh.cv.notify_all();
        loop {
            if g.shutdown {
                return Err(PlayerError::Shutdown);
            }
            if let Some(r) = g.open_result.take() {
                return r.map(|_| ());
            }
            // The track failed or the player was stopped before the device answered.
            match &g.state {
                PlayerState::Failed(r) => return Err(PlayerError::Source(r.clone())),
                PlayerState::Stopped => return Err(PlayerError::NotPlaying),
                _ => {}
            }
            g = self.sh.wait(g);
        }
    }

    /// Queues the track that plays after the current one. Same format: gapless, no device call between them. Different:
    /// the explicit drain, `FormatChanging`, `Paused`, reopen sequence.
    pub fn queue_next(&self, track: Track) -> Result<u64, PlayerError> {
        self.queue_after(track, 0)
    }

    /// [`queue_next`](Self::queue_next) with a crossfade: the end of the current track and the start of this one overlap
    /// over `crossfade_ms` (equal-power), when both are the same format (rate, channels and depth) and their lengths are known;
    /// otherwise they play gapless. Only a track reaching its natural end fades: a seek or a new `play` cuts at once.
    pub fn queue_next_crossfade(&self, track: Track, crossfade_ms: u32) -> Result<u64, PlayerError> {
        self.queue_after(track, crossfade_ms.min(12_000))
    }

    fn queue_after(&self, track: Track, xfade_ms: u32) -> Result<u64, PlayerError> {
        let mut g = self.sh.lock();
        if !matches!(
            g.state,
            PlayerState::Playing | PlayerState::Paused | PlayerState::Opening
        ) {
            return Err(PlayerError::NotPlaying);
        }
        // `End` already consumed (the sink is draining) is too late; one still in the ring is taken back.
        let end_consumed = g.ending && !g.items.iter().any(|i| matches!(i, crate::core::Item::End { .. }));
        if end_consumed {
            return Err(PlayerError::TooLate);
        }
        // Tracks played past cannot be read again, so their abort handles are let go.
        let heard = g.position().0;
        g.aborts.retain(|(o, _)| *o >= heard);
        let (mut slot, _) = Self::slot(&mut g, track);
        slot.xfade_ms = xfade_ms;
        let ordinal = slot.ordinal;
        g.dec_cmds.push_back(DecCmd::Queue(slot));
        self.sh.cv.notify_all();
        Ok(ordinal)
    }

    /// Takes back every track queued behind the one being heard. `false` when there is none, or when the next one has
    /// already started to sound.
    pub fn unqueue(&self) -> bool {
        let mut g = self.sh.lock();
        g.unqueued = None;
        g.dec_cmds.push_back(DecCmd::Unqueue);
        self.sh.cv.notify_all();
        // The decoder takes commands between blocks; one stuck on a slow source is not waited for.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while g.unqueued.is_none() && !g.shutdown && std::time::Instant::now() < until {
            g = self.sh.wait_timeout(g, std::time::Duration::from_millis(5));
        }
        // Not taken up in time: withdrawn, so that what is answered here stays true.
        g.dec_cmds.retain(|c| !matches!(c, DecCmd::Unqueue));
        let Some(Some(kept)) = g.unqueued.take() else {
            return false;
        };
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut g.aborts).into_iter().partition(|(o, _)| *o > kept);
        g.aborts = stay;
        drop(g);
        for (_, abort) in gone {
            abort();
        }
        true
    }

    /// Sets the equalizer. Takes effect within a block or two; no effect on the samples when it is flat.
    pub fn set_dsp(&self, cfg: crate::dsp::DspConfig) {
        let mut g = self.sh.lock();
        if g.dsp != cfg {
            g.dsp = cfg;
            g.dsp_ver += 1;
        }
    }

    /// Loudness normalisation (Sound Check): each track starting from now on is measured and played at -16 LUFS.
    pub fn set_normalise(&self, on: bool) {
        self.sh.lock().normalise = on;
    }

    fn take_aborts(&self) -> Vec<crate::source::AbortFn> {
        let mut g = self.sh.lock();
        g.aborts.drain(..).map(|(_, a)| a).collect()
    }

    /// Whether a pause or resume has a track to act on: one playing or paused, or on its way there (opening, or draining
    /// before a format change).
    fn pausable(g: &crate::core::Core) -> bool {
        match g.state {
            PlayerState::Playing | PlayerState::Paused | PlayerState::Opening => true,
            PlayerState::Draining => g.finished.is_none(),
            _ => false,
        }
    }

    pub fn pause(&self) -> Result<(), PlayerError> {
        let mut g = self.sh.lock();
        if !Self::pausable(&g) {
            return Err(PlayerError::NotPlaying);
        }
        g.want_paused = true;
        self.sh.cv.notify_all();
        while !matches!(g.state, PlayerState::Paused) {
            if g.shutdown || !g.want_paused || matches!(g.state, PlayerState::Failed(_) | PlayerState::Stopped) {
                return Err(PlayerError::NotPlaying);
            }
            g = self.sh.wait(g);
        }
        Ok(())
    }

    pub fn resume(&self) -> Result<(), PlayerError> {
        let mut g = self.sh.lock();
        if !Self::pausable(&g) {
            return Err(PlayerError::NotPlaying);
        }
        g.want_paused = false;
        self.sh.cv.notify_all();
        while !matches!(g.state, PlayerState::Playing) {
            if g.shutdown || g.want_paused || matches!(g.state, PlayerState::Failed(_) | PlayerState::Stopped) {
                return Err(PlayerError::NotPlaying);
            }
            g = self.sh.wait(g);
        }
        Ok(())
    }

    /// Seeks in the track being heard to `frame`: stale audio is dropped, the device flushed, and playback continues (or
    /// stays paused) from exactly that frame.
    ///
    /// A seek while the last track drains, or after it has ended, starts that track again from `frame`: its source is
    /// still held, so the device is reopened and playback resumes there. One that lands in a format change stays in the
    /// track heard: the device goes back to its format.
    pub fn seek(&self, frame: u64) -> Result<(), PlayerError> {
        let mut g = self.sh.lock();
        let ended = match g.state {
            PlayerState::Playing | PlayerState::Paused | PlayerState::Opening => false,
            PlayerState::Draining => g.finished.is_some(),
            PlayerState::Stopped if g.finished.is_some() => true,
            _ => return Err(PlayerError::NotPlaying),
        };
        let fmt = g.heard_fmt.ok_or(PlayerError::NotPlaying)?;
        let reopening = ended || g.state == PlayerState::Draining;
        let (ordinal, _) = g.position();
        let epoch = g.bump();
        g.base_hint = (ordinal, frame);
        g.dec_cmds.push_back(DecCmd::Seek { ordinal, frame });
        if ended {
            g.finished = None;
            g.want_paused = false;
        }
        if reopening {
            g.open_result = None;
            g.set_state(PlayerState::Opening);
        }
        // Always `Open`, which only flushes when the device already has this format: a format change may be closing or
        // replacing it right now.
        g.sink_cmds.push_back(SinkCmd::Open { epoch, fmt });
        self.sh.cv.notify_all();
        Ok(())
    }

    /// Moves what is playing to another output, keeping the track, the position, a pause and what is queued. Returns once
    /// the new device is open or has refused (the state is then `Failed(reason)`). Needs a source that can seek.
    pub fn set_sink(&self, sink: Box<dyn AudioOutputSink>) -> Result<(), PlayerError> {
        let mut g = self.sh.lock();
        if !matches!(
            g.state,
            PlayerState::Playing | PlayerState::Paused | PlayerState::Opening
        ) {
            return Err(PlayerError::NotPlaying);
        }
        let fmt = g.heard_fmt.ok_or(PlayerError::NotPlaying)?;
        let (ordinal, frame) = g.position();
        let epoch = g.bump();
        g.base_hint = (ordinal, frame);
        g.open_result = None;
        g.set_state(PlayerState::Opening);
        g.dec_cmds.push_back(DecCmd::Seek { ordinal, frame });
        g.sink_cmds.push_back(SinkCmd::Replace(sink));
        g.sink_cmds.push_back(SinkCmd::Open { epoch, fmt });
        self.sh.cv.notify_all();
        loop {
            if g.shutdown {
                return Err(PlayerError::Shutdown);
            }
            if let Some(r) = g.open_result.take() {
                return r.map(|_| ());
            }
            match &g.state {
                PlayerState::Failed(r) => return Err(PlayerError::Source(r.clone())),
                PlayerState::Stopped => return Err(PlayerError::NotPlaying),
                _ => {}
            }
            g = self.sh.wait(g);
        }
    }

    /// Stops: aborts every source (unblocking a stalled read), drops the queue, flushes and closes the device. Returns
    /// once the device is closed.
    pub fn stop(&self) {
        let aborts = self.take_aborts();
        let mut g = self.sh.lock();
        g.bump();
        g.want_paused = false;
        g.finished = None;
        g.dec_cmds.push_back(DecCmd::Stop);
        g.td_req += 1;
        let want = g.td_req;
        g.sink_cmds.push_back(SinkCmd::Teardown {
            settle: Some(PlayerState::Stopped),
        });
        self.sh.cv.notify_all();
        drop(g);
        for a in aborts {
            a();
        }
        // A device call that never returns (a hung driver) must not hang the caller with it: after the limit the player
        // reports `Stopped` and the stuck thread is left to finish on its own.
        let deadline = std::time::Instant::now() + STOP_LIMIT;
        let mut g = self.sh.lock();
        while g.td_ack < want && !g.shutdown {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                g.set_state(PlayerState::Stopped);
                g.stuck = true;
                self.sh.cv.notify_all();
                break;
            }
            g = self.sh.wait_timeout(g, left);
        }
    }

    pub fn set_volume(&self, percent: u8) {
        self.sh.lock().volume = percent.min(100);
    }

    pub fn volume(&self) -> u8 {
        self.sh.lock().volume
    }

    /// Whether a [`stop`](Self::stop) gave up on the device thread. Make a new player instead of using this one again.
    pub fn is_stuck(&self) -> bool {
        self.sh.lock().stuck
    }

    pub fn state(&self) -> PlayerState {
        self.sh.lock().state.clone()
    }

    /// The frame being heard: frames given to the device minus frames it has not yet played, on the track's own timeline.
    /// Never wall-clock time. `None` unless playing or paused.
    pub fn position(&self) -> Option<Position> {
        let g = self.sh.lock();
        if !matches!(
            g.state,
            PlayerState::Playing | PlayerState::Paused | PlayerState::Draining
        ) {
            return None;
        }
        let (ordinal, frame) = g.position();
        Some(Position {
            ordinal,
            frame,
            rate: g.rate,
        })
    }

    /// [`position`](Self::position), and also where playback got to when it is no longer running: the end of a track that
    /// played out, or the frame a track is being (re)opened at (0 for a new one). `None` after a stop or a failure.
    pub fn heard_position(&self) -> Option<Position> {
        let g = self.sh.lock();
        match g.state {
            PlayerState::Failed(_) => return None,
            PlayerState::Stopped if g.finished.is_none() => return None,
            _ => {}
        }
        let (ordinal, frame) = g.position();
        Some(Position {
            ordinal,
            frame,
            rate: g.rate,
        })
    }

    pub fn status(&self) -> Status {
        let g = self.sh.lock();
        let active = matches!(
            g.state,
            PlayerState::Playing | PlayerState::Paused | PlayerState::Draining
        );
        Status {
            active,
            state: g.state.clone(),
            negotiated: g.negotiated.clone(),
            label: g
                .negotiated
                .as_ref()
                .map(|n| status_label(n, g.mono_duplicated, g.volume)),
            volume_percent: g.volume,
            fallback_reason: g.fallback_reason.clone(),
        }
    }
}

/// The longest `stop` and the drop wait for the device thread.
pub(crate) const STOP_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

impl Drop for Player {
    fn drop(&mut self) {
        let aborts = self.take_aborts();
        {
            let mut g = self.sh.lock();
            g.shutdown = true;
            self.sh.cv.notify_all();
        }
        for a in aborts {
            a();
        }
        // Join with a limit: a thread stuck in a device call is detached instead of hanging the drop.
        let deadline = std::time::Instant::now() + STOP_LIMIT;
        for t in self.threads.drain(..) {
            while !t.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

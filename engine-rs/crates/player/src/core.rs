//! The state both threads and the API share, under one mutex and one condition variable. Neither thread ever holds the
//! lock while it calls the sink or the source: those can block.

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use bad_apple_sink::{AudioOutputSink, Negotiated, StreamFormat};

use crate::source::{AbortFn, PcmSource};
use crate::state::{PlayerError, PlayerEvent, PlayerState};

/// One entry of the ring between the decode thread and the sink thread.
pub(crate) enum Item {
    Block {
        epoch: u64,
        data: Vec<i32>,
    },
    /// What follows belongs to this track and starts at `base` frames into it.
    Start {
        epoch: u64,
        ordinal: u64,
        fmt: StreamFormat,
        base: u64,
        /// Linear gain for this track (loudness normalisation); 1.0 leaves the samples alone.
        gain: f64,
    },
    /// The last track's last block has been queued.
    End {
        epoch: u64,
    },
}

/// A track the decode thread owns.
pub(crate) struct Slot {
    pub ordinal: u64,
    pub fmt: StreamFormat,
    pub source: Box<dyn PcmSource>,
    /// Frame to start (or restart) from.
    pub begin: u64,
    /// `Item::Start` has been queued for the current generation.
    pub started: bool,
    /// The source must be repositioned to `begin` before the next read.
    pub needs_seek: bool,
    /// The source has been read at least once, so starting it again means seeking.
    pub touched: bool,
    pub next_expected: u64,
    /// The track's length in frames when the source knows it (crossfade needs it).
    pub total: Option<u64>,
    /// The loudness-normalisation gain, once measured.
    pub gain: Option<f64>,
    /// Crossfade into this track from the one before it, over this many milliseconds (0: gapless).
    pub xfade_ms: u32,
}

pub(crate) enum DecCmd {
    /// Replace everything with this track.
    Play(Slot),
    /// Append: this track plays after the current one.
    Queue(Slot),
    Seek {
        ordinal: u64,
        frame: u64,
    },
    Stop,
    /// Take back the tracks queued behind the one being heard.
    Unqueue,
}

pub(crate) enum SinkCmd {
    /// Open (or keep open) the device for this format and report.
    Open { epoch: u64, fmt: StreamFormat },
    /// Flush and close the device. `settle` is the state to end in (`Stopped` for a stop; `None` after a failure, whose
    /// state is already set).
    Teardown { settle: Option<PlayerState> },
    /// Close the device and use this output from now on; an `Open` follows.
    Replace(Box<dyn AudioOutputSink>),
}

/// A stretch of the device's timeline that belongs to one track: frames written from `start_written` on are track frames
/// from `base` on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Span {
    pub start_written: u64,
    pub ordinal: u64,
    pub base: u64,
}

pub(crate) struct Core {
    pub epoch: u64,
    pub shutdown: bool,
    pub state: PlayerState,
    pub want_paused: bool,
    pub events: Sender<PlayerEvent>,

    // the ring
    pub items: VecDeque<Item>,
    pub queued_samples: usize,
    pub cap_samples: usize,
    pub ring_ms: u32,

    // commands
    pub dec_cmds: VecDeque<DecCmd>,
    pub sink_cmds: VecDeque<SinkCmd>,
    pub open_result: Option<Result<Negotiated, PlayerError>>,
    /// Teardowns asked for and done, so `stop` can wait for the device to be closed.
    pub td_req: u64,
    pub td_ack: u64,
    /// A `stop` gave up waiting for the device thread: this player cannot be relied on again.
    pub stuck: bool,

    // the clock
    pub frames_written: u64,
    pub delay: u64,
    pub spans: Vec<Span>,
    /// Where playback stands before the first block of a generation has been written: the seek target or 0.
    pub base_hint: (u64, u64),
    pub rate: u32,

    pub next_ordinal: u64,
    /// The answer to `DecCmd::Unqueue`: the track that stays when the ones after it were taken back.
    pub unqueued: Option<Option<u64>>,
    pub aborts: Vec<(u64, AbortFn)>,
    /// `Item::End` is queued or consumed: the last track is on its way out.
    pub ending: bool,
    /// The format of the track being heard: what a seek opens the device (or keeps it open) with.
    pub heard_fmt: Option<StreamFormat>,
    /// The format of the last track once it is draining or has played to its end: its source is still held, so a seek
    /// can reopen the device and start it again. Cleared by `play`, `stop` and the seek that restarts it.
    pub finished: Option<StreamFormat>,
    pub volume: u8,
    pub negotiated: Option<Negotiated>,
    pub mono_duplicated: bool,
    pub fallback_reason: Option<String>,
    /// The equalizer, and a counter the sink thread compares to know when to rebuild its filters.
    pub dsp: crate::dsp::DspConfig,
    pub dsp_ver: u64,
    /// Measure each track's loudness and play it at the Sound Check level.
    pub normalise: bool,
}

pub(crate) struct Shared {
    m: Mutex<Core>,
    pub cv: Condvar,
}

impl Shared {
    pub fn new(events: Sender<PlayerEvent>, ring_ms: u32) -> Arc<Shared> {
        Arc::new(Shared {
            m: Mutex::new(Core {
                epoch: 0,
                shutdown: false,
                state: PlayerState::Stopped,
                want_paused: false,
                events,
                items: VecDeque::new(),
                queued_samples: 0,
                cap_samples: ring_ms as usize * 48 * 2,
                ring_ms,
                dec_cmds: VecDeque::new(),
                sink_cmds: VecDeque::new(),
                open_result: None,
                td_req: 0,
                td_ack: 0,
                stuck: false,
                frames_written: 0,
                delay: 0,
                spans: Vec::new(),
                base_hint: (0, 0),
                rate: 48000,
                next_ordinal: 0,
                unqueued: None,
                aborts: Vec::new(),
                ending: false,
                heard_fmt: None,
                finished: None,
                volume: 100,
                negotiated: None,
                mono_duplicated: false,
                fallback_reason: None,
                dsp: crate::dsp::DspConfig::default(),
                dsp_ver: 0,
                normalise: false,
            }),
            cv: Condvar::new(),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, Core> {
        self.m.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn wait<'a>(&self, g: MutexGuard<'a, Core>) -> MutexGuard<'a, Core> {
        self.cv.wait(g).unwrap_or_else(|e| e.into_inner())
    }

    pub fn wait_timeout<'a>(&self, g: MutexGuard<'a, Core>, d: std::time::Duration) -> MutexGuard<'a, Core> {
        self.cv.wait_timeout(g, d).unwrap_or_else(|e| e.into_inner()).0
    }
}

impl Core {
    pub fn set_state(&mut self, s: PlayerState) {
        if self.state != s {
            self.state = s.clone();
            let _ = self.events.send(PlayerEvent::StateChanged(s));
        }
    }

    pub fn emit(&mut self, e: PlayerEvent) {
        let _ = self.events.send(e);
    }

    /// Queues an entry; blocks count against the ring's capacity.
    pub fn push(&mut self, item: Item) {
        if let Item::Block { data, .. } = &item {
            self.queued_samples += data.len();
        }
        self.items.push_back(item);
    }

    pub fn pop(&mut self) -> Option<Item> {
        let it = self.items.pop_front()?;
        if let Item::Block { data, .. } = &it {
            self.queued_samples -= data.len();
        }
        Some(it)
    }

    pub fn push_front(&mut self, item: Item) {
        if let Item::Block { data, .. } = &item {
            self.queued_samples += data.len();
        }
        self.items.push_front(item);
    }

    pub fn clear_ring(&mut self) {
        self.items.clear();
        self.queued_samples = 0;
    }

    pub fn room(&self) -> bool {
        self.queued_samples < self.cap_samples
    }

    /// Frames the device has played, by the sink's own count.
    pub fn played(&self) -> u64 {
        self.frames_written.saturating_sub(self.delay)
    }

    /// `(ordinal, frame in that track)` that is being heard now.
    pub fn position(&self) -> (u64, u64) {
        let played = self.played();
        match self.spans.iter().rev().find(|s| s.start_written <= played) {
            Some(s) => (s.ordinal, s.base + (played - s.start_written)),
            None => self.base_hint,
        }
    }

    /// A new generation: everything queued or in flight for the old one is stale.
    pub fn bump(&mut self) -> u64 {
        self.epoch += 1;
        self.clear_ring();
        self.frames_written = 0;
        self.delay = 0;
        self.spans.clear();
        self.ending = false;
        self.epoch
    }

    /// `Failed`: nothing more will play. The sink thread tears the device down.
    pub fn fail(&mut self, reason: String) {
        if matches!(self.state, PlayerState::Failed(_)) {
            return;
        }
        self.fallback_reason = Some(reason.clone());
        self.bump();
        self.dec_cmds.push_back(DecCmd::Stop);
        self.td_req += 1;
        self.sink_cmds.push_back(SinkCmd::Teardown { settle: None });
        self.set_state(PlayerState::Failed(reason));
    }
}

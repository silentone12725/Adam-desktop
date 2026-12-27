use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use crate::format::{AudioOutputSink, DeviceEvent, Negotiated, SinkError, StreamFormat};

/// One call a [`FakeSink`] received, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Open(StreamFormat),
    /// A write that accepted this many frames.
    Write(usize),
    Pause,
    Resume,
    Flush,
    Drain,
    Close,
}

struct State {
    // behaviour
    fail_open: Vec<SinkError>,
    fail_write_after: Option<(u64, SinkErrorKind)>,
    accept_limit: Option<usize>,
    rates: Option<Vec<u32>>,
    force_channels: Option<u16>,
    backend: &'static str,
    exclusive: bool,
    /// `None`: the device plays as it is written, keeping `auto_delay` frames of latency. `Some(capacity)`: it plays only
    /// when the test calls `advance`, and a write blocks while `capacity` frames are queued.
    manual_capacity: Option<u64>,
    auto_delay: u64,
    // what happened
    calls: Vec<Call>,
    opened: Option<StreamFormat>,
    channels: usize,
    paused: bool,
    /// Samples accepted and not yet heard / flushed.
    queued: std::collections::VecDeque<i32>,
    /// Everything that reached the speaker, in order.
    heard: Vec<i32>,
    frames_accepted: u64,
    closed_once: bool,
    /// `drain` blocks while set (a device that takes its time to play out), and `draining` says it is inside.
    hold_drain: bool,
    draining: bool,
    tx: Sender<DeviceEvent>,
    rx: Option<Receiver<DeviceEvent>>,
}

#[derive(Debug, Clone, Copy)]
enum SinkErrorKind {
    Busy,
    Unsupported,
    Invalidated,
    Io,
}

impl SinkErrorKind {
    fn make(self) -> SinkError {
        match self {
            SinkErrorKind::Busy => SinkError::Busy,
            SinkErrorKind::Unsupported => SinkError::Unsupported,
            SinkErrorKind::Invalidated => SinkError::Invalidated,
            SinkErrorKind::Io => SinkError::Io(std::io::Error::other("injected write failure")),
        }
    }

    fn of(e: &SinkError) -> SinkErrorKind {
        match e {
            SinkError::Busy => SinkErrorKind::Busy,
            SinkError::Unsupported => SinkErrorKind::Unsupported,
            SinkError::Invalidated => SinkErrorKind::Invalidated,
            SinkError::Io(_) => SinkErrorKind::Io,
        }
    }
}

/// A sink with no hardware, for deterministic tests. Clones share one device: give one to the player and keep one to
/// inject faults and read back what was heard.
///
/// By default the device plays everything as it is written with no latency. [`FakeSink::manual_clock`] makes it play only
/// when the test says so, which is how position accounting is tested against a known number of frames heard.
#[derive(Clone)]
pub struct FakeSink {
    s: Arc<(Mutex<State>, Condvar)>,
}

impl Default for FakeSink {
    fn default() -> Self {
        FakeSink::new()
    }
}

impl FakeSink {
    pub fn new() -> FakeSink {
        let (tx, rx) = channel();
        FakeSink {
            s: Arc::new((
                Mutex::new(State {
                    fail_open: Vec::new(),
                    fail_write_after: None,
                    accept_limit: None,
                    rates: None,
                    force_channels: None,
                    backend: "fake, integer, native rate",
                    exclusive: true,
                    manual_capacity: None,
                    auto_delay: 0,
                    calls: Vec::new(),
                    opened: None,
                    channels: 0,
                    paused: false,
                    queued: Default::default(),
                    heard: Vec::new(),
                    frames_accepted: 0,
                    closed_once: false,
                    hold_drain: false,
                    draining: false,
                    tx,
                    rx: Some(rx),
                }),
                Condvar::new(),
            )),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.s.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ── configuration ────────────────────────────────────────────────────────────────────────

    /// The device plays only on [`advance`](FakeSink::advance) and a write blocks while `capacity_frames` are queued.
    pub fn manual_clock(self, capacity_frames: u64) -> Self {
        self.lock().manual_capacity = Some(capacity_frames);
        self
    }

    /// Automatic mode with this many frames of latency (what `delay_frames` reports).
    pub fn with_latency(self, frames: u64) -> Self {
        self.lock().auto_delay = frames;
        self
    }

    /// Writes accept at most this many frames at a time (short writes).
    pub fn with_accept_limit(self, frames: usize) -> Self {
        self.lock().accept_limit = Some(frames);
        self
    }

    /// Only these rates open; any other is `Unsupported`.
    pub fn with_rates(self, rates: &[u32]) -> Self {
        self.lock().rates = Some(rates.to_vec());
        self
    }

    /// The device has this many channels whatever was asked (a stereo-only DAC given mono): `open` reports it.
    pub fn with_channels(self, channels: u16) -> Self {
        self.lock().force_channels = Some(channels);
        self
    }

    pub fn with_backend(self, backend: &'static str) -> Self {
        self.lock().backend = backend;
        self
    }

    /// The next `open` fails with this; several queue up and are used in order.
    pub fn fail_next_open(&self, e: SinkError) {
        self.lock().fail_open.push(e);
    }

    /// Once `frames` frames have been accepted in total, every write fails with `e`'s kind.
    pub fn fail_writes_after(&self, frames: u64, e: SinkError) {
        self.lock().fail_write_after = Some((frames, SinkErrorKind::of(&e)));
    }

    /// Delivers a device event to whoever holds the receiver.
    pub fn inject_event(&self, ev: DeviceEvent) {
        let _ = self.lock().tx.send(ev);
    }

    // ── the device clock ─────────────────────────────────────────────────────────────────────

    /// Plays up to `frames` queued frames (manual mode); returns how many were played. Does nothing while paused.
    pub fn advance(&self, frames: u64) -> u64 {
        let mut g = self.lock();
        let n = Self::play(&mut g, frames);
        self.s.1.notify_all();
        n
    }

    /// Plays everything queued.
    pub fn advance_all(&self) -> u64 {
        self.advance(u64::MAX)
    }

    fn play(g: &mut State, frames: u64) -> u64 {
        if g.paused || g.channels == 0 {
            return 0;
        }
        let want = frames.saturating_mul(g.channels as u64).min(g.queued.len() as u64) as usize;
        let drained: Vec<i32> = g.queued.drain(..want).collect();
        g.heard.extend(drained);
        (want / g.channels) as u64
    }

    // ── inspection ───────────────────────────────────────────────────────────────────────────

    /// Makes `drain` block until [`release_drain`](FakeSink::release_drain): a device still playing out its last frames.
    pub fn hold_drain(&self) {
        self.lock().hold_drain = true;
    }

    pub fn release_drain(&self) {
        self.lock().hold_drain = false;
        self.s.1.notify_all();
    }

    /// Whether the sink thread is inside `drain` now.
    pub fn is_draining(&self) -> bool {
        self.lock().draining
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    /// The calls other than `Write`, which are too many to read.
    pub fn control_calls(&self) -> Vec<Call> {
        self.lock()
            .calls
            .iter()
            .filter(|c| !matches!(c, Call::Write(_)))
            .cloned()
            .collect()
    }

    /// Everything that reached the speaker.
    pub fn heard(&self) -> Vec<i32> {
        self.lock().heard.clone()
    }

    pub fn heard_frames(&self) -> u64 {
        let g = self.lock();
        g.heard.len().checked_div(g.channels).unwrap_or(0) as u64
    }

    pub fn queued_frames(&self) -> u64 {
        let g = self.lock();
        g.queued.len().checked_div(g.channels).unwrap_or(0) as u64
    }

    pub fn frames_accepted(&self) -> u64 {
        self.lock().frames_accepted
    }

    pub fn is_open(&self) -> bool {
        self.lock().opened.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.lock().paused
    }

    /// The formats it was opened with, in order.
    pub fn opens(&self) -> Vec<StreamFormat> {
        self.lock()
            .calls
            .iter()
            .filter_map(|c| if let Call::Open(f) = c { Some(*f) } else { None })
            .collect()
    }

    /// Blocks (up to `timeout`) until `pred` holds of the sink's inspection state; for tests that wait on another thread.
    pub fn wait_until(&self, timeout: std::time::Duration, pred: impl Fn(&FakeSink) -> bool) -> bool {
        let end = std::time::Instant::now() + timeout;
        loop {
            if pred(self) {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

impl AudioOutputSink for FakeSink {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        let mut g = self.lock();
        g.calls.push(Call::Open(want));
        if !g.fail_open.is_empty() {
            return Err(g.fail_open.remove(0));
        }
        if g.opened.is_some() {
            return Err(SinkError::Busy);
        }
        if let Some(r) = &g.rates
            && !r.contains(&want.rate)
        {
            return Err(SinkError::Unsupported);
        }
        let channels = g.force_channels.unwrap_or(want.channels);
        g.opened = Some(want);
        g.channels = usize::from(channels);
        g.paused = false;
        Ok(Negotiated {
            rate: want.rate,
            channels,
            container: want.container,
            valid_bits: want.bits,
            exclusive: g.exclusive,
            backend: g.backend,
            device: "fake".into(),
        })
    }

    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        let (m, cv) = &*self.s;
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        if g.opened.is_none() {
            return Err(SinkError::Invalidated);
        }
        let ch = g.channels;
        if ch == 0 || !frames.len().is_multiple_of(ch) {
            return Err(SinkError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "a write must hold whole frames",
            )));
        }
        if let Some((after, kind)) = g.fail_write_after
            && g.frames_accepted >= after
        {
            return Err(kind.make());
        }
        let offered = frames.len() / ch;
        if offered == 0 {
            return Ok(0);
        }
        // Block for space in manual mode: the device is the clock.
        // Like a device's write, the wait ends: the caller gets 0 back and can look at what it has been asked to do (a
        // pause, say) before it offers the frames again.
        if let Some(cap) = g.manual_capacity {
            g = cv
                .wait_timeout_while(g, std::time::Duration::from_millis(200), |s| {
                    s.opened.is_some() && (s.queued.len() / ch) as u64 >= cap
                })
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if g.opened.is_none() {
                return Err(SinkError::Invalidated);
            }
            if (g.queued.len() / ch) as u64 >= cap {
                return Ok(0);
            }
        }
        let mut n = offered;
        if let Some(l) = g.accept_limit {
            n = n.min(l.max(1));
        }
        if let Some(cap) = g.manual_capacity {
            let room = cap - (g.queued.len() / ch) as u64;
            n = n.min(room as usize);
        }
        g.queued.extend(&frames[..n * ch]);
        g.frames_accepted += n as u64;
        g.calls.push(Call::Write(n));
        if g.manual_capacity.is_none() {
            // plays as written, keeping `auto_delay` frames in flight
            let queued = (g.queued.len() / ch) as u64;
            let play = queued.saturating_sub(g.auto_delay);
            Self::play(&mut g, play);
        }
        Ok(n)
    }

    fn delay_frames(&self) -> u64 {
        self.queued_frames()
    }

    fn pause(&mut self) {
        let mut g = self.lock();
        g.calls.push(Call::Pause);
        g.paused = true;
    }

    fn resume(&mut self) {
        let mut g = self.lock();
        g.calls.push(Call::Resume);
        g.paused = false;
        if g.manual_capacity.is_none() && g.channels > 0 {
            let ch = g.channels;
            let queued = (g.queued.len() / ch) as u64;
            let play = queued.saturating_sub(g.auto_delay);
            Self::play(&mut g, play);
        }
    }

    fn flush(&mut self) {
        let mut g = self.lock();
        g.calls.push(Call::Flush);
        g.queued.clear();
        self.s.1.notify_all();
    }

    fn drain(&mut self) {
        let mut g = self.lock();
        g.calls.push(Call::Drain);
        g.draining = true;
        self.s.1.notify_all();
        while g.hold_drain {
            g = self.s.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        g.draining = false;
        let was = g.paused;
        g.paused = false;
        Self::play(&mut g, u64::MAX);
        g.paused = was;
        self.s.1.notify_all();
    }

    fn close(&mut self) {
        let mut g = self.lock();
        g.calls.push(Call::Close);
        g.opened = None;
        g.closed_once = true;
        g.queued.clear();
        g.paused = false;
        self.s.1.notify_all();
    }

    fn events(&mut self) -> Option<Receiver<DeviceEvent>> {
        self.lock().rx.take()
    }
}

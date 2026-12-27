//! `WasapiSink`: exclusive, event-driven WASAPI output (Windows only).
//!
//! Exclusive event mode asks for exactly one buffer of audio at every event, so `write` collects samples until it has a
//! whole period and hands the device whole periods only; the remainder waits for the next call (`drain` pads it with silence).
//! `pause` releases the device and `resume` opens it again, because an open exclusive stream silences every other application
//! (spec 7.2.1).

use std::sync::mpsc::{Receiver, Sender, channel};

use bad_apple_sink::{AudioOutputSink, DeviceEvent, Negotiated, SinkError, StreamFormat, pack_samples};
use wasapi::{
    AudioClient, AudioClock, AudioRenderClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode,
    WasapiError, WaveFormat, make_simple_channelmask,
};

use crate::errors::{Outcome, map_hresult};
use crate::formats::{BACKEND, Candidate, PERIOD_HNS, candidates, frames_in_period, period_for_frames};

/// How long to wait for the device to ask for more before giving up on it.
const EVENT_TIMEOUT_MS: u32 = 2000;

#[derive(Debug, Clone, Default)]
pub struct WasapiConfig {
    /// An endpoint id (`list_devices`); `None` is the default render device.
    pub device_id: Option<String>,
    /// Shared mode, for lossy audio (AAC, radio, video sound): the system mixer converts whatever rate and channel layout
    /// the stream has, so it plays on every device and leaves other applications' sound alone. Lossless uses exclusive mode.
    pub shared: bool,
}

/// The active render endpoints: (id, friendly name).
pub fn list_devices() -> Result<Vec<(String, String)>, String> {
    let _ = wasapi::initialize_mta();
    let e = DeviceEnumerator::new().map_err(|e| e.to_string())?;
    let coll = e.get_device_collection(Direction::Render).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for d in &coll {
        let d = d.map_err(|e| e.to_string())?;
        out.push((
            d.get_id().map_err(|e| e.to_string())?,
            d.get_friendlyname().map_err(|e| e.to_string())?,
        ));
    }
    Ok(out)
}

/// An initialised exclusive stream.
struct Session {
    client: AudioClient,
    render: AudioRenderClient,
    event: Handle,
    clock: Option<AudioClock>,
    cand: Candidate,
    rate: u32,
    channels: usize,
    /// Frames in one device buffer (= one period in exclusive event mode).
    buffer_frames: usize,
    started: bool,
    /// Frames handed to the device since it was started.
    submitted: u64,
    /// Shared mode: the device takes whatever space is free, not whole periods.
    shared: bool,
}

impl Session {
    fn bytes_per_frame(&self) -> usize {
        self.cand.container.bytes() * self.channels
    }

    fn period_bytes(&self) -> usize {
        self.buffer_frames * self.bytes_per_frame()
    }
}

/// Keeps the newest `cap` bytes of what the device was given.
fn remember(sent: &mut std::collections::VecDeque<u8>, chunk: &[u8], cap: usize) {
    sent.extend(chunk);
    let extra = sent.len().saturating_sub(cap);
    sent.drain(..extra);
}

/// Everything that touches WASAPI. COM objects cannot move between threads, so one of these lives on a thread of its own
/// ([`WasapiSink`] talks to it) which also keeps COM and the real-time thread class on one stable thread.
struct Engine {
    cfg: WasapiConfig,
    want: Option<StreamFormat>,
    negotiated: Option<Negotiated>,
    session: Option<Session>,
    /// Packed samples waiting for a whole period.
    pending: Vec<u8>,
    /// The last bytes handed to the device, so that what it had not played when it is released can be played again.
    sent: std::collections::VecDeque<u8>,
    paused: bool,
    events_tx: Sender<DeviceEvent>,
    /// The thread's multimedia-class registration ("Pro Audio"), undone on close.
    mmcss: Option<windows::Win32::Foundation::HANDLE>,
}

impl Engine {
    fn new(cfg: WasapiConfig, events_tx: Sender<DeviceEvent>) -> Engine {
        Engine {
            cfg,
            want: None,
            negotiated: None,
            session: None,
            pending: Vec::new(),
            sent: std::collections::VecDeque::new(),
            paused: false,
            events_tx,
            mmcss: None,
        }
    }

    /// `AvSetMmThreadCharacteristics("Pro Audio")` on the calling thread, once: the thread that feeds the device is scheduled
    /// as a real-time audio thread.
    fn raise_priority(&mut self) {
        if self.mmcss.is_some() {
            return;
        }
        let mut index = 0u32;
        // SAFETY: the task name is a NUL-terminated wide string literal and `index` an out value that lives through the call.
        let h = unsafe {
            windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut index)
        };
        self.mmcss = h.ok();
    }

    fn lower_priority(&mut self) {
        if let Some(h) = self.mmcss.take() {
            // SAFETY: `h` came from `AvSetMmThreadCharacteristicsW` on this thread and is released once.
            let _ = unsafe { windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(h) };
        }
    }

    fn map_error(&self, e: WasapiError) -> SinkError {
        match e {
            WasapiError::UnsupportedFormat => SinkError::Unsupported,
            WasapiError::EventTimeout => SinkError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "the audio device stopped asking for data",
            )),
            WasapiError::Windows(w) => match map_hresult(w.code().0) {
                Outcome::Fail(f) => f,
                // A write cannot be realigned: the format is not for this device.
                Outcome::Realign => SinkError::Unsupported,
            },
            other => SinkError::Io(std::io::Error::other(other.to_string())),
        }
    }

    fn open_session(&self, want: StreamFormat) -> Result<(Session, Negotiated), SinkError> {
        let _ = wasapi::initialize_mta(); // COM for this thread; "already initialised" is fine
        let enumerator = DeviceEnumerator::new().map_err(|e| self.map_error(e))?;
        let device = match &self.cfg.device_id {
            Some(id) => enumerator.get_device(id),
            None => enumerator.get_default_device(Direction::Render),
        }
        .map_err(|e| self.map_error(e))?;
        let name = device.get_friendlyname().unwrap_or_default();
        if self.cfg.shared {
            return self.open_shared(&device, want, name);
        }
        let mask = make_simple_channelmask(usize::from(want.channels));
        let mut last = SinkError::Unsupported;
        for cand in candidates(want.bits) {
            let fmt = WaveFormat::new(
                usize::from(cand.store_bits),
                usize::from(cand.valid_bits),
                SampleType::Int,
                want.rate as usize,
                usize::from(want.channels),
                Some(mask),
            );
            let mut client = device.get_iaudioclient().map_err(|e| self.map_error(e))?;
            // Checked in exclusive mode, never in shared: a device that cannot do this format is a refusal, not a mix.
            let accepted = match client.is_supported_exclusive_with_quirks(&fmt) {
                Ok(f) => f,
                Err(_) => {
                    last = SinkError::Unsupported;
                    continue;
                }
            };
            let period = client
                .calculate_aligned_period_near(PERIOD_HNS, Some(128), &accepted)
                .map_err(|e| self.map_error(e))?;
            let mode = StreamMode::EventsExclusive { period_hns: period };
            let init = client.initialize_client(&accepted, Direction::Render, mode, None);
            let client = match init {
                Ok(()) => client,
                Err(WasapiError::Windows(w)) if matches!(map_hresult(w.code().0), Outcome::Realign) => {
                    // The device said which buffer size it can do: ask again, once, for a period that makes exactly that.
                    let frames = client.get_buffer_size().map_err(|e| self.map_error(e))?;
                    let mut again = device.get_iaudioclient().map_err(|e| self.map_error(e))?;
                    let mode = StreamMode::EventsExclusive {
                        period_hns: period_for_frames(frames, want.rate),
                    };
                    // A refusal here is this format's, not the device's: the next candidate format still gets its turn.
                    if again
                        .initialize_client(&accepted, Direction::Render, mode, None)
                        .is_err()
                    {
                        last = SinkError::Unsupported;
                        continue;
                    }
                    again
                }
                Err(e) => {
                    last = self.map_error(e);
                    if matches!(last, SinkError::Unsupported) {
                        continue;
                    }
                    return Err(last);
                }
            };
            let event = client.set_get_eventhandle().map_err(|e| self.map_error(e))?;
            let render = client.get_audiorenderclient().map_err(|e| self.map_error(e))?;
            let buffer_frames = client.get_buffer_size().map_err(|e| self.map_error(e))? as usize;
            let clock = client.get_audioclock().ok();
            let negotiated = Negotiated {
                rate: accepted.get_samplespersec(),
                channels: accepted.get_nchannels(),
                container: cand.container,
                valid_bits: accepted.get_validbitspersample() as u8,
                exclusive: true,
                backend: BACKEND,
                device: name,
            };
            // What the device accepted is what was asked for, or it is refused.
            if negotiated.rate != want.rate || negotiated.channels != want.channels {
                return Err(SinkError::Unsupported);
            }
            debug_assert!(buffer_frames as u64 >= frames_in_period(PERIOD_HNS / 4, want.rate));
            return Ok((
                Session {
                    client,
                    render,
                    event,
                    clock,
                    cand,
                    rate: want.rate,
                    channels: usize::from(want.channels),
                    buffer_frames,
                    started: false,
                    submitted: 0,
                    shared: false,
                },
                negotiated,
            ));
        }
        Err(last)
    }

    /// Shared mode with the mixer converting rate and channels (`AUTOCONVERTPCM`): the stream plays as it is.
    fn open_shared(
        &self,
        device: &wasapi::Device,
        want: StreamFormat,
        name: String,
    ) -> Result<(Session, Negotiated), SinkError> {
        let mask = make_simple_channelmask(usize::from(want.channels));
        let cand = candidates(want.bits).into_iter().next().ok_or(SinkError::Unsupported)?;
        let fmt = WaveFormat::new(
            usize::from(cand.store_bits),
            usize::from(cand.valid_bits),
            SampleType::Int,
            want.rate as usize,
            usize::from(want.channels),
            Some(mask),
        );
        let mut client = device.get_iaudioclient().map_err(|e| self.map_error(e))?;
        let mode = StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 2_000_000,
        };
        client
            .initialize_client(&fmt, Direction::Render, mode, None)
            .map_err(|e| self.map_error(e))?;
        let event = client.set_get_eventhandle().map_err(|e| self.map_error(e))?;
        let render = client.get_audiorenderclient().map_err(|e| self.map_error(e))?;
        let buffer_frames = client.get_buffer_size().map_err(|e| self.map_error(e))? as usize;
        let clock = client.get_audioclock().ok();
        let negotiated = Negotiated {
            rate: want.rate,
            channels: want.channels,
            container: cand.container,
            valid_bits: cand.valid_bits,
            exclusive: false,
            backend: "shared, system mixer",
            device: name,
        };
        Ok((
            Session {
                client,
                render,
                event,
                clock,
                cand,
                rate: want.rate,
                channels: usize::from(want.channels),
                buffer_frames,
                started: false,
                submitted: 0,
                shared: true,
            },
            negotiated,
        ))
    }

    /// Shared mode: hands the device as much of `pending` as it has room for, waiting for room until all of it is in.
    fn pump_shared(&mut self) -> Result<(), SinkError> {
        loop {
            let Some(s) = self.session.as_mut() else { return Ok(()) };
            let bpf = s.bytes_per_frame().max(1);
            let frames = self.pending.len() / bpf;
            if frames == 0 {
                return Ok(());
            }
            let free = match s.client.get_available_space_in_frames() {
                Ok(f) => f as usize,
                Err(e) => return Err(self.fail(e)),
            };
            let s = self.session.as_mut().expect("checked");
            if free == 0 {
                if let Err(e) = s.event.wait_for_event(EVENT_TIMEOUT_MS) {
                    return Err(self.fail(e));
                }
                continue;
            }
            let n = frames.min(free);
            let chunk: Vec<u8> = self.pending.drain(..n * bpf).collect();
            if let Err(e) = s.render.write_to_device(&chunk, None) {
                return Err(self.fail(e));
            }
            remember(&mut self.sent, &chunk, 2 * s.period_bytes());
            s.submitted += n as u64;
            if !s.started {
                if let Err(e) = s.client.start_stream() {
                    return Err(self.fail(e));
                }
                s.started = true;
            }
        }
    }

    /// Hands every whole period in `pending` to the device, waiting for its event before each one once it runs.
    fn pump(&mut self) -> Result<(), SinkError> {
        if self.session.as_ref().is_some_and(|s| s.shared) {
            return self.pump_shared();
        }
        loop {
            let Some(s) = self.session.as_mut() else { return Ok(()) };
            let need = s.period_bytes();
            if need == 0 || self.pending.len() < need {
                return Ok(());
            }
            if s.started
                && let Err(e) = s.event.wait_for_event(EVENT_TIMEOUT_MS)
            {
                return Err(self.fail(e));
            }
            let s = self.session.as_mut().expect("checked");
            let chunk: Vec<u8> = self.pending.drain(..need).collect();
            if let Err(e) = s.render.write_to_device(&chunk, None) {
                return Err(self.fail(e));
            }
            remember(&mut self.sent, &chunk, 2 * need);
            s.submitted += s.buffer_frames as u64;
            if !s.started {
                // The first period is in: now the clock may run.
                if let Err(e) = s.client.start_stream() {
                    return Err(self.fail(e));
                }
                s.started = true;
            }
        }
    }

    /// An error from the device: mapped, and a vanished device is also announced on the event channel.
    fn fail(&self, e: WasapiError) -> SinkError {
        let mapped = self.map_error(e);
        if matches!(mapped, SinkError::Invalidated) {
            let _ = self.events_tx.send(DeviceEvent::Invalidated);
        }
        mapped
    }

    fn release_device(&mut self) {
        if let Some(s) = self.session.take() {
            let _ = s.client.stop_stream();
        }
    }
}

impl Engine {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        self.close();
        self.raise_priority();
        let (session, negotiated) = self.open_session(want)?;
        self.session = Some(session);
        self.want = Some(want);
        self.negotiated = Some(negotiated.clone());
        self.paused = false;
        Ok(negotiated)
    }

    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        let Some(cand) = self.session.as_ref().map(|s| s.cand).or_else(|| {
            // While paused the device is released: samples still queue (up to one period) so nothing is lost on resume.
            self.negotiated.as_ref().and_then(|n| {
                candidates(n.valid_bits)
                    .into_iter()
                    .find(|c| c.container == n.container)
            })
        }) else {
            return Err(SinkError::Invalidated);
        };
        let channels = self.negotiated.as_ref().map_or(1, |n| usize::from(n.channels)).max(1);
        let whole = frames.len() / channels * channels;
        let mut bytes = Vec::new();
        pack_samples(cand.container, &frames[..whole], &mut bytes);
        self.pending.extend_from_slice(&bytes);
        if !self.paused {
            self.pump()?;
        }
        Ok(whole / channels)
    }

    fn delay_frames(&self) -> u64 {
        let queued = self.pending.len() as u64
            / self
                .session
                .as_ref()
                .map(|s| s.bytes_per_frame() as u64)
                .or_else(|| {
                    self.negotiated
                        .as_ref()
                        .map(|n| (n.container.bytes() * usize::from(n.channels)) as u64)
                })
                .unwrap_or(1)
                .max(1);
        let Some(s) = self.session.as_ref() else { return queued };
        let played = s
            .clock
            .as_ref()
            .and_then(|c| Some((c.get_position().ok()?.0, c.get_frequency().ok()?)))
            .filter(|(_, f)| *f > 0)
            .map_or(0, |(pos, freq)| {
                (u128::from(pos) * u128::from(s.rate) / u128::from(freq)) as u64
            });
        s.submitted.saturating_sub(played) + queued
    }

    fn pause(&mut self) {
        if self.paused || self.session.is_none() {
            return;
        }
        // Microsoft's own advice for exclusive mode, and decision D5: hold the device only while sound is playing.
        // Without a clock there is no knowing how much was played, and nothing is played twice.
        let clocked = self.session.as_ref().is_some_and(|s| s.clock.is_some());
        let bpf = self.session.as_ref().map_or(1, |s| s.bytes_per_frame().max(1));
        let unplayed = (self.delay_frames() as usize).saturating_sub(self.pending.len() / bpf) * bpf;
        self.paused = true;
        self.release_device();
        if clocked {
            let from = self.sent.len().saturating_sub(unplayed);
            self.pending.splice(..0, self.sent.drain(from..));
        }
        self.sent.clear();
    }

    fn resume(&mut self) {
        if !self.paused {
            return;
        }
        self.paused = false;
        let Some(want) = self.want else { return };
        match self.open_session(want) {
            Ok((s, n)) => {
                self.session = Some(s);
                self.negotiated = Some(n);
                if let Err(e) = self.pump() {
                    let _ = self.events_tx.send(match e {
                        SinkError::Invalidated => DeviceEvent::Invalidated,
                        _ => DeviceEvent::Busy,
                    });
                }
            }
            // Another application took the device while it was released: the player finds out through the event, and the
            // next write reports it.
            Err(SinkError::Busy) => {
                let _ = self.events_tx.send(DeviceEvent::Busy);
            }
            Err(SinkError::Invalidated) => {
                let _ = self.events_tx.send(DeviceEvent::Invalidated);
            }
            Err(_) => {
                let _ = self.events_tx.send(DeviceEvent::FormatLost);
            }
        }
    }

    fn flush(&mut self) {
        self.pending.clear();
        self.sent.clear();
        if let Some(s) = self.session.as_mut() {
            let _ = s.client.stop_stream();
            let _ = s.client.reset_stream();
            s.started = false;
            s.submitted = 0;
        }
    }

    fn drain(&mut self) {
        if self.session.as_ref().is_some_and(|s| s.shared) {
            let _ = self.pump_shared();
            // Everything is in the device buffer: wait for it to play out.
            if let Some(s) = self.session.as_ref() {
                for _ in 0..300 {
                    if s.client.get_current_padding().unwrap_or(0) == 0 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                let _ = s.client.stop_stream();
            }
            return;
        }
        if let Some(s) = self.session.as_ref() {
            // Pad the last partial period with silence so it is played out whole.
            let need = s.period_bytes();
            if need > 0 && !self.pending.is_empty() {
                let rem = self.pending.len() % need;
                if rem != 0 {
                    self.pending.resize(self.pending.len() + (need - rem), 0);
                }
            }
        }
        let _ = self.pump();
        if let Some(s) = self.session.as_ref() {
            // The device plays out the period it holds: one more event, then it is empty.
            let _ = s.event.wait_for_event(EVENT_TIMEOUT_MS);
            let _ = s.client.stop_stream();
        }
    }

    fn close(&mut self) {
        self.release_device();
        self.sent.clear();
        self.pending.clear();
        self.paused = false;
        self.lower_priority();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.close();
    }
}

enum Cmd {
    Open(StreamFormat, Sender<Result<Negotiated, SinkError>>),
    Write(Vec<i32>, Sender<Result<usize, SinkError>>),
    Delay(Sender<u64>),
    Pause(Sender<()>),
    Resume(Sender<()>),
    Flush(Sender<()>),
    Drain(Sender<()>),
    Close(Sender<()>),
}

/// The WASAPI output as the player sees it: a handle on the thread that owns the device.
pub struct WasapiSink {
    tx: Sender<Cmd>,
    events_rx: Option<Receiver<DeviceEvent>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl WasapiSink {
    pub fn new(cfg: WasapiConfig) -> WasapiSink {
        let (tx, rx) = channel::<Cmd>();
        let (events_tx, events_rx) = channel();
        let worker = std::thread::Builder::new()
            .name("wasapi-sink".into())
            .spawn(move || {
                let mut e = Engine::new(cfg, events_tx);
                e.raise_priority();
                for cmd in rx {
                    match cmd {
                        Cmd::Open(w, r) => drop(r.send(e.open(w))),
                        Cmd::Write(f, r) => drop(r.send(e.write(&f))),
                        Cmd::Delay(r) => drop(r.send(e.delay_frames())),
                        Cmd::Pause(r) => drop({
                            e.pause();
                            r.send(())
                        }),
                        Cmd::Resume(r) => drop({
                            e.resume();
                            r.send(())
                        }),
                        Cmd::Flush(r) => drop({
                            e.flush();
                            r.send(())
                        }),
                        Cmd::Drain(r) => drop({
                            e.drain();
                            r.send(())
                        }),
                        Cmd::Close(r) => drop({
                            e.close();
                            r.send(())
                        }),
                    }
                }
                // The channel closed: `e` drops here, releasing the device and the thread class on the thread that set them.
            })
            .ok();
        WasapiSink {
            tx,
            events_rx: Some(events_rx),
            worker,
        }
    }

    /// Sends a command and waits for its answer; `None` when the worker is gone.
    fn call<T>(&self, make: impl FnOnce(Sender<T>) -> Cmd) -> Option<T> {
        let (rtx, rrx) = channel();
        self.tx.send(make(rtx)).ok()?;
        rrx.recv().ok()
    }
}

impl AudioOutputSink for WasapiSink {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        self.call(|r| Cmd::Open(want, r)).unwrap_or(Err(SinkError::Invalidated))
    }

    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        self.call(|r| Cmd::Write(frames.to_vec(), r))
            .unwrap_or(Err(SinkError::Invalidated))
    }

    fn delay_frames(&self) -> u64 {
        self.call(Cmd::Delay).unwrap_or(0)
    }

    fn pause(&mut self) {
        let _ = self.call(Cmd::Pause);
    }

    fn resume(&mut self) {
        let _ = self.call(Cmd::Resume);
    }

    fn flush(&mut self) {
        let _ = self.call(Cmd::Flush);
    }

    fn drain(&mut self) {
        let _ = self.call(Cmd::Drain);
    }

    fn close(&mut self) {
        let _ = self.call(Cmd::Close);
    }

    fn events(&mut self) -> Option<Receiver<DeviceEvent>> {
        self.events_rx.take()
    }
}

impl Drop for WasapiSink {
    fn drop(&mut self) {
        // Closing the channel ends the worker; wait for it so the device is free when this returns.
        let (dead_tx, _) = channel();
        self.tx = dead_tx;
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bad_apple_sink::Container;

    fn want() -> StreamFormat {
        StreamFormat {
            rate: 44_100,
            channels: 2,
            bits: 24,
            container: Container::I24In32,
        }
    }

    /// Listing never panics, with or without an audio device.
    #[test]
    fn listing_devices_answers_even_with_no_sound_card() {
        match list_devices() {
            Ok(v) => eprintln!("{} render endpoints", v.len()),
            Err(e) => eprintln!("no endpoints: {e}"),
        }
    }

    /// Opening either works or says why; nothing here needs a device to be present, and dropping joins the worker thread.
    #[test]
    fn opening_the_default_device_is_a_result_not_a_crash_and_the_worker_ends_with_the_sink() {
        let mut s = WasapiSink::new(WasapiConfig::default());
        let events = s.events();
        assert!(
            events.is_some() && s.events().is_none(),
            "the receiver is handed out once"
        );
        match s.open(want()) {
            Ok(n) => {
                eprintln!("negotiated {n:?}");
                assert_eq!((n.rate, n.channels, n.exclusive, n.backend), (44_100, 2, true, BACKEND));
                // A silent period out and back through the whole sequence.
                let silence = vec![0i32; 44_100 / 5 * 2];
                s.write(&silence).expect("write");
                s.pause();
                s.resume();
                s.flush();
                s.drain();
            }
            Err(e) => eprintln!("no device: {e}"),
        }
        s.close();
        drop(s); // joins the worker
    }

    #[test]
    fn a_missing_endpoint_id_is_an_error() {
        let mut s = WasapiSink::new(WasapiConfig {
            device_id: Some("{0.0.0.00000000}.{00000000-0000-0000-0000-000000000000}".into()),
            shared: false,
        });
        assert!(s.open(want()).is_err());
    }
}

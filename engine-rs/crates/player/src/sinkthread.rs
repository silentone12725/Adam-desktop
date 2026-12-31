//! The sink thread: the only code that touches the device. It pops the ring, applies volume, writes, and carries out the
//! pause, flush, format-change and drain steps of the state machine.

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use bad_apple_sink::{AudioOutputSink, DeviceEvent, Negotiated, SinkError, StreamFormat, VolumeCurve};

use crate::core::{Item, Shared, SinkCmd, Span};
use crate::state::{PlayerError, PlayerEvent, PlayerState};

/// What the sink thread keeps to apply the equalizer and the track gain.
struct DspState {
    ver: u64,
    cfg: crate::dsp::DspConfig,
    /// Built for the format being written; `None` until the first block and after a format change.
    proc: Option<crate::dsp::Processor>,
    gain: f64,
}

impl DspState {
    fn new() -> DspState {
        DspState {
            ver: 0,
            cfg: crate::dsp::DspConfig::default(),
            proc: None,
            gain: 1.0,
        }
    }

    /// Clears the filters' memory (a seek, a flush, a new device stream).
    fn reset(&mut self) {
        if let Some(p) = &mut self.proc {
            p.reset();
        }
    }
}

struct Open {
    fmt: StreamFormat,
    /// The device has two channels and the track one: write each sample twice.
    dup: bool,
}

enum Act {
    Exit,
    Cmd(SinkCmd),
    Pause(bool),
    Item(Item),
    Idle,
}

pub(crate) fn run(sh: Arc<Shared>, mut sink: Box<dyn AudioOutputSink>, period_frames: usize) {
    let mut events: Option<Receiver<DeviceEvent>> = sink.events();
    let mut open: Option<Open> = None;
    let mut sink_paused = false;
    let mut scratch: Vec<i32> = Vec::new();
    let mut dsp = DspState::new();
    loop {
        if let Some(rx) = &events {
            while let Ok(ev) = rx.try_recv() {
                let reason = match ev {
                    DeviceEvent::Invalidated => "the audio device went away",
                    DeviceEvent::FormatLost => "the audio device lost its format",
                    DeviceEvent::Busy => "the audio device was taken by another client",
                };
                if open.is_some() {
                    sh.lock().fail(reason.into());
                    sh.cv.notify_all();
                }
            }
        }
        let act = {
            let mut g = sh.lock();
            let mut waited = false;
            loop {
                if g.shutdown {
                    break Act::Exit;
                }
                if let Some(c) = g.sink_cmds.pop_front() {
                    break Act::Cmd(c);
                }
                let live = matches!(g.state, PlayerState::Playing | PlayerState::Paused);
                if open.is_some() && live && g.want_paused != sink_paused {
                    break Act::Pause(g.want_paused);
                }
                if open.is_some()
                    && matches!(g.state, PlayerState::Playing)
                    && !sink_paused
                    && let Some(it) = g.pop()
                {
                    sh.cv.notify_all(); // the decoder may have room now
                    break Act::Item(it);
                }
                if waited {
                    break Act::Idle;
                }
                // Only a playing device's delay moves. Commands wake the thread by themselves; a paused device is still
                // looked at for events, a closed one hardly at all.
                let idle = match (open.is_some(), sink_paused) {
                    (false, _) => 500,
                    (true, true) => 100,
                    (true, false) => 5,
                };
                g = sh.wait_timeout(g, Duration::from_millis(idle));
                waited = true;
            }
        };
        match act {
            Act::Exit => {
                if open.is_some() {
                    sink.close();
                }
                return;
            }
            Act::Idle => {
                if open.is_some() {
                    let d = sink.delay_frames();
                    let mut g = sh.lock();
                    if !matches!(g.state, PlayerState::Failed(_)) {
                        g.delay = d;
                    }
                }
            }
            Act::Pause(want) => {
                if want {
                    sink.pause();
                } else {
                    sink.resume();
                }
                sink_paused = want;
                let mut g = sh.lock();
                if matches!(g.state, PlayerState::Playing | PlayerState::Paused) {
                    g.set_state(if want {
                        PlayerState::Paused
                    } else {
                        PlayerState::Playing
                    });
                }
                sh.cv.notify_all();
            }
            Act::Cmd(SinkCmd::Open { epoch, fmt }) => {
                dsp.reset();
                dsp.proc = None;
                let result = if open.as_ref().is_some_and(|o| o.fmt == fmt) {
                    sink.flush();
                    Ok(None)
                } else {
                    if open.is_some() {
                        sink.close();
                        open = None;
                        sink_paused = false;
                    }
                    open_device(&mut sink, fmt).map(Some)
                };
                let mut g = sh.lock();
                match result {
                    Ok(neg) => {
                        let dup = match &neg {
                            Some((_, d)) => *d,
                            None => open.as_ref().is_some_and(|o| o.dup),
                        };
                        if let Some((n, _)) = neg {
                            g.negotiated = Some(n);
                        }
                        open = Some(Open { fmt, dup });
                        if g.epoch == epoch {
                            g.delay = 0;
                            g.mono_duplicated = dup;
                            g.rate = fmt.rate;
                            g.cap_samples =
                                (fmt.rate as usize * usize::from(fmt.channels) * g.ring_ms as usize / 1000).max(1);
                            let st = if g.want_paused {
                                PlayerState::Paused
                            } else {
                                PlayerState::Playing
                            };
                            g.set_state(st);
                            g.open_result = Some(Ok(g.negotiated.clone().expect("negotiated is set once open")));
                        }
                    }
                    Err(e) => {
                        if g.epoch == epoch {
                            let reason = e.to_string();
                            g.open_result = Some(Err(e));
                            g.fail(reason);
                        }
                    }
                }
                sh.cv.notify_all();
            }
            Act::Cmd(SinkCmd::Replace(next)) => {
                if open.is_some() {
                    sink.flush();
                    sink.close();
                    open = None;
                    sink_paused = false;
                }
                sink = next;
                events = sink.events();
                let mut g = sh.lock();
                g.delay = 0;
                g.negotiated = None;
                g.mono_duplicated = false;
            }
            Act::Cmd(SinkCmd::Teardown { settle }) => {
                if open.is_some() {
                    sink.flush();
                    sink.close();
                    open = None;
                    sink_paused = false;
                }
                let mut g = sh.lock();
                g.delay = 0;
                g.negotiated = None;
                g.mono_duplicated = false;
                if let Some(s) = settle {
                    g.set_state(s);
                }
                g.td_ack += 1;
                sh.cv.notify_all();
            }
            Act::Item(Item::Start {
                epoch,
                ordinal,
                fmt,
                base,
                gain,
            }) => {
                if sh.lock().epoch != epoch {
                    continue;
                }
                let Some(cur) = open.as_ref() else { continue };
                dsp.gain = gain;
                if cur.fmt != fmt {
                    dsp.proc = None;
                    change_format(&sh, &mut sink, &mut open, &mut sink_paused, epoch, ordinal, fmt, base);
                } else {
                    let mut g = sh.lock();
                    let w = g.frames_written;
                    g.spans.push(Span {
                        start_written: w,
                        ordinal,
                        base,
                    });
                    g.emit(PlayerEvent::TrackStarted(ordinal));
                    sh.cv.notify_all();
                }
            }
            Act::Item(Item::End { epoch }) => {
                {
                    // One lock for both: a seek in between must not have its `Opening` overwritten.
                    let mut g = sh.lock();
                    if g.epoch != epoch {
                        continue;
                    }
                    g.finished = open.as_ref().map(|o| o.fmt);
                    g.set_state(PlayerState::Draining);
                }
                sink.drain();
                sink.close();
                open = None;
                sink_paused = false;
                let mut g = sh.lock();
                if g.epoch == epoch {
                    g.delay = 0;
                    g.negotiated = None;
                    g.mono_duplicated = false;
                    g.set_state(PlayerState::Stopped);
                    g.emit(PlayerEvent::Finished);
                }
                sh.cv.notify_all();
            }
            Act::Item(Item::Block { epoch, data }) => {
                if let Some(o) = &open {
                    write_block(
                        &sh,
                        &mut sink,
                        o.fmt,
                        o.dup,
                        epoch,
                        data,
                        period_frames,
                        &mut scratch,
                        &mut dsp,
                    );
                }
            }
        }
    }
}

/// Opens the device and checks it gave what was asked for. Returns the negotiation and whether mono is duplicated.
fn open_device<S: AudioOutputSink>(sink: &mut S, fmt: StreamFormat) -> Result<(Negotiated, bool), PlayerError> {
    let neg = sink.open(fmt)?;
    if neg.rate != fmt.rate {
        sink.close();
        return Err(PlayerError::Sink(SinkError::Unsupported));
    }
    let dup = match (fmt.channels, neg.channels) {
        (a, b) if a == b => false,
        (1, 2) => true,
        (wanted, got) => {
            sink.close();
            return Err(PlayerError::ChannelMismatch { wanted, got });
        }
    };
    Ok((neg, dup))
}

#[allow(clippy::too_many_arguments)]
fn write_block<S: AudioOutputSink>(
    sh: &Arc<Shared>,
    sink: &mut S,
    fmt: StreamFormat,
    dup: bool,
    epoch: u64,
    mut data: Vec<i32>,
    period_frames: usize,
    scratch: &mut Vec<i32>,
    dsp: &mut DspState,
) {
    let ch = usize::from(fmt.channels);
    let mut off = 0usize;
    while off < data.len() {
        let chunk_end;
        let volume;
        {
            let mut g = sh.lock();
            if g.epoch != epoch || g.shutdown {
                return; // stale: a seek or stop dropped it
            }
            if g.want_paused || !matches!(g.state, PlayerState::Playing) {
                // Pause: keep what is left, in order, for when playback resumes.
                let rest = data.split_off(off);
                g.push_front(Item::Block { epoch, data: rest });
                return;
            }
            chunk_end = (off + period_frames * ch).min(data.len());
            volume = g.volume;
            if g.dsp_ver != dsp.ver {
                dsp.ver = g.dsp_ver;
                dsp.cfg = g.dsp.clone();
                dsp.proc = None;
            }
        }
        scratch.clear();
        scratch.extend_from_slice(&data[off..chunk_end]);
        // The equalizer and the track's gain come first, so the volume sits on top of them. Both are skipped, and the
        // samples left exactly as decoded, when the equalizer is flat and the gain is unity.
        let mut saved = None;
        if dsp.gain != 1.0 || !dsp.cfg.eq.is_flat() {
            let p = dsp
                .proc
                .get_or_insert_with(|| crate::dsp::Processor::new(&dsp.cfg, fmt.rate, fmt.channels));
            saved = Some(p.save());
            p.process(scratch, dsp.gain);
        }
        VolumeCurve::new(volume).apply(scratch);
        if dup {
            let mono = std::mem::take(scratch);
            scratch.reserve(mono.len() * 2);
            for s in &mono {
                scratch.push(*s);
                scratch.push(*s);
            }
        }
        let offered = (chunk_end - off) / ch;
        match sink.write(scratch) {
            Ok(n) => {
                let n = n.min(offered);
                // The sink took only part of the chunk: the rest is offered again from the unprocessed data, so the
                // filters must end where they stand after the part taken, not after the whole chunk.
                if n < offered
                    && let (Some(s), Some(p)) = (saved, dsp.proc.as_mut())
                {
                    p.restore(s);
                    let mut part = data[off..off + n * ch].to_vec();
                    p.process(&mut part, dsp.gain);
                }
                let d = sink.delay_frames();
                let mut g = sh.lock();
                if g.epoch != epoch {
                    return;
                }
                g.frames_written += n as u64;
                g.delay = d;
                off += n * ch;
                drop(g);
                if n == 0 {
                    std::thread::sleep(Duration::from_millis(1)); // a device that takes nothing: do not spin
                }
            }
            Err(e) => {
                let mut g = sh.lock();
                if g.epoch == epoch {
                    g.fail(e.to_string());
                }
                sh.cv.notify_all();
                return;
            }
        }
    }
}

/// Spec section 8, decision D6: a rate or format change is an explicit `Paused` step, not a hidden stall.
#[allow(clippy::too_many_arguments)]
fn change_format<S: AudioOutputSink>(
    sh: &Arc<Shared>,
    sink: &mut S,
    open: &mut Option<Open>,
    sink_paused: &mut bool,
    epoch: u64,
    ordinal: u64,
    to: StreamFormat,
    base: u64,
) {
    let from = open.as_ref().map(|o| o.fmt).unwrap_or(to);
    {
        // The same single lock as the End handler: a seek that got in first has already moved on.
        let mut g = sh.lock();
        if g.epoch != epoch {
            return;
        }
        g.set_state(PlayerState::Draining);
    }
    sink.drain();
    {
        let mut g = sh.lock();
        if g.epoch != epoch {
            return;
        }
        g.delay = 0;
        g.emit(PlayerEvent::FormatChanging { from, to });
        g.set_state(PlayerState::Paused);
        sh.cv.notify_all();
    }
    sink.close();
    *open = None;
    *sink_paused = false;
    {
        let mut g = sh.lock();
        if g.epoch != epoch {
            return; // a seek or stop took over while the old format drained; its own command reopens or tears down
        }
        g.set_state(PlayerState::Opening);
    }
    match open_device(sink, to) {
        Ok((neg, dup)) => {
            sink.resume();
            // The device is open whatever happened meanwhile: record it, so the next command closes it instead of
            // leaving it open behind a player that thinks it is closed.
            *open = Some(Open { fmt: to, dup });
            let mut g = sh.lock();
            // Before the check: these describe the open device, which a later command may keep.
            g.negotiated = Some(neg);
            g.mono_duplicated = dup;
            if g.epoch != epoch {
                return;
            }
            g.heard_fmt = Some(to);
            g.rate = to.rate;
            g.cap_samples = (to.rate as usize * usize::from(to.channels) * g.ring_ms as usize / 1000).max(1);
            let w = g.frames_written;
            g.spans.push(Span {
                start_written: w,
                ordinal,
                base,
            });
            let st = if g.want_paused {
                PlayerState::Paused
            } else {
                PlayerState::Playing
            };
            g.set_state(st);
            g.emit(PlayerEvent::TrackStarted(ordinal));
        }
        Err(e) => {
            let mut g = sh.lock();
            if g.epoch == epoch {
                g.fail(e.to_string());
            }
        }
    }
    sh.cv.notify_all();
}

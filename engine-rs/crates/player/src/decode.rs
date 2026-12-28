//! The decode thread: owns the tracks, reads blocks from the current one into the ring while there is room.
//!
//! It also does the two things that need to see more than one block of one track: the loudness measurement that sets a
//! track's gain (it reads the first seconds, then goes back to the start) and the crossfade (it reads the end of one track
//! and the start of the next together and mixes them).

use std::collections::VecDeque;
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;

use crate::core::{Core, DecCmd, Item, Shared, Slot};
use crate::dsp::{LoudnessMeter, normalisation_gain};

/// How much of the start of a track is measured for its loudness.
const ANALYSIS_SECONDS: u64 = 8;

/// A crossfade in progress: the end of the current track is mixed with the start of the next.
struct Fade {
    /// Length of the overlap, in frames.
    len: u64,
    /// Frames of it mixed so far.
    done: u64,
    /// Samples of the next track read but not yet mixed (interleaved).
    carry: Vec<i32>,
    /// The current track's gain relative to the next one's (the sink applies the next track's gain to the whole mix).
    ratio: f64,
}

pub(crate) fn run(sh: Arc<Shared>) {
    let mut slots: VecDeque<Slot> = VecDeque::new();
    let mut cur: Option<usize> = None;
    let mut buf: Vec<i32> = Vec::new();
    let mut fade: Option<Fade> = None;
    loop {
        // Decide what to do next, under the lock.
        let (epoch, normalise) = {
            let mut g = sh.lock();
            loop {
                if g.shutdown {
                    return;
                }
                while let Some(cmd) = g.dec_cmds.pop_front() {
                    // Anything but a track being added changes what is playing: a fade in progress is void.
                    if !matches!(cmd, DecCmd::Queue(_) | DecCmd::Unqueue) {
                        fade = None;
                    }
                    apply(&mut g, &mut slots, &mut cur, cmd);
                }
                // Tracks that have been played past are no longer needed (a seek can only go back into the audible one).
                let audible = g.position().0;
                while slots.len() > 1 && slots[0].ordinal < audible && cur.is_none_or(|c| c > 0) {
                    slots.pop_front();
                    cur = cur.map(|c| c - 1);
                }
                if cur.is_some() && g.room() {
                    break (g.epoch, g.normalise);
                }
                g = sh.wait(g);
            }
        };
        let Some(c) = cur else { continue };
        let (before, rest) = slots.make_contiguous().split_at_mut(c + 1);
        let slot = &mut before[c];
        let next = rest.first_mut();

        // Outside the lock: position the source, read one block.
        let mut out: Vec<Item> = Vec::new();
        let mut failure: Option<String> = None;
        let mut finished = false;
        if !slot.started {
            if normalise
                && slot.gain.is_none()
                && let Err(e) = measure(slot)
            {
                failure = Some(e);
            }
            if failure.is_none() && slot.needs_seek {
                if let Err(e) = slot.source.seek(slot.begin) {
                    failure = Some(e.to_string());
                }
                slot.needs_seek = false;
            }
            if failure.is_none() {
                out.push(Item::Start {
                    epoch,
                    ordinal: slot.ordinal,
                    fmt: slot.fmt,
                    base: slot.begin,
                    gain: if normalise { slot.gain.unwrap_or(1.0) } else { 1.0 },
                });
                slot.started = true;
                slot.touched = true;
                slot.next_expected = slot.begin;
            }
        }
        if failure.is_none() {
            buf.clear();
            match slot.source.read_block(&mut buf) {
                Ok(Some((start, frames))) => {
                    let ch = usize::from(slot.fmt.channels);
                    if start != slot.next_expected || buf.len() != frames * ch {
                        failure = Some(format!(
                            "the source is not contiguous: a block at frame {start} of {frames} frames, expected frame {}",
                            slot.next_expected
                        ));
                    } else {
                        slot.next_expected += frames as u64;
                        let data = std::mem::take(&mut buf);
                        match next {
                            Some(nx) => {
                                if let Err(e) = fade_block(slot, nx, &mut fade, normalise, start, data, &mut out, epoch)
                                {
                                    failure = Some(e);
                                }
                            }
                            None => out.push(Item::Block { epoch, data }),
                        }
                    }
                }
                Ok(None) => {
                    finished = true;
                    // The end of the current track: whatever of the next one was read for the mix still has to play.
                    if let Some(f) = fade.take()
                        && !f.carry.is_empty()
                    {
                        out.push(Item::Block { epoch, data: f.carry });
                    }
                }
                Err(e) => failure = Some(e.to_string()),
            }
        }

        // Back under the lock: hand it over unless the world moved on meanwhile.
        let mut g = sh.lock();
        if g.epoch != epoch || g.shutdown {
            fade = None;
            continue; // a seek, stop or new track; its command resets the slot
        }
        if let Some(reason) = failure {
            fade = None;
            g.fail(reason);
            sh.cv.notify_all();
            continue;
        }
        for it in out {
            g.push(it);
        }
        if finished {
            if c + 1 < slots.len() {
                cur = Some(c + 1);
            } else {
                cur = None;
                g.ending = true;
                g.push(Item::End { epoch });
            }
        }
        sh.cv.notify_all();
    }
}

/// Reads the first seconds of the track, measures its loudness and goes back to its start. Sets `slot.gain` (1.0 when the
/// track has no known length (a live stream cannot be read twice) or is silent).
fn measure(slot: &mut Slot) -> Result<(), String> {
    if slot.total.is_none() {
        slot.gain = Some(1.0);
        return Ok(());
    }
    if slot.touched {
        slot.source.seek(0).map_err(|e| e.to_string())?;
    }
    let (rate, ch) = (slot.fmt.rate, slot.fmt.channels);
    let mut meter = LoudnessMeter::new(rate, ch);
    let want = u64::from(rate) * ANALYSIS_SECONDS;
    let mut frames = 0u64;
    let mut block: Vec<i32> = Vec::new();
    while frames < want {
        block.clear();
        match slot.source.read_block(&mut block).map_err(|e| e.to_string())? {
            Some((_, f)) => {
                meter.feed(&block);
                frames += f as u64;
            }
            None => break,
        }
    }
    slot.source.seek(0).map_err(|e| e.to_string())?;
    slot.touched = true;
    slot.needs_seek = slot.begin != 0;
    slot.gain = Some(meter.lufs().map_or(1.0, |l| normalisation_gain(l, meter.peak)));
    Ok(())
}

/// Hands a block of the current track to the ring, mixing in the next track when the current one is within its crossfade.
#[allow(clippy::too_many_arguments)]
fn fade_block(
    cur: &Slot,
    nx: &mut Slot,
    fade: &mut Option<Fade>,
    normalise: bool,
    start: u64,
    mut data: Vec<i32>,
    out: &mut Vec<Item>,
    epoch: u64,
) -> Result<(), String> {
    let ch = usize::from(cur.fmt.channels);
    let frames = (data.len() / ch) as u64;
    if fade.is_none() {
        let overlap = crossfade_frames(cur, nx);
        let Some(len) = overlap else {
            out.push(Item::Block { epoch, data });
            return Ok(());
        };
        let fade_start = cur.total.unwrap_or(0).saturating_sub(len);
        if start + frames <= fade_start {
            out.push(Item::Block { epoch, data });
            return Ok(());
        }
        // The fade begins inside this block: what comes before it plays as it is.
        let head = fade_start.saturating_sub(start) as usize;
        if head > 0 {
            let tail = data.split_off(head * ch);
            out.push(Item::Block { epoch, data });
            data = tail;
        }
        if normalise && nx.gain.is_none() {
            measure(nx)?;
        }
        if nx.touched {
            nx.source.seek(0).map_err(|e| e.to_string())?;
        }
        let g_next = if normalise { nx.gain.unwrap_or(1.0) } else { 1.0 };
        let g_cur = if normalise { cur.gain.unwrap_or(1.0) } else { 1.0 };
        out.push(Item::Start {
            epoch,
            ordinal: nx.ordinal,
            fmt: nx.fmt,
            base: 0,
            gain: g_next,
        });
        nx.started = true;
        nx.touched = true;
        nx.begin = 0;
        nx.needs_seek = false;
        nx.next_expected = 0;
        *fade = Some(Fade {
            len,
            done: 0,
            carry: Vec::new(),
            ratio: g_cur / g_next.max(1e-9),
        });
    }
    let Some(f) = fade.as_mut() else { return Ok(()) };
    let need = data.len();
    // The next track's samples for this stretch.
    let mut block: Vec<i32> = Vec::new();
    while f.carry.len() < need {
        block.clear();
        match nx.source.read_block(&mut block).map_err(|e| e.to_string())? {
            Some((s, n)) => {
                if s != nx.next_expected || block.len() != n * ch {
                    return Err(format!(
                        "the source is not contiguous: a block at frame {s} of {n} frames, expected frame {}",
                        nx.next_expected
                    ));
                }
                nx.next_expected += n as u64;
                f.carry.extend_from_slice(&block);
            }
            None => {
                // The next track is shorter than the fade: the rest of the mix is the current one alone.
                f.carry.resize(need, 0);
            }
        }
    }
    let rest = f.carry.split_off(need);
    let incoming = std::mem::replace(&mut f.carry, rest);
    for (i, n) in incoming.chunks(ch).enumerate() {
        let x = ((f.done + i as u64) as f64 + 0.5) / f.len as f64;
        let x = x.clamp(0.0, 1.0) * FRAC_PI_2;
        let (w_out, w_in) = (x.cos() * f.ratio, x.sin());
        let at = i * ch;
        for k in 0..ch {
            let m = f64::from(data[at + k]) * w_out + f64::from(n[k]) * w_in;
            data[at + k] = m.round().clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
        }
    }
    f.done += (need / ch) as u64;
    out.push(Item::Block { epoch, data });
    Ok(())
}

/// The overlap, in frames, between `cur` and the track after it, or `None` when they play gapless: no crossfade asked
/// for, a different format, or a length that is not known (a stream's end cannot be foreseen).
fn crossfade_frames(cur: &Slot, nx: &Slot) -> Option<u64> {
    // A different depth counts too: the device is reopened between the two, so they cannot share one stream.
    if nx.xfade_ms == 0 || cur.fmt != nx.fmt || nx.started {
        return None;
    }
    let (t, nt) = (cur.total?, nx.total?);
    let want = u64::from(cur.fmt.rate) * u64::from(nx.xfade_ms) / 1000;
    // Never more than half of either track, and not a fade shorter than a few milliseconds.
    let len = want.min(t / 2).min(nt / 2);
    (len >= u64::from(cur.fmt.rate) / 200).then_some(len)
}

/// Drops the tracks queued behind the one being heard, unless one of them can already be heard (the device has taken its
/// first block, or it is being mixed in): then nothing changes and the answer is `None`.
fn unqueue(g: &mut Core, slots: &mut VecDeque<Slot>, cur: &mut Option<usize>) -> Option<u64> {
    let audible = g.position().0;
    let i = slots.iter().position(|s| s.ordinal == audible)?;
    let (next, started) = slots.get(i + 1).map(|s| (s.ordinal, s.started))?;
    // Whether the decoder has read the heard track to its end and moved on.
    let finished = cur.is_none_or(|c| c > i);
    if started {
        if !finished {
            return None; // the two are being crossfaded
        }
        let at = g
            .items
            .iter()
            .position(|it| matches!(it, Item::Start { ordinal, .. } if *ordinal == next))?;
        while g.items.len() > at {
            if let Some(Item::Block { data, .. }) = g.items.pop_back() {
                g.queued_samples -= data.len();
            }
        }
    }
    slots.truncate(i + 1);
    if finished {
        // What the queued track would have followed now ends the music.
        if matches!(g.items.back(), Some(Item::End { .. })) {
            g.items.pop_back();
        }
        *cur = None;
        g.ending = true;
        g.push(Item::End { epoch: g.epoch });
    }
    Some(audible)
}

fn apply(g: &mut Core, slots: &mut VecDeque<Slot>, cur: &mut Option<usize>, cmd: DecCmd) {
    match cmd {
        DecCmd::Play(slot) => {
            slots.clear();
            slots.push_back(slot);
            *cur = Some(0);
        }
        DecCmd::Queue(slot) => {
            // The last track's End has not been played yet: take it back, the queue goes on.
            if matches!(g.items.back(), Some(Item::End { .. })) {
                g.items.pop_back();
                g.ending = false;
            }
            slots.push_back(slot);
            if cur.is_none() {
                *cur = Some(slots.len() - 1);
            }
        }
        DecCmd::Seek { ordinal, frame } => {
            if let Some(i) = slots.iter().position(|s| s.ordinal == ordinal) {
                // The tracks after it start again from their beginning.
                for s in slots.iter_mut().skip(i + 1) {
                    s.started = false;
                    s.begin = 0;
                    s.needs_seek = s.touched;
                }
                let s = &mut slots[i];
                s.started = false;
                s.begin = frame;
                s.needs_seek = true;
                *cur = Some(i);
            }
        }
        DecCmd::Stop => {
            slots.clear();
            *cur = None;
        }
        DecCmd::Unqueue => {
            g.unqueued = Some(unqueue(g, slots, cur));
        }
    }
}

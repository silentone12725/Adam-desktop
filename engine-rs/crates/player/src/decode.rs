//! The decode thread: owns the tracks, reads blocks from the current one into the ring while there is room.

use std::collections::VecDeque;
use std::sync::Arc;

use crate::core::{Core, DecCmd, Item, Shared, Slot};

pub(crate) fn run(sh: Arc<Shared>) {
    let mut slots: VecDeque<Slot> = VecDeque::new();
    let mut cur: Option<usize> = None;
    let mut buf: Vec<i32> = Vec::new();
    loop {
        // Decide what to do next, under the lock.
        let epoch = {
            let mut g = sh.lock();
            loop {
                if g.shutdown {
                    return;
                }
                while let Some(cmd) = g.dec_cmds.pop_front() {
                    apply(&mut g, &mut slots, &mut cur, cmd);
                }
                // Tracks that have been played past are no longer needed (a seek can only go back into the audible one).
                let audible = g.position().0;
                while slots.len() > 1 && slots[0].ordinal < audible && cur.is_none_or(|c| c > 0) {
                    slots.pop_front();
                    cur = cur.map(|c| c - 1);
                }
                if cur.is_some() && g.room() {
                    break g.epoch;
                }
                g = sh.wait(g);
            }
        };
        let Some(c) = cur else { continue };
        let slot = &mut slots[c];

        // Outside the lock: position the source, read one block.
        let mut out: Vec<Item> = Vec::new();
        let mut failure: Option<String> = None;
        let mut finished = false;
        if !slot.started {
            if slot.needs_seek {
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
                        out.push(Item::Block {
                            epoch,
                            data: std::mem::take(&mut buf),
                        });
                    }
                }
                Ok(None) => finished = true,
                Err(e) => failure = Some(e.to_string()),
            }
        }

        // Back under the lock: hand it over unless the world moved on meanwhile.
        let mut g = sh.lock();
        if g.epoch != epoch || g.shutdown {
            continue; // a seek, stop or new track; its command resets the slot
        }
        if let Some(reason) = failure {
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
    }
}

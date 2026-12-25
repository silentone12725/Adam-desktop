//! Gapless trim (spec section 4): the frames an `edts/elst` edit list says to discard before and after the media.
//!
//! Frame numbers here are on the media timeline (the `tfdt` timeline, one unit per frame because the reader requires the
//! media timescale to equal the sample rate).

use bad_apple_mp4::Elst;
use std::ops::Range;

/// The window of the media timeline that plays: `[start, end)`, `end` open when the edit list does not bound it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trim {
    /// Priming: frames before this one are decoded and dropped.
    pub start: u64,
    /// Frames from this one on are dropped (trailing padding). `None`: play to the last frame.
    pub end: Option<u64>,
}

impl Trim {
    /// No `edts`: everything plays (both real files seen).
    pub const NONE: Trim = Trim { start: 0, end: None };

    /// From an `elst`. The first entry that has media (`media_time >= 0`) is the window: its `media_time` is the start,
    /// its `segment_duration` (movie timescale units) converted to the media timescale is the length, and a length of 0
    /// means "to the end". Empty edits (`media_time == -1`, a delay before the first sample) and entries after the first
    /// real one are ignored: this reader plays one contiguous window of one track. No real file with an `elst` has been
    /// seen; this follows ISO 14496-12.
    pub fn from_elst(elst: &Elst, movie_timescale: u32, media_timescale: u32) -> Trim {
        let Some(e) = elst.entries.iter().find(|e| e.media_time >= 0) else {
            return Trim::NONE;
        };
        let start = e.media_time as u64;
        let end = if e.segment_duration == 0 || movie_timescale == 0 {
            None
        } else {
            let len = u128::from(e.segment_duration) * u128::from(media_timescale) / u128::from(movie_timescale);
            Some(start.saturating_add(u64::try_from(len).unwrap_or(u64::MAX)))
        };
        Trim { start, end }
    }

    /// The frames of a decoded packet that play, as a range of its own frame indexes: the packet starts at media frame
    /// `pkt_start` and decoded `pkt_frames`. `lo` is an extra lower bound on the media timeline (a seek target); pass 0
    /// for none.
    pub fn keep(&self, pkt_start: u64, pkt_frames: usize, lo: u64) -> Range<usize> {
        let from = self.start.max(lo);
        let to = self.end.unwrap_or(u64::MAX);
        let pkt_end = pkt_start.saturating_add(pkt_frames as u64);
        let a = from.clamp(pkt_start, pkt_end);
        let b = to.clamp(pkt_start, pkt_end).max(a);
        (a - pkt_start) as usize..(b - pkt_start) as usize
    }

    /// Whether `pkt_start` is already at or past the end of the window, so no later packet can contribute.
    pub fn is_past(&self, pkt_start: u64) -> bool {
        self.end.is_some_and(|e| pkt_start >= e)
    }

    /// Length of the trimmed stream when the window is bounded.
    pub fn frames(&self) -> Option<u64> {
        self.end.map(|e| e.saturating_sub(self.start))
    }
}

use std::fmt;
use std::io::{Read, Seek};
use std::sync::Arc;

use bad_apple_alac::{AlacDecoder, PcmBlock, PcmStream, StreamError};
use bad_apple_sink::{Container, StreamFormat};

/// What the player needs to know about a track before it plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackFormat {
    pub rate: u32,
    pub channels: u16,
    /// Valid bits per sample (16, 20, 24 or 32).
    pub bits: u8,
    /// The length when known (an edit list bounds it; an in-progress download does not).
    pub total_frames: Option<u64>,
}

impl TrackFormat {
    /// The format asked of the device: the stream's own, in the container its depth belongs in.
    pub fn stream_format(&self) -> StreamFormat {
        StreamFormat {
            rate: self.rate,
            channels: self.channels,
            bits: self.bits,
            container: Container::for_bits(self.bits),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError(pub String);

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SourceError {}

impl From<StreamError> for SourceError {
    fn from(e: StreamError) -> Self {
        SourceError(e.to_string())
    }
}

/// Decoded audio the player pulls: interleaved `i32`, MSB-aligned, contiguous blocks on one timeline.
pub trait PcmSource: Send {
    fn format(&self) -> TrackFormat;
    /// Appends the next block to `out` and returns where it starts (in frames from the start of the track) and how long it
    /// is; `None` at the end. Blocks are contiguous: each starts where the last ended, and the first after a `seek` starts
    /// at the frame asked for. May block on a slow source; [`Track::abort`] must unblock it.
    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError>;
    /// Positions so the next block starts at `frame`. A frame at or past the end ends the stream.
    fn seek(&mut self, frame: u64) -> Result<(), SourceError>;
}

impl<R: Read + Seek + Send, D: AlacDecoder + Send> PcmSource for PcmStream<R, D> {
    fn format(&self) -> TrackFormat {
        let i = self.info();
        TrackFormat {
            rate: i.sample_rate,
            channels: i.channels,
            bits: i.bit_depth,
            total_frames: self.total_frames(),
        }
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        Ok(PcmStream::read_block(self, out)?.map(|PcmBlock { start_frame, frames }| (start_frame, frames)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        Ok(PcmStream::seek(self, frame)?)
    }
}

/// Unblocks a source's blocked read (the engine's `StreamingReader::abort`).
pub type AbortFn = Arc<dyn Fn() + Send + Sync>;

/// A track to play: its source and how to abort it.
pub struct Track {
    pub source: Box<dyn PcmSource>,
    /// Called when playback stops or the track is replaced, from any thread, possibly while `read_block` is blocked. A
    /// source that can block needs one: without it `stop` waits for the read.
    pub abort: Option<AbortFn>,
}

impl Track {
    pub fn new(source: impl PcmSource + 'static) -> Track {
        Track {
            source: Box::new(source),
            abort: None,
        }
    }

    pub fn with_abort(mut self, abort: AbortFn) -> Track {
        self.abort = Some(abort);
        self
    }
}

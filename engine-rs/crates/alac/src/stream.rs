//! Reader, decoder and trim joined: interleaved PCM blocks on the trimmed timeline, with exact seeks.

use std::io::{Read, Seek};

use crate::decoder::AlacDecoder;
use crate::error::{ReadError, StreamError};
use crate::reader::{FragmentReader, StreamInfo};

/// What [`PcmStream::read_block`] appended to the caller's buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmBlock {
    /// Frame of the trimmed timeline the block starts at (media frame minus the priming trim).
    pub start_frame: u64,
    pub frames: usize,
}

pub struct PcmStream<R, D> {
    reader: FragmentReader<R>,
    decoder: D,
    scratch: Vec<i32>,
    /// Media frame below which output is discarded: a seek target, 0 otherwise.
    lo: u64,
    ended: bool,
}

impl<R: Read + Seek, D: AlacDecoder> PcmStream<R, D> {
    pub fn open(src: R, mut decoder: D) -> Result<Self, StreamError> {
        let reader = FragmentReader::open(src)?;
        let i = reader.info();
        decoder.configure(&i.cookie)?;
        let scratch = vec![0i32; i.frame_length as usize * usize::from(i.channels)];
        Ok(PcmStream {
            reader,
            decoder,
            scratch,
            lo: 0,
            ended: false,
        })
    }

    pub fn info(&self) -> &StreamInfo {
        self.reader.info()
    }

    pub fn reader(&self) -> &FragmentReader<R> {
        &self.reader
    }

    /// Length of the trimmed stream in frames when the edit list bounds it.
    pub fn total_frames(&self) -> Option<u64> {
        self.info().trim.frames()
    }

    /// Appends the next block of interleaved samples to `out` and says where it sits; `None` at the end of the stream.
    /// A packet trimmed away entirely is skipped, never returned as an empty block.
    pub fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<PcmBlock>, StreamError> {
        let trim = self.info().trim;
        let channels = usize::from(self.info().channels);
        loop {
            if self.ended {
                return Ok(None);
            }
            let Some(pkt) = self.reader.next_packet()? else {
                self.ended = true;
                return Ok(None);
            };
            if trim.is_past(pkt.start) {
                self.ended = true;
                return Ok(None);
            }
            let frames = self.decoder.decode(&pkt.data, &mut self.scratch)?;
            if frames > pkt.frames as usize {
                return Err(StreamError::Read(ReadError::Malformed(format!(
                    "packet at frame {} decoded to {frames} frames, the container says {}",
                    pkt.start, pkt.frames
                ))));
            }
            let keep = trim.keep(pkt.start, frames, self.lo);
            if keep.is_empty() {
                continue;
            }
            out.extend_from_slice(&self.scratch[keep.start * channels..keep.end * channels]);
            let media_start = pkt.start + keep.start as u64;
            return Ok(Some(PcmBlock {
                start_frame: media_start - trim.start,
                frames: keep.len(),
            }));
        }
    }

    /// Positions so the next block starts exactly at `frame` of the trimmed timeline. A frame at or past the end leaves
    /// the stream ended (the next `read_block` returns `None`) rather than failing.
    pub fn seek(&mut self, frame: u64) -> Result<(), StreamError> {
        let trim = self.info().trim;
        let target = trim.start.saturating_add(frame);
        self.ended = false;
        self.decoder.reset();
        if trim.end.is_some_and(|e| target >= e) {
            self.ended = true;
            return Ok(());
        }
        match self.reader.seek_to_frame(target) {
            Ok(_) => {
                self.lo = target;
                Ok(())
            }
            Err(ReadError::SeekPastEnd { .. }) => {
                self.ended = true;
                Ok(())
            }
            Err(e) => Err(e.into()),
        }
    }
}

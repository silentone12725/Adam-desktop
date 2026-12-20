//! Errors of the reader, the decoder and the stream that joins them.

use std::fmt;
use std::io;

/// Why a file could not be read as the engine's ALAC cache format.
#[derive(Debug)]
pub enum ReadError {
    /// The source failed or was aborted.
    Io(io::Error),
    /// `bad-apple-mp4` could not parse a box.
    Box(String),
    /// A valid MP4 that is not what this engine's cache writes (for example an `enca` sample entry that still has its
    /// encryption, or no ALAC track): the caller falls back to VLC.
    NotCacheFormat(String),
    /// Boxes that contradict each other or the grammar in spec section 2.2.
    Malformed(String),
    /// The data ended inside a box or inside a sample.
    Truncated,
    /// A fragment's `tfdt` does not continue where the previous fragment's samples ended.
    TfdtMismatch { expected: u64, found: u64 },
    /// A seek target at or after the end of the last fragment.
    SeekPastEnd { target: u64, end: u64 },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Io(e) => write!(f, "source: {e}"),
            ReadError::Box(m) => write!(f, "mp4: {m}"),
            ReadError::NotCacheFormat(m) => write!(f, "not the engine's ALAC cache format: {m}"),
            ReadError::Malformed(m) => write!(f, "malformed file: {m}"),
            ReadError::Truncated => f.write_str("the data ends inside a box or sample"),
            ReadError::TfdtMismatch { expected, found } => {
                write!(
                    f,
                    "tfdt {found} does not continue the previous fragment (expected {expected})"
                )
            }
            ReadError::SeekPastEnd { target, end } => write!(f, "seek to frame {target} past the end at {end}"),
        }
    }
}

impl std::error::Error for ReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ReadError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ReadError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            ReadError::Truncated
        } else {
            ReadError::Io(e)
        }
    }
}

impl From<bad_apple_mp4::Error> for ReadError {
    fn from(e: bad_apple_mp4::Error) -> Self {
        match e {
            bad_apple_mp4::Error::UnexpectedEof => ReadError::Truncated,
            e => ReadError::Box(e.to_string()),
        }
    }
}

/// Why a packet did not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// `decode` before a successful `configure`.
    NotConfigured,
    /// The cookie names something the decoder cannot do.
    Unsupported(String),
    /// The packet is not valid ALAC.
    Corrupt(String),
    /// The output slice cannot hold `frame_length * channels` samples.
    OutputTooSmall { needed: usize, got: usize },
    /// The decoder panicked on this packet (caught; the decoder was rebuilt).
    Panicked,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::NotConfigured => f.write_str("decoder not configured"),
            DecodeError::Unsupported(m) => write!(f, "unsupported: {m}"),
            DecodeError::Corrupt(m) => write!(f, "corrupt packet: {m}"),
            DecodeError::OutputTooSmall { needed, got } => write!(f, "output holds {got} samples, {needed} needed"),
            DecodeError::Panicked => f.write_str("the decoder panicked on this packet"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Errors of [`crate::PcmStream`].
#[derive(Debug)]
pub enum StreamError {
    Read(ReadError),
    Decode(DecodeError),
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StreamError::Read(e) => e.fmt(f),
            StreamError::Decode(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StreamError::Read(e) => Some(e),
            StreamError::Decode(e) => Some(e),
        }
    }
}

impl From<ReadError> for StreamError {
    fn from(e: ReadError) -> Self {
        StreamError::Read(e)
    }
}

impl From<DecodeError> for StreamError {
    fn from(e: DecodeError) -> Self {
        StreamError::Decode(e)
    }
}

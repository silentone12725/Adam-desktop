use std::fmt;
use std::io;
use std::sync::mpsc::Receiver;

/// How a device holds one sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Container {
    I16,
    /// 24 valid bits in the top of a 32-bit word (`S24_LE`, WASAPI's 32-bit container with 24 valid bits).
    I24In32,
    I32,
    I24Packed,
}

impl Container {
    pub fn bytes(self) -> usize {
        match self {
            Container::I16 => 2,
            Container::I24Packed => 3,
            Container::I24In32 | Container::I32 => 4,
        }
    }

    /// The container material of `bits` valid bits naturally goes in.
    pub fn for_bits(bits: u8) -> Container {
        match bits {
            0..=16 => Container::I16,
            17..=24 => Container::I24In32,
            _ => Container::I32,
        }
    }
}

/// What the player asks of a device: the stream's own rate, channel count and depth, never a converted one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamFormat {
    pub rate: u32,
    pub channels: u16,
    pub bits: u8,
    pub container: Container,
}

/// What the device actually agreed to, read back from it, never assumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub rate: u32,
    pub channels: u16,
    pub container: Container,
    pub valid_bits: u8,
    pub exclusive: bool,
    /// One of the strings of spec section 1.2, verbatim.
    pub backend: &'static str,
    pub device: String,
}

#[derive(Debug)]
pub enum SinkError {
    /// Another client holds the device.
    Busy,
    /// The device cannot take this exact format. Never silently converted.
    Unsupported,
    /// The device went away (unplugged, or its format changed under us).
    Invalidated,
    Io(io::Error),
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SinkError::Busy => f.write_str("the audio device is in use by another client"),
            SinkError::Unsupported => f.write_str("the audio device does not support this exact format"),
            SinkError::Invalidated => f.write_str("the audio device went away"),
            SinkError::Io(e) => write!(f, "audio output: {e}"),
        }
    }
}

impl std::error::Error for SinkError {}

impl From<io::Error> for SinkError {
    fn from(e: io::Error) -> Self {
        SinkError::Io(e)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEvent {
    Invalidated,
    Busy,
    FormatLost,
}

/// A device output. One thread owns a sink at a time (`Send`, not `Sync`).
pub trait AudioOutputSink: Send {
    /// Opens the device at `want`. Never silently converts: an unsupported combination is `Err`, not a downgrade.
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError>;
    /// Writes interleaved samples (`frames.len()` is a multiple of the negotiated channel count), blocking for space,
    /// paced by the device. Returns the number of *frames* accepted, which may be fewer than offered: the caller offers
    /// the rest again.
    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError>;
    /// Frames written and not yet played.
    fn delay_frames(&self) -> u64;
    fn pause(&mut self);
    fn resume(&mut self);
    /// Drops queued audio (seek, stop).
    fn flush(&mut self);
    /// Plays out what is queued (end of the last track, before a format change).
    fn drain(&mut self);
    fn close(&mut self);
    /// The receiver of device events, once: the first call returns it, later calls `None`.
    fn events(&mut self) -> Option<Receiver<DeviceEvent>>;
}

/// The status string for a negotiated device (spec section 1.2 and 6.1): the backend string, `, mono duplicated` when a
/// mono stream was written to both channels of a stereo-only device, and `, software volume applied` below 100%.
pub fn status_label(n: &Negotiated, mono_duplicated: bool, volume_percent: u8) -> String {
    let mut s = n.backend.to_string();
    if mono_duplicated {
        s.push_str(", mono duplicated");
    }
    if volume_percent < 100 {
        s.push_str(", software volume applied");
    }
    s
}

/// Converts MSB-aligned samples to the bytes of `container`, little endian. Low bits a narrower container cannot hold are
/// dropped (never dithered: nothing here changes a sample that fits).
pub fn pack_samples(container: Container, samples: &[i32], out: &mut Vec<u8>) {
    match container {
        Container::I32 | Container::I24In32 => {
            for s in samples {
                out.extend(s.to_le_bytes());
            }
        }
        Container::I16 => {
            for s in samples {
                out.extend(((s >> 16) as i16).to_le_bytes());
            }
        }
        Container::I24Packed => {
            for s in samples {
                out.extend(&(s >> 8).to_le_bytes()[..3]);
            }
        }
    }
}

/// A boxed sink is a sink, so a caller can pick the backend at run time (`Box<dyn AudioOutputSink>`) and still hand it to
/// code that takes `impl AudioOutputSink`.
impl<T: AudioOutputSink + ?Sized> AudioOutputSink for Box<T> {
    fn open(&mut self, want: StreamFormat) -> Result<Negotiated, SinkError> {
        (**self).open(want)
    }
    fn write(&mut self, frames: &[i32]) -> Result<usize, SinkError> {
        (**self).write(frames)
    }
    fn delay_frames(&self) -> u64 {
        (**self).delay_frames()
    }
    fn pause(&mut self) {
        (**self).pause();
    }
    fn resume(&mut self) {
        (**self).resume();
    }
    fn flush(&mut self) {
        (**self).flush();
    }
    fn drain(&mut self) {
        (**self).drain();
    }
    fn close(&mut self) {
        (**self).close();
    }
    fn events(&mut self) -> Option<Receiver<DeviceEvent>> {
        (**self).events()
    }
}

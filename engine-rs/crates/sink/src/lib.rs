//! The audio output sink (custom-player-spec.md section 6): the trait a backend implements, the format types, the volume
//! curve that runs before `write`, and two sinks that need no hardware ([`FileSink`], [`FakeSink`]).
//!
//! Samples cross this boundary as `i32`, MSB-aligned: a 24-bit sample occupies the top 24 bits, so full scale is full
//! scale of `i32` at every depth. A sink converts to its device container ([`Container`]) on the way out.

mod fake;
mod file;
mod format;
mod volume;

pub use fake::{Call, FakeSink};
pub use file::FileSink;
pub use format::{
    AudioOutputSink, Container, DeviceEvent, Negotiated, SinkError, StreamFormat, pack_samples, status_label,
};
pub use volume::VolumeCurve;

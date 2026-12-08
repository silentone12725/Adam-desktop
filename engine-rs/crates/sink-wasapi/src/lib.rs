//! The WASAPI backend of the audio output sink (custom-player-spec.md section 7.2): exclusive mode, event driven, the file's
//! own rate and sample format, never converted and never silently moved to shared mode.
//!
//! The pieces that need no Windows are plain code and tested everywhere: the format candidates ([`formats`]), the period
//! maths and the mapping from `AUDCLNT_E_*` codes to [`SinkError`](bad_apple_sink::SinkError) ([`errors`]). The device itself,
//! [`WasapiSink`], exists on Windows only; elsewhere this crate is those pieces alone.
//!
//! Exclusive mode seizes the device (Microsoft's documentation: everything else is silenced while it is open), so the sink holds
//! it only while audio is playing: `pause()` releases it and `resume()` opens it again (decision D5, spec 7.2.1). The engine
//! calls `pause()` on a loss of focus for the same reason.

pub mod errors;
pub mod formats;

#[cfg(windows)]
mod sink;

#[cfg(windows)]
pub use sink::{WasapiConfig, WasapiSink, list_devices};

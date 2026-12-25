//! Reader, decoder wrapper and gapless trim for the ALAC fragments the engine's cache holds.
//!
//! This crate implements sections 2 to 4 of `docs/custom-player-spec.md`. It never sees Apple's wire format: the input
//! is the plaintext, already patched fMP4 the engine's CBCS pipeline writes (a bare `alac` sample entry, no `senc`
//! boxes, whatever trun shape the source had). Everything here is safe Rust.

mod cookie;
mod decoder;
mod error;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixture;
mod reader;
mod stream;
mod trim;

pub use cookie::{AlacCookie, COOKIE_LEN, MAX_FRAME_LENGTH};
pub use decoder::{AlacDecoder, CHANNEL_ORDER_NOTE, SymphoniaDecoder};
pub use error::{DecodeError, ReadError, StreamError};
pub use reader::{FragmentEntry, FragmentReader, Packet, StreamInfo};
pub use stream::{PcmBlock, PcmStream};
pub use trim::Trim;

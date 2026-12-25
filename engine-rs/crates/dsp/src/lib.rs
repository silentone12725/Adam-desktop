//! Port of `engine/core/autoeq`, `engine/core/cavern` and `engine/core/ffmpeg`: headphone EQ, lossless Atmos binaural
//! rendering through CavernPipeServer, and the FFmpeg binaural stages. [`spatial`] picks between the two renderers for an
//! Atmos stream; the provider calls it, and the EQ routes of the server edit the settings the FFmpeg stage applies.

pub mod autoeq;
pub mod cavern;
pub mod cavern_install;
pub mod devices;
pub mod ec3;
pub mod ffmpeg;
mod proc;
pub mod spatial;

#[cfg(test)]
mod autoeq_tests;
#[cfg(all(test, unix))]
mod cavern_tests;
#[cfg(test)]
mod devices_tests;
#[cfg(all(test, unix))]
mod ffmpeg_tests;

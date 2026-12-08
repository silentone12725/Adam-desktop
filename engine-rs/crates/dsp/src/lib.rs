//! Port of `engine/core/autoeq`, `engine/core/cavern` and `engine/core/ffmpeg`: headphone EQ, lossless Atmos binaural
//! rendering through CavernPipeServer, and the FFmpeg binaural stages. None of it is wired into playback yet (the `dsp`
//! feature is for the server to switch on when it is).

pub mod autoeq;
pub mod cavern;
pub mod ffmpeg;
mod proc;

#[cfg(test)]
mod autoeq_tests;
#[cfg(all(test, unix))]
mod cavern_tests;
#[cfg(all(test, unix))]
mod ffmpeg_tests;

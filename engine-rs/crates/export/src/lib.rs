//! Port of `engine/core/export`: the engine's media export pipeline.
//!
//! An export job downloads one track, decrypts it, writes it to a user-specified path and optionally embeds artwork, lyrics
//! and metadata tags. Jobs are enqueued on a [`Manager`] and processed by a single worker; progress goes out as structured
//! events that the API layer forwards over SSE. The manager knows nothing about HTTP or a UI.

pub mod api;
pub mod ffmpeg;
mod flac;
pub mod fs;
pub mod job;
pub mod manager;
pub mod mp4tag;
mod pipeline;
pub mod resolve;
pub mod tagger;
pub mod template;
pub mod throttle;
pub mod tools;

pub use job::*;
pub use manager::*;

#[cfg(test)]
mod ffmpeg_tests;
#[cfg(test)]
mod mp4tag_tests;
#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod tests;

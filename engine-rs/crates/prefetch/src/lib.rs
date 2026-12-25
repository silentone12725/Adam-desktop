//! Port of `engine/core/prefetch`: background cache warming for upcoming tracks.
//!
//! The scheduler accepts a [`ContextPayload`] (`PUT /api/v1/playback/context`) and queues warming jobs for the tracks it
//! selects. A worker opens a session for each (privately, so it can never capture the session playback is using) and keeps
//! it, so a later real playback of the track can claim it and skip the webplayback round trip, taking "stream open" from
//! 35 to 60 s down to about 2 s.
//!
//! Separation of concerns: the renderer sends the context and UI-derived signals; the scheduler owns all policy (which
//! tracks, in what order, how many at once, retries), and clients must not assume a particular algorithm. Progress events
//! go out over SSE through the [`EventSink`].
//!
//! JSON note: the payload is decoded by `serde`, which matches field names exactly; Go's decoder also accepts any letter
//! case. The renderer sends the documented camelCase names.

pub mod job;
pub mod queue;
pub mod scheduler;

pub use job::*;
pub use scheduler::*;

#[cfg(test)]
mod tests;

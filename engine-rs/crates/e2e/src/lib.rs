//! `engine/core/e2e`: the engine's data path end to end with no network. A fake `Provider` produces a `Session` whose tracks
//! open real `Stream`s, which are run into a buffer. (`playback::Manager` takes the provider through its constructor, so the
//! manager's own bookkeeping is covered in `bad-apple-playback`; this drives the downstream path the manager uses:
//! `Provider::open`, `Track::open`, `pipeline::run`.)
//!
//! The live Apple Music tests are in `live.rs`; they skip unless their environment variables are set.

#[cfg(test)]
mod offline;

#[cfg(test)]
mod live;

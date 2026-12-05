//! Port of `engine/utils/aacstream`, the AAC and music-video pipeline, in slices. This one holds the pieces below the
//! streaming code: the content-key cache, the seek-priority gate, the on-disk segment caches and licence acquisition.

pub mod cache;
pub mod errors;
pub mod keycache;
pub mod license;
pub mod priority;

#[cfg(test)]
mod tests;

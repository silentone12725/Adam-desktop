//! Port of `engine/utils/aacstream`, the AAC and music-video pipeline, in slices. This one holds the pieces below the
//! streaming code: the content-key cache, the seek-priority gate, the on-disk segment caches and licence acquisition.

pub mod cache;
pub mod direct;
pub mod download;
pub mod errors;
pub mod keycache;
pub mod license;
pub mod mvdec;
pub mod mvindex;
pub mod priority;
pub mod radio;
pub mod stream;

#[cfg(test)]
mod direct_tests;
#[cfg(test)]
mod download_tests;
#[cfg(test)]
mod mvindex_tests;
#[cfg(test)]
mod radio_start_tests;
#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod tests;

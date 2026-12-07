//! Port of `engine/core/fairplay`: the CBCS stream sources that download Apple's encrypted ALAC fMP4, decrypt each
//! fragment through the in-process key service (`bad-apple-drm`'s `serve_cbcs`) and patch it into the playable fMP4 the
//! player reads. Byte-exactness with Go matters here more than anywhere: this is the lossless path.

pub mod cbcs;
pub mod license;

#[cfg(test)]
mod cbcs_tests;
#[cfg(test)]
mod license_tests;

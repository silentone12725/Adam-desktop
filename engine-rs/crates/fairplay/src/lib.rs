//! Port of `engine/core/fairplay`: the CBCS stream sources that download Apple's encrypted ALAC fMP4, decrypt each
//! fragment through the in-process key service (`bad-apple-drm`'s `serve_cbcs`) and patch it into the playable fMP4 the
//! player reads. Byte-exactness with Go matters here more than anywhere: this is the lossless path.

pub mod cbcs;
pub mod license;

#[cfg(test)]
mod cbcs_tests;
#[cfg(test)]
mod license_tests;

/// Why a finished ALAC cache file is noise, or `None` when it holds real audio or cannot be read as fragments (an
/// unreadable file says nothing about its audio, so it is kept). FairPlay can answer a decrypt call with success under
/// the wrong key and the noise gets cached; this finds it, which also covers files cached by earlier builds.
pub fn cached_alac_noise(r: impl std::io::Read) -> Option<String> {
    match bad_apple_alacstream::scan_decrypted(r) {
        Err(e @ bad_apple_alacstream::DecryptError::Implausible(_)) => Some(e.to_string()),
        _ => None,
    }
}

//! `manager_resolve.go`: what a job resolves before it downloads.

use crate::job::{ExportCapabilities, ExportOptions};

/// `deriveCodecExt`: the codec label and the file extension for the capabilities.
pub fn derive_codec_ext(cap: &ExportCapabilities, opts: &ExportOptions) -> (&'static str, &'static str) {
    let (mut codec, mut ext) = ("aac", "m4a");
    if cap.video {
        (codec, ext) = ("mv", "mp4");
    } else if cap.atmos {
        codec = "atmos";
    } else if cap.lossless {
        codec = "alac";
    }
    if opts.convert_to_flac && cap.lossless && !cap.video {
        ext = "flac";
    }
    (codec, ext)
}

/// `deriveQuality`: the quality label, for templates and display.
pub fn derive_quality(cap: &ExportCapabilities, audio_traits: &[String]) -> &'static str {
    if cap.video {
        "MV"
    } else if cap.atmos {
        "Atmos"
    } else if cap.lossless {
        // Only the tier that was asked for: a hi-res track exported with the cap on is plain Lossless.
        if cap.hi_res && audio_traits.iter().any(|t| t == "hi-res-lossless") {
            "Hi-Res Lossless"
        } else {
            "Lossless"
        }
    } else {
        "AAC"
    }
}

/// `bitrateForCapabilities`: a conservative bytes-per-millisecond estimate.
pub fn bitrate_for_capabilities(cap: &ExportCapabilities) -> i64 {
    if cap.video {
        8_000_000 / 8_000 // ~1 MB/s
    } else if cap.atmos {
        768_000 / 8_000 // ~96 B/ms
    } else if cap.lossless {
        1_500_000 / 8_000 // ~188 B/ms
    } else {
        256_000 / 8_000 // ~32 B/ms
    }
}

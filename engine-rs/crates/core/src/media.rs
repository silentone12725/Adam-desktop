//! The `Provider` abstraction that decouples the engine from any one streaming service or DRM
//! system (port of `core/media`). A provider turns an opaque asset id into a [`Session`] of
//! ready-to-run streams; service authentication, catalog resolution, variant selection and key
//! acquisition stay inside it.

use std::sync::Arc;

use anyhow::Result;

use crate::context::Context;
use crate::pipeline::{Codec, Stream, StreamKind};

/// The publicly visible properties of a media item. No DRM material; safe to serialise.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    pub title: String,
    pub artist_name: String,
    pub album_name: String,
    pub duration_ms: i64,
    pub artwork_url: String,
    pub has_lyrics: bool,
}

/// How far a stream's declared length may differ from the catalog length before the stream's length
/// is reported instead. Smaller gaps are rounding and padding, not a real mismatch.
pub const DURATION_TOLERANCE_MS: i64 = 1000;

/// Picks the duration to report for an item: the catalog length, unless the opened stream declares a
/// length that differs by more than [`DURATION_TOLERANCE_MS`], in which case the stream's length is
/// the one the player will actually reach the end of. A stream length of 0 means unknown.
pub fn reconcile_duration_ms(catalog_ms: i64, stream_ms: i64) -> i64 {
    if stream_ms <= 0 {
        return catalog_ms;
    }
    if catalog_ms <= 0 {
        return stream_ms;
    }
    let d = stream_ms - catalog_ms;
    if !(-DURATION_TOLERANCE_MS..=DURATION_TOLERANCE_MS).contains(&d) {
        stream_ms
    } else {
        catalog_ms
    }
}

/// Lazily acquires any resources (connections, licences) and returns a stream ready to run.
pub type OpenFn = Arc<dyn Fn(&Context) -> Result<Stream> + Send + Sync>;

/// A single decodable track within a [`Session`]. `kind` and `codec` are set by the provider that
/// created it; callers never inspect them to route playback, they ask for the kind they want.
#[derive(Clone)]
pub struct Track {
    pub kind: StreamKind,
    pub codec: Codec,
    /// MSE codec string from the HLS `CODECS=` attribute (e.g. "avc1.640028").
    pub codec_string: String,
    /// Optional; meaningful only for lossless audio.
    pub sample_rate: u32,
    /// Optional; meaningful only for lossless audio.
    pub bit_depth: u32,
    /// Average bit rate in bits/s (0 = unknown).
    pub bit_rate: u32,
    /// Number of audio channels (0 = unknown).
    pub channel_count: u32,
    /// MIME type plus codec parameter, e.g. `audio/mp4; codecs="mp4a.40.2"`.
    pub codec_mime_type: String,
    /// "binaural", "binaural-lossless" or empty (normal stereo).
    pub spatial_audio: String,
    pub open: OpenFn,
}

/// The result of a successful [`Provider::open`]: the item's metadata and its available tracks.
#[derive(Clone, Default)]
pub struct Session {
    /// "song", "mv", "podcast", "radio", ...
    pub kind: String,
    pub metadata: Metadata,
    pub tracks: Vec<Track>,
    /// Available video variant heights from the HLS master (MV only).
    pub video_heights: Vec<i32>,
    /// The progressive CDN URL for the video (MV only). Empty for other sessions.
    pub mv_progressive_url: String,
    /// The auth token sent as a `downloadKey` cookie to the CDN, which uses it for server-side
    /// decryption authorisation. Empty for non-MV sessions and when the wrapper returned no key.
    /// Never serialised: not key material, but treated as auth material.
    pub mv_download_key: String,
}

/// The parameters providers use to locate and open a media item; not every provider uses every field.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OpenRequest {
    pub asset_id: String,
    pub storefront: String,
    /// Service bearer token (no "Bearer " prefix).
    pub token: String,
    /// Apple Media User Token; ignored by non-Apple providers.
    pub mut_: String,
    pub language: String,

    // Quality and capability hints: providers pick the best match they support.
    pub lossless: bool,
    /// True = hi-res ALAC permitted when `lossless` is set; false = cap at 44100/16-bit.
    pub hi_res: bool,
    pub atmos: bool,
    /// The engine's own player will play this, so Atmos must end up as something it can read.
    pub player_renders: bool,
    /// Request a music video if available.
    pub video: bool,

    // MV variant selection hints.
    pub mv_max_height: i32,
    pub mv_audio_priorities: Vec<String>,
}

/// Converts an opaque asset id into a media [`Session`]. Implementations must be safe to call
/// concurrently.
pub trait Provider: Send + Sync {
    fn open(&self, ctx: &Context, req: &OpenRequest) -> Result<Session>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_duration() {
        for (name, catalog, stream, want) in [
            ("stream unknown keeps the catalog length", 200000, 0, 200000),
            ("no catalog length takes the stream's", 0, 187500, 187500),
            ("same length", 200000, 200000, 200000),
            (
                "padding inside the tolerance keeps the catalog length",
                200000,
                200900,
                200000,
            ),
            (
                "exactly at the tolerance keeps the catalog length",
                200000,
                199000,
                200000,
            ),
            ("shorter stream wins", 200000, 187000, 187000),
            ("longer stream wins", 200000, 214500, 214500),
            ("preview-length stream wins", 214000, 30000, 30000),
        ] {
            assert_eq!(reconcile_duration_ms(catalog, stream), want, "{name}");
        }
    }

    #[test]
    fn negative_stream_length_counts_as_unknown() {
        assert_eq!(reconcile_duration_ms(5000, -1), 5000);
    }
}

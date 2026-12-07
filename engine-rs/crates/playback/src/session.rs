//! `session.go`: the public session descriptor and the private context bound to it.

use std::collections::HashMap;
use std::time::Instant;

use bad_apple_core::pipeline::{Stream, StreamKind};
use serde::Serialize;

fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}

fn no_heights(v: &[i32]) -> bool {
    v.is_empty()
}

/// What a session can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Capabilities {
    pub audio: bool,
    pub video: bool,
    pub lyrics: bool,
    /// True when the audio stream supports a `?t=` restart.
    pub seekable: bool,
    /// The fMP4 codec string for the MSE `SourceBuffer` (music videos only).
    #[serde(rename = "videoCodec")]
    pub video_codec: String,
}

/// The stream URLs of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Streams {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub audio: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub video: String,
}

/// `Session`: the public session descriptor returned to API clients. It holds no DRM material and serialises as the Go
/// struct does (same names, same order, the same fields left out when empty).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Session {
    #[serde(rename = "sessionId")]
    pub id: String,
    #[serde(rename = "assetId")]
    pub asset_id: String,
    pub storefront: String,
    /// "song" or "mv".
    #[serde(rename = "type")]
    pub kind: String,

    #[serde(skip_serializing_if = "String::is_empty")]
    pub codec: String,
    #[serde(rename = "sampleRate", skip_serializing_if = "is_zero_u32")]
    pub sample_rate: u32,
    #[serde(rename = "bitDepth", skip_serializing_if = "is_zero_u32")]
    pub bit_depth: u32,
    #[serde(rename = "bitRate", skip_serializing_if = "is_zero_u32")]
    pub bit_rate: u32,
    #[serde(rename = "channelCount", skip_serializing_if = "is_zero_u32")]
    pub channel_count: u32,
    #[serde(rename = "codecMimeType", skip_serializing_if = "String::is_empty")]
    pub codec_mime_type: String,
    /// "binaural" or "binaural-lossless".
    #[serde(rename = "spatialAudio", skip_serializing_if = "String::is_empty")]
    pub spatial_audio: String,

    pub capabilities: Capabilities,
    pub streams: Streams,

    pub title: String,
    #[serde(rename = "artistName")]
    pub artist_name: String,
    #[serde(rename = "albumName", skip_serializing_if = "String::is_empty")]
    pub album_name: String,
    #[serde(rename = "durationMs")]
    pub duration_ms: i64,
    #[serde(rename = "artworkUrl")]
    pub artwork_url: String,

    /// Available H.264 heights from the HLS master (music videos only).
    #[serde(rename = "videoHeights", skip_serializing_if = "no_heights")]
    pub video_heights: Vec<i32>,
    /// The requested maximum height for this music-video session.
    #[serde(rename = "mvMaxHeight", skip_serializing_if = "is_zero_i32")]
    pub mv_max_height: i32,

    #[serde(rename = "expiresIn")]
    pub expires_in: i64,
}

fn is_zero_i32(n: &i32) -> bool {
    *n == 0
}

/// `playContext`: the private engine state bound to one session. Kept apart from the [`Session`] so a lease refresh can
/// replace it (rebuilding source and decryptor) while the client's session ID stays the same.
pub(crate) struct PlayContext {
    pub streams: std::sync::Arc<HashMap<StreamKind, Stream>>,
    pub expiry: Instant,
    #[allow(dead_code)]
    pub mv_progressive_url: String,
    #[allow(dead_code)]
    pub mv_download_key: String,
    #[allow(dead_code)]
    pub mv_fetched_at: Instant,
}

//! The seam to the FairPlay layer (`engine/core/fairplay`), which is ported with the DRM crates. The provider
//! only needs what these traits name: a licence for an encrypted playlist, the sources that read a playlist's
//! segments, and the CBCS key warm-up.

use std::io::{Read, Write};
use std::sync::Arc;

use anyhow::Result;
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{Decryptor, Source};
use bad_apple_hls::{CbcsMedia, Media};

/// `fairplay.LicenseRequest`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LicenseRequest {
    pub asset_id: String,
    pub kid_base64: String,
    pub uri_prefix: String,
    pub token: String,
    pub media_user_token: String,
}

/// `fairplay.ErrLicenceRefused`: the licence server refused the key. A video that fails with it is retried on a
/// lower tier; look for it with [`bad_apple_core::is`].
#[derive(Debug)]
pub struct LicenceRefused;

impl std::fmt::Display for LicenceRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("licence refused")
    }
}

impl std::error::Error for LicenceRefused {}

/// A connection to the in-process DRM backend's CBCS service (`net.Conn`).
pub trait Conn: Read + Write + Send {}

/// `fairplay.CBCSDialer`: opens a FairPlay decryption connection for each stream attempt.
pub trait CbcsDialer: Send + Sync {
    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn Conn>>;
}

/// What the Apple provider uses of the FairPlay package.
pub trait FairPlay: Send + Sync {
    /// `LicenseProvider.Open`: acquires the licence for an encrypted media playlist and returns its decryptor.
    fn open_license(&self, ctx: &Context, req: &LicenseRequest) -> Result<Arc<dyn Decryptor>>;
    /// `PassthroughDecryptor`: for a playlist with no content-level encryption.
    fn passthrough_decryptor(&self) -> Arc<dyn Decryptor>;
    /// `HLSSeekableSource`: a seekable source over the media playlist's segments.
    fn hls_seekable_source(&self, med: &Media) -> Arc<dyn Source>;
    /// `HLSMVVideoSource`: the same for a music video's video track, with its own cache.
    fn hls_mv_video_source(&self, med: &Media) -> Arc<dyn Source>;
    /// `CBCSSeekableSource`: a seekable source that decrypts a CBCS file through `dialer`.
    fn cbcs_seekable_source(
        &self,
        asset_id: &str,
        dialer: &Arc<dyn CbcsDialer>,
        media: &CbcsMedia,
        duration_ms: i64,
    ) -> Arc<dyn Source>;
    /// `WarmCBCSKey`: opens a throwaway connection so the key is cached before the stream needs it. Blocks, so the
    /// provider calls it on a thread of its own.
    fn warm_cbcs_key(&self, dialer: &Arc<dyn CbcsDialer>, asset_id: &str, key_uri: &str);
    /// `FirstAudioKeyURI`: the track's own content key (the first one that is not the shared prefetch key), or "".
    fn first_audio_key_uri(&self, key_uris: &[String]) -> String;
}

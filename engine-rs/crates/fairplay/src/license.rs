//! `license.go`: the DRM adapter for the HLS streams.
//!
//! * [`LicenseProvider`] turns the key metadata of an encrypted media playlist into a [`Decryptor`]. The decryptor is the
//!   only type in the engine that holds content-key bytes: they enter it through [`LicenseProvider::open`] and go straight
//!   to `DecryptMP4Streaming`; they are never stored, logged or handed to a caller.
//! * The HLS sources build the [`Source`]s that download a playlist's segments. They live here because `utils/aacstream` is
//!   the authorised segment downloader and, outside the server, this is the only crate that may import it.
//!
//! The provider seam of `bad-apple-apple` (`FairPlay`) is implemented where both crates are known (the server), by calling these.

use std::io::{Read, Write};
use std::sync::Arc;

use anyhow::Result;
use bad_apple_core::context::{Context, CtxError};
use bad_apple_core::pipeline::Decryptor;
use bad_apple_core::pipeline::{DirectInfo, DirectSeekable, SeekableSource, SegmentTimingSource, Source};
use bad_apple_core::tracer::Tracer;
use bad_apple_core::{NetError, UnexpectedEof};
use bad_apple_hls::Media;
use bad_apple_streams::aacstream::direct::{DirectPlan, direct_unsupported, plan_direct_seek};
use bad_apple_streams::aacstream::download::{download_mv_segments_streaming, download_segments_parallel};
use bad_apple_streams::aacstream::license::{KeyRequest, acquire_key, invalidate_key, warm_license_pool as warm_pool};
use bad_apple_streams::aacstream::stream::{decrypt_mp4_streaming, passthrough_streaming};

/// `WarmLicensePool`: opens a TLS connection to Apple's FairPlay licence server ahead of time so the first
/// `AcquireKey` skips the handshake. Call once at engine start from a thread of its own.
pub fn warm_license_pool(ctx: &Context) {
    warm_pool(ctx);
}

/// `LicenseRequest`: the key metadata of an encrypted HLS media playlist. Every field comes from the playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LicenseRequest {
    /// The Apple Music asset ID the licence request body needs.
    pub asset_id: String,
    /// The base64 key ID from the `EXT-X-KEY` URI (after the comma).
    pub kid_base64: String,
    /// The KSM URI prefix from the `EXT-X-KEY` URI (before the comma).
    pub uri_prefix: String,
    /// The bearer token, without `Bearer `.
    pub token: String,
    pub media_user_token: String,
}

/// `LicenseProvider`: acquires a [`Decryptor`] for one encrypted stream.
pub trait LicenseProvider: Send + Sync {
    fn open(&self, ctx: &Context, req: &LicenseRequest) -> Result<Arc<dyn Decryptor>>;
}

/// `fairplay.ErrLicenceRefused`: the licence server refused a key. Look for it with [`bad_apple_core::is`].
pub use bad_apple_core::LicenceRefused;

/// `New`: the default provider, backed by `utils/aacstream`.
pub fn new_provider() -> Arc<dyn LicenseProvider> {
    Arc::new(FpLicenseProvider)
}

struct FpLicenseProvider;

impl LicenseProvider for FpLicenseProvider {
    fn open(&self, ctx: &Context, req: &LicenseRequest) -> Result<Arc<dyn Decryptor>> {
        let tr = Tracer::from_context(ctx);
        tr.record_license_start();
        let key = acquire_key(
            ctx,
            &KeyRequest {
                adam_id: &req.asset_id,
                kid_base64: &req.kid_base64,
                uri_prefix: &req.uri_prefix,
                token: &req.token,
                media_user_token: &req.media_user_token,
            },
            false,
        );
        tr.record_license_end();
        let key = key.map_err(|e| bad_apple_core::wrap("fairplay licence", e))?;
        Ok(Arc::new(FairplayDecryptor {
            key: key.key,
            iv: key.iv,
            kid: req.kid_base64.clone(),
            uri_prefix: req.uri_prefix.clone(),
        }))
    }
}

/// `fairplayDecryptor`: the ONLY type in the engine that holds key bytes. Callers receive it only as a [`Decryptor`].
pub struct FairplayDecryptor {
    key: Vec<u8>,
    #[allow(dead_code)]
    iv: Vec<u8>,
    kid: String,
    uri_prefix: String,
}

impl FairplayDecryptor {
    /// A decryptor over a key held directly (tests; production gets one from [`LicenseProvider::open`]).
    pub fn with_key(key: Vec<u8>, iv: Vec<u8>, kid: &str, uri_prefix: &str) -> FairplayDecryptor {
        FairplayDecryptor {
            key,
            iv,
            kid: kid.to_owned(),
            uri_prefix: uri_prefix.to_owned(),
        }
    }
}

impl Drop for FairplayDecryptor {
    fn drop(&mut self) {
        // Best effort: a plain write the optimiser may drop is not a guarantee, but it keeps the key out of freed
        // memory in the ordinary case.
        self.key.iter_mut().for_each(|b| *b = 0);
    }
}

impl Decryptor for FairplayDecryptor {
    fn decrypt(&self, ctx: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
        let res = decrypt_mp4_streaming(ctx, r, &self.key, w);
        if let Err(e) = &res
            && !self.kid.is_empty()
            && should_evict_key(ctx, Some(e))
        {
            // Evict the stale cached key so the next session `open` negotiates again, as Android's
            // `fetchKeyData(forceRefresh=true)` does after a decrypt failure.
            invalidate_key(&self.kid, &self.uri_prefix);
        }
        res
    }
}

/// `shouldEvictKey`: whether a decrypt failure may mean a stale key. A cancelled request (the user skipped) or a closed
/// downstream pipe is not a key problem, and evicting on those would force a licence round trip on every skip. A
/// download cut short or a dropped connection says nothing about the key either; only an error from decrypting does.
pub fn should_evict_key(ctx: &Context, err: Option<&anyhow::Error>) -> bool {
    let Some(err) = err else { return false };
    if ctx.err().is_some() {
        return false;
    }
    !(bad_apple_core::is::<CtxError>(err)
        || bad_apple_core::is::<UnexpectedEof>(err)
        || bad_apple_core::is::<NetError>(err)
        || bad_apple_core::has_io_kind(
            err,
            &[std::io::ErrorKind::BrokenPipe, std::io::ErrorKind::UnexpectedEof],
        ))
}

// ── HLS segment sources ──

/// How many segments the audio sources download at once.
const AUDIO_CONCURRENCY: usize = 3;
/// How many connections the music-video source keeps open (the downloader clamps this to its own lookahead).
const MV_PREFETCH: usize = 5;

struct HlsSource {
    urls: Vec<String>,
}

impl Source for HlsSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        download_segments_parallel(ctx, &self.urls, w, AUDIO_CONCURRENCY)
    }
}

/// `HLSSeekableSource`: a seekable source over a whole media playlist. It keeps the playlist, so a seek recomputes the URL
/// list for any time.
pub fn hls_seekable_source(med: &Media) -> Arc<dyn Source> {
    Arc::new(HlsSeekable { media: med.clone() })
}

struct HlsSeekable {
    media: Media,
}

impl Source for HlsSeekable {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        download_segments_parallel(ctx, &self.media.all_urls(), w, AUDIO_CONCURRENCY)
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }
}

impl SeekableSource for HlsSeekable {
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        let (urls, actual) = self.media.urls_from(start_sec);
        (Arc::new(HlsSource { urls }), actual)
    }
}

/// `HLSMVVideoSource`: a seekable source for a music video's video playlist, using the separate MV segment cache (larger,
/// independently switchable).
pub fn hls_mv_video_source(med: &Media) -> Arc<dyn Source> {
    Arc::new(HlsMvVideo { media: med.clone() })
}

struct HlsMvVideo {
    media: Media,
}

impl Source for HlsMvVideo {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        download_mv_segments_streaming(ctx, &self.media.all_urls(), w, MV_PREFETCH)
    }

    fn as_seekable(&self) -> Option<&dyn SeekableSource> {
        Some(self)
    }
}

impl SeekableSource for HlsMvVideo {
    /// No step back: FFmpeg resets timestamps from 0 at each HLS segment boundary, so no overlap context is needed.
    fn source_from(&self, start_sec: f64) -> (Arc<dyn Source>, f64) {
        let (urls, actual) = self.media.urls_from_exact(start_sec);
        (Arc::new(HlsMvVideoRaw { urls }), actual)
    }

    fn as_segment_timing(&self) -> Option<&dyn SegmentTimingSource> {
        Some(self)
    }

    fn as_direct(&self) -> Option<&dyn DirectSeekable> {
        Some(self)
    }
}

impl SegmentTimingSource for HlsMvVideo {
    fn segment_timings(&self) -> Vec<f64> {
        self.media.cumulative_segment_times()
    }
}

impl DirectSeekable for HlsMvVideo {
    /// Plans a fragment-level seek: only the fragment holding `start_sec` and everything after it is fetched, not the whole
    /// segment that contains it.
    fn direct_source_from(&self, ctx: &Context, start_sec: f64) -> Result<(Arc<dyn Source>, DirectInfo)> {
        let m = &self.media;
        let Some((idx, seg_start)) = m.segment_for(start_sec).filter(|_| !m.init_url.is_empty()) else {
            return Err(direct_unsupported());
        };
        let plan = plan_direct_seek(
            ctx,
            &m.init_url,
            &m.segment_urls[idx],
            m.segment_urls[idx + 1..].to_vec(),
            start_sec - seg_start,
        )?;
        // The raw timeline sits at a constant offset from the playlist's (10.000 s for Apple's music videos): measured from
        // the segment's own first fragment, to the millisecond.
        let base = ((plan.raw_seg_start - seg_start) * 1000.0).round() / 1000.0;
        let info = DirectInfo {
            start_sec: plan.raw_frag_start - base,
            ts_offset: -base,
        };
        Ok((Arc::new(PlanSource(plan)), info))
    }
}

struct PlanSource(DirectPlan);

impl Source for PlanSource {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        self.0.stream(ctx, w)
    }
}

struct HlsMvVideoRaw {
    urls: Vec<String>,
}

impl Source for HlsMvVideoRaw {
    fn stream(&self, ctx: &Context, w: &mut dyn Write) -> Result<()> {
        download_mv_segments_streaming(ctx, &self.urls, w, MV_PREFETCH)
    }
}

// ── passthrough (clear AAC) ──

/// `PassthroughDecryptor`: strips the `pssh` box from the init segment and copies every fragment unchanged. For AAC that
/// Apple's CDN serves without content-level encryption.
pub fn passthrough_decryptor() -> Arc<dyn Decryptor> {
    Arc::new(PassthroughDecryptor)
}

struct PassthroughDecryptor;

impl Decryptor for PassthroughDecryptor {
    fn decrypt(&self, ctx: &Context, r: &mut dyn Read, w: &mut dyn Write) -> Result<()> {
        passthrough_streaming(ctx, r, w)
    }
}

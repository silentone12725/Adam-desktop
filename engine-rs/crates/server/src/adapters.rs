//! The seams between crates: what the Apple provider needs of the FairPlay package and of the DRM manager, and what exports
//! need of the disk cache.

use std::sync::Arc;

use anyhow::Result;
use bad_apple_apple::AccountTokenSource;
use bad_apple_apple::fairplay::{FairPlay, LicenseRequest as AppleLicenseRequest};
use bad_apple_core::cbcs::CbcsDialer;
use bad_apple_core::context::Context;
use bad_apple_core::pipeline::{Decryptor, Source};
use bad_apple_diskcache::Cache;
use bad_apple_drm::backend::DrmProvider;
use bad_apple_drm::manager::DrmManager;
use bad_apple_export::AudioCache;
use bad_apple_fairplay::cbcs::{CbcsEnv, cbcs_seekable_source, first_audio_key_uri, warm_cbcs_key};
use bad_apple_fairplay::license::{
    LicenseRequest, hls_mv_video_source, hls_seekable_source, new_provider, passthrough_decryptor,
};
use bad_apple_hls::{CbcsMedia, Media};
use bad_apple_http::HttpStream;

/// `core/fairplay` as the Apple provider sees it.
pub struct FairPlayAdapter {
    licenses: Arc<dyn bad_apple_fairplay::license::LicenseProvider>,
    http: Arc<dyn HttpStream>,
}

impl FairPlayAdapter {
    pub fn new() -> FairPlayAdapter {
        FairPlayAdapter {
            licenses: new_provider(),
            http: Arc::new(bad_apple_http::Client::streaming()),
        }
    }
}

impl Default for FairPlayAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl FairPlay for FairPlayAdapter {
    fn open_license(&self, ctx: &Context, req: &AppleLicenseRequest) -> Result<Arc<dyn Decryptor>> {
        self.licenses.open(
            ctx,
            &LicenseRequest {
                asset_id: req.asset_id.clone(),
                kid_base64: req.kid_base64.clone(),
                uri_prefix: req.uri_prefix.clone(),
                token: req.token.clone(),
                media_user_token: req.media_user_token.clone(),
            },
        )
    }

    fn passthrough_decryptor(&self) -> Arc<dyn Decryptor> {
        passthrough_decryptor()
    }

    fn hls_seekable_source(&self, med: &Media) -> Arc<dyn Source> {
        hls_seekable_source(med)
    }

    fn hls_mv_video_source(&self, med: &Media) -> Arc<dyn Source> {
        hls_mv_video_source(med)
    }

    fn cbcs_seekable_source(
        &self,
        asset_id: &str,
        dialer: &Arc<dyn CbcsDialer>,
        media: &CbcsMedia,
        duration_ms: i64,
    ) -> Arc<dyn Source> {
        let env = CbcsEnv {
            dialer: dialer.clone(),
            http: self.http.clone(),
        };
        Arc::new(cbcs_seekable_source(env, asset_id, media, duration_ms))
    }

    fn warm_cbcs_key(&self, dialer: &Arc<dyn CbcsDialer>, asset_id: &str, key_uri: &str) {
        warm_cbcs_key(&Context::background(), Some(dialer), asset_id, key_uri);
    }

    fn first_audio_key_uri(&self, key_uris: &[String]) -> String {
        first_audio_key_uri(key_uris)
    }
}

/// `drmAccountAdapter`: the DRM manager as the provider's account token source.
pub struct DrmAccountAdapter {
    pub dm: Arc<DrmManager>,
    /// `APIServer.musicUserToken`: the in-memory MusicKit token pushed by the renderer, then the session's.
    pub get_mut: Arc<dyn Fn() -> String + Send + Sync>,
}

impl AccountTokenSource for DrmAccountAdapter {
    fn music_token(&self, ctx: &Context) -> Result<(String, String)> {
        let account = self.dm.get_account(ctx);
        // Prefer the in-memory MusicKit token (pushed by the renderer at startup).
        let mut_ = (self.get_mut)();
        if !mut_.is_empty() {
            return account.map(|a| (a.dev_token, mut_));
        }
        account.map(|a| (a.dev_token, a.music_token))
    }

    fn progressive_mv_url(&self, ctx: &Context, adam_id: u64) -> Result<(String, String)> {
        self.dm.get_progressive_mv_url(ctx, adam_id)
    }

    fn decrypt_itun_samples(&self, ctx: &Context, adam_id: u64, samples: &[Vec<u8>]) -> Result<Vec<Vec<u8>>> {
        self.dm.decrypt_itun_samples(ctx, adam_id, samples)
    }

    fn hls_url(&self, ctx: &Context, adam_id: u64) -> Option<Result<String>> {
        Some(self.dm.get_m3u8(ctx, adam_id))
    }
}

/// `diskAudioCache`: the disk cache as exports reuse it: a file path, and a reader on a download that is still running, only
/// while its writer is active.
pub struct DiskAudioCache(pub Cache);

impl AudioCache for DiskAudioCache {
    fn path(&self, asset_id: &str, qualifier: &str) -> Option<String> {
        self.0
            .path(asset_id, qualifier)
            .map(|p| p.to_string_lossy().into_owned())
    }

    fn tail_reader(&self, asset_id: &str, qualifier: &str) -> Option<Box<dyn std::io::Read + Send>> {
        let spw = self.0.get_streaming(asset_id, qualifier)?;
        let r = spw.new_reader_if_active()?;
        Some(Box::new(r))
    }
}

/// The DRM manager as the CBCS dialer: it starts the backend when a session exists, then opens an in-process pipe.
pub struct DrmDialer(pub Arc<DrmManager>);

impl CbcsDialer for DrmDialer {
    fn dial_cbcs(&self, ctx: &Context) -> Result<Box<dyn bad_apple_core::cbcs::Conn>> {
        self.0.dial_cbcs(ctx)
    }

    fn in_process(&self) -> bool {
        self.0.in_process()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_tail_exists_only_while_a_playback_download_is_running() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dc = Cache::new(dir.path()).expect("cache");
        let a = DiskAudioCache(dc.clone());
        assert!(
            a.tail_reader("1", "aac").is_none(),
            "tail reported with no in-progress download"
        );
        let sw = dc.begin_streaming_put("1", "aac").expect("put").expect("writer");
        sw.write(b"hello ").expect("write");
        let mut r = a
            .tail_reader("1", "aac")
            .expect("no tail while the playback download is in progress");
        assert!(
            a.tail_reader("1", "alac").is_none(),
            "tail reported for a different qualifier"
        );
        let h = std::thread::spawn(move || {
            let mut b = Vec::new();
            r.read_to_end(&mut b).expect("tail read");
            b
        });
        sw.write(b"world").expect("write");
        sw.commit().expect("commit");
        assert_eq!(h.join().expect("thread"), b"hello world");
        assert!(a.path("1", "aac").is_some(), "committed entry not visible via path");
        assert!(a.tail_reader("1", "aac").is_none(), "tail still reported after commit");
    }

    #[test]
    fn a_tail_errors_when_the_producer_discards() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dc = Cache::new(dir.path()).expect("cache");
        let a = DiskAudioCache(dc.clone());
        let sw = dc.begin_streaming_put("1", "aac").expect("put").expect("writer");
        sw.write(b"partial").expect("write");
        let mut r = a.tail_reader("1", "aac").expect("tail");
        sw.discard();
        let mut b = Vec::new();
        assert!(
            r.read_to_end(&mut b).is_err(),
            "tail read succeeded after the producer discarded"
        );
    }

    #[test]
    fn the_session_adapter_passes_the_managers_refusals_through() {
        let dir = tempfile::tempdir().unwrap();
        let dm = crate::testutil::drm_manager(dir.path());
        let adapter = DrmAccountAdapter {
            dm,
            get_mut: Arc::new(|| "from-the-web".to_owned()),
        };
        let ctx = Context::background();
        // Signed out, the web player's token alone is not an account.
        assert!(adapter.music_token(&ctx).is_err());
        // The backend behind it has none of these: its errors come through.
        assert!(adapter.progressive_mv_url(&ctx, 1).is_err());
        assert!(adapter.decrypt_itun_samples(&ctx, 1, &[]).is_err());
        assert!(adapter.hls_url(&ctx, 1).is_some_and(|r| r.is_err()));
    }

    #[test]
    fn the_fairplay_adapter_builds_sources_without_fetching_anything() {
        let a = FairPlayAdapter::default();
        let _ = a.passthrough_decryptor();
        let med = Media::default();
        let _ = (a.hls_seekable_source(&med), a.hls_mv_video_source(&med));
        struct Dead;
        impl CbcsDialer for Dead {
            fn dial_cbcs(&self, _: &Context) -> Result<Box<dyn bad_apple_core::cbcs::Conn>> {
                anyhow::bail!("no service")
            }
        }
        let dialer: Arc<dyn CbcsDialer> = Arc::new(Dead);
        let src = a.cbcs_seekable_source("1", &dialer, &CbcsMedia::default(), 1000);
        assert!(src.as_seekable().is_some() && src.as_resumable().is_some());
        a.warm_cbcs_key(&dialer, "1", "skd://x"); // a refused dial is not an error
        assert_eq!(a.first_audio_key_uri(&["skd://a".to_owned()]), "skd://a");
    }
}

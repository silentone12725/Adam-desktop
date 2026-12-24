use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use bad_apple_ampapi::Api;
use bad_apple_core::context::Context;
use bad_apple_core::media::{self, Metadata, OpenFn, OpenRequest, Provider, Session, Track};
use bad_apple_core::pipeline::{self, Codec, Stream, StreamKind};
use bad_apple_core::safehttp::redact_url;
use bad_apple_core::tracer::Tracer;
use bad_apple_core::{goparse, mvlabel, vlog, wrap};
use bad_apple_hls::{Master, Variant};
use bad_apple_http::{HttpClient, HttpGet};

use crate::fairplay::{CbcsDialer, FairPlay, LicenceRefused, LicenseRequest};
use crate::faststart::{Entry as FastStartEntry, FastStart};
use crate::webplayback;

/// The DRM family and bitrate of a webplayback asset, `"<id>:<enc><bitrate>"` where enc is `ctrp` (CTR/Widevine),
/// `cbcp` (CBCS/FairPlay) or `ibhp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetFlavor(pub &'static str);

impl AssetFlavor {
    /// 256 kbps AAC-LC, CTR/Widevine: `EXT-X-KEY URI="data:;base64,[kid]"`.
    pub const CTR256: AssetFlavor = AssetFlavor("28:ctrp256");
    /// 64 kbps AAC-LC, CTR/Widevine.
    pub const CTR64: AssetFlavor = AssetFlavor("32:ctrp64");
    /// 256 kbps AAC-LC, CBCS/FairPlay: `EXT-X-KEY URI="skd://itunes.apple.com/..."`.
    pub const CBCS256: AssetFlavor = AssetFlavor("30:cbcp256");
    /// 64 kbps AAC-LC, CBCS/FairPlay.
    pub const CBCS64: AssetFlavor = AssetFlavor("34:cbcp64");
}

/// Supplies iTunes-style auth tokens and native API calls from the Android DRM backend. It is satisfied by the DRM
/// manager through a thin adapter in the server.
pub trait AccountTokenSource: Send + Sync {
    /// `(devToken, musicToken)` from the Android DRM session.
    fn music_token(&self, ctx: &Context) -> Result<(String, String)>;
    /// A progressive video URL and its downloadKey (base64 FairPlay token; empty if not available) for `adam_id`.
    /// The in-process wrapper has no such call, so the native backend answers with an error.
    fn progressive_mv_url(&self, ctx: &Context, adam_id: u64) -> Result<(String, String)>;
    /// Decrypts itun-encrypted samples. The native backend does not support it.
    fn decrypt_itun_samples(&self, ctx: &Context, adam_id: u64, samples: &[Vec<u8>]) -> Result<Vec<Vec<u8>>>;
    /// The optional `HLSURLSource` of Go: the HLS master playlist the device library gets for a track. For hi-res
    /// lossless tracks it can list renditions above 48 kHz that the catalog master leaves out. `None` (the default): the
    /// source cannot give one and is not asked.
    fn hls_url(&self, _ctx: &Context, _adam_id: u64) -> Option<Result<String>> {
        None
    }
}

/// What `NewProviderWithCBCS`'s options set in Go: `WithALACMax` and `WithDeviceHLS`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProviderOptions {
    /// Highest ALAC sample rate to choose (the `alac-max` setting); 0 means no bound.
    pub alac_max: i64,
    /// Ask the device library for the master playlist of hi-res lossless tracks (`get-m3u8-from-device`).
    pub device_hls: bool,
    /// ... of every lossless track, not only those with the hi-res-lossless trait (`get-m3u8-mode all`).
    pub device_hls_all: bool,
}

/// [`new_provider_with_cbcs`] with the options and, when `fast` is given, the fast-start cache.
pub fn new_provider_with_options(
    http: Arc<dyn HttpClient>,
    fairplay: Arc<dyn FairPlay>,
    dialer: Option<Arc<dyn CbcsDialer>>,
    acct: Option<Arc<dyn AccountTokenSource>>,
    fast: Option<Arc<FastStart>>,
    opts: ProviderOptions,
) -> Arc<dyn Provider> {
    let mut p = AppleMusicProvider::new(http, fairplay, dialer, acct).with_options(opts);
    if let Some(f) = fast {
        p = p.with_fast_start(f);
    }
    Arc::new(p)
}

/// [`new_provider_with_options`] whose Atmos tracks are rendered to binaural stereo by `spatial` when it has a renderer.
pub fn new_provider_with_spatial(
    http: Arc<dyn HttpClient>,
    fairplay: Arc<dyn FairPlay>,
    dialer: Option<Arc<dyn CbcsDialer>>,
    acct: Option<Arc<dyn AccountTokenSource>>,
    fast: Option<Arc<FastStart>>,
    opts: ProviderOptions,
    spatial: Arc<dyn crate::SpatialRenderer>,
) -> Arc<dyn Provider> {
    let mut p = AppleMusicProvider::new(http, fairplay, dialer, acct)
        .with_options(opts)
        .with_spatial(spatial);
    if let Some(f) = fast {
        p = p.with_fast_start(f);
    }
    Arc::new(p)
}

/// `hls.OpenMaster`, replaceable by a test.
pub(crate) type OpenMasterFn = Arc<dyn Fn(&Context, &str) -> Result<Master> + Send + Sync>;

/// `NewProviderWithCBCS`: a provider with CBCS/FairPlay decryption enabled for ALAC and Atmos tracks. `dialer`
/// opens a decryption connection per stream attempt (`None`: ALAC and Atmos requests fail). `acct` is optional.
pub fn new_provider_with_cbcs(
    http: Arc<dyn HttpClient>,
    fairplay: Arc<dyn FairPlay>,
    dialer: Option<Arc<dyn CbcsDialer>>,
    acct: Option<Arc<dyn AccountTokenSource>>,
) -> Arc<dyn Provider> {
    Arc::new(AppleMusicProvider::new(http, fairplay, dialer, acct))
}

/// [`new_provider_with_cbcs`] with the fast-start cache.
pub fn new_provider_with_fast_start(
    http: Arc<dyn HttpClient>,
    fairplay: Arc<dyn FairPlay>,
    dialer: Option<Arc<dyn CbcsDialer>>,
    acct: Option<Arc<dyn AccountTokenSource>>,
    fast: Arc<FastStart>,
) -> Arc<dyn Provider> {
    Arc::new(AppleMusicProvider::new(http, fairplay, dialer, acct).with_fast_start(fast))
}

pub struct AppleMusicProvider {
    http: Arc<dyn HttpClient>,
    api: Api,
    fp: Arc<dyn FairPlay>,
    dialer: Option<Arc<dyn CbcsDialer>>,
    acct: Option<Arc<dyn AccountTokenSource>>,
    /// What resolving a song came to, kept so a replay starts without the lookups; `None` resolves every time.
    pub(crate) fast: Option<Arc<FastStart>>,
    pub(crate) opts: ProviderOptions,
    /// Renders Atmos to binaural stereo; `None` leaves Atmos as EC-3.
    pub(crate) spatial: Option<Arc<dyn crate::SpatialRenderer>>,
    /// `hls.OpenMaster`; replaced in tests.
    pub(crate) open_master: Option<OpenMasterFn>,
    /// `os.Getenv`, replaceable by a test (the standard library has no safe way to set a variable).
    pub(crate) getenv: fn(&str) -> Option<String>,
}

impl AppleMusicProvider {
    pub fn new(
        http: Arc<dyn HttpClient>,
        fp: Arc<dyn FairPlay>,
        dialer: Option<Arc<dyn CbcsDialer>>,
        acct: Option<Arc<dyn AccountTokenSource>>,
    ) -> AppleMusicProvider {
        let get: Arc<dyn HttpGet> = http.clone();
        AppleMusicProvider {
            http,
            api: Api::new(get),
            fp,
            dialer,
            acct,
            fast: None,
            opts: ProviderOptions::default(),
            spatial: None,
            open_master: None,
            getenv: |k| std::env::var(k).ok(),
        }
    }

    pub fn with_options(mut self, opts: ProviderOptions) -> AppleMusicProvider {
        self.opts = opts;
        self
    }

    /// Renders Atmos tracks through `spatial`.
    pub fn with_spatial(mut self, spatial: Arc<dyn crate::SpatialRenderer>) -> AppleMusicProvider {
        self.spatial = Some(spatial);
        self
    }

    /// The master playlist to choose the ALAC rendition from. It is the catalog master unless the user wants hi-res, the
    /// track is hi-res lossless (or the lookup is on for every track), the catalog master lists nothing above 48 kHz, and
    /// the device library answers with a playlist that does: Apple's own client reads that playlist, and the catalog one can
    /// lack the top tier. Any failure keeps the catalog master, so a lookup never blocks playback.
    pub(crate) fn device_master(
        &self,
        ctx: &Context,
        catalog: Master,
        req: &OpenRequest,
        hi_res_trait: bool,
    ) -> Master {
        let Some(acct) = &self.acct else { return catalog };
        if !self.opts.device_hls
            || !req.hi_res
            || !(hi_res_trait || self.opts.device_hls_all)
            || catalog.has_hires_alac()
        {
            return catalog;
        }
        let Ok(id) = req.asset_id.parse::<u64>() else {
            return catalog;
        };
        let Some(answer) = acct.hls_url(ctx, id) else {
            return catalog;
        };
        let url = match answer {
            Ok(u) if u.contains(".m3u8") => u,
            other => {
                let why = other
                    .err()
                    .map_or_else(|| "not a playlist".to_string(), |e| e.to_string());
                vlog::log(format_args!("device HLS for {}: not used ({why})", req.asset_id));
                return catalog;
            }
        };
        let opened = match &self.open_master {
            Some(f) => f(ctx, &url),
            None => bad_apple_hls::open_master(self.get(), ctx, &url),
        };
        match opened {
            Ok(dev) if dev.has_hires_alac() => {
                vlog::log(format_args!(
                    "device HLS for {}: using the device playlist (catalog lists nothing above 48 kHz)",
                    req.asset_id
                ));
                dev
            }
            other => {
                let why = other
                    .err()
                    .map_or_else(|| "no rendition above 48 kHz".to_string(), |e| e.to_string());
                vlog::log(format_args!(
                    "device HLS for {}: no rendition above 48 kHz ({why})",
                    req.asset_id
                ));
                catalog
            }
        }
    }

    /// Keeps what resolving a song came to in `fast` (see [`FastStart`]).
    pub fn with_fast_start(mut self, fast: Arc<FastStart>) -> AppleMusicProvider {
        self.fast = Some(fast);
        self
    }

    fn get(&self) -> &dyn HttpGet {
        &*self.http
    }

    /// The developer token of a request: its own (without a `Bearer ` prefix) or one fetched from the web player.
    fn resolve_token(&self, ctx: &Context, token: &str) -> Result<String> {
        let token = token.strip_prefix("Bearer ").unwrap_or(token);
        if !token.is_empty() {
            return Ok(token.to_string());
        }
        self.api
            .get_token(ctx)
            .map_err(|e| wrap("auto-fetch developer token", e))
    }
}

impl Provider for AppleMusicProvider {
    fn open(&self, ctx: &Context, req: &OpenRequest) -> Result<Session> {
        if req.video {
            self.open_mv(ctx, req)
        } else {
            self.open_song(ctx, req)
        }
    }
}

// ── Song ──────────────────────────────────────────────────────────────────────

impl AppleMusicProvider {
    pub(crate) fn open_song(&self, ctx: &Context, req: &OpenRequest) -> Result<Session> {
        // The player cannot decode E-AC-3: with nothing to render Atmos with, it plays the lossless or AAC version.
        let fallback;
        let req =
            if req.atmos && req.player_renders && self.spatial.as_ref().and_then(|r| r.kind_for_player()).is_none() {
                fallback = OpenRequest {
                    atmos: false,
                    ..req.clone()
                };
                &fallback
            } else {
                req
            };
        let token = self.resolve_token(ctx, &req.token)?;
        let key = FastStart::key(
            &req.asset_id,
            &req.storefront,
            &req.language,
            req.lossless,
            req.hi_res,
            req.atmos,
            &req.mut_,
        );
        if let Some(fs) = &self.fast
            && let Some(entry) = fs.get(&key)
        {
            match self.song_session(req, &token, &entry) {
                Ok(s) => {
                    eprintln!("[fast-start] hit asset={} codec={}", req.asset_id, entry.codec);
                    return Ok(self.healing(req, &key, fs.clone(), s));
                }
                Err(_) => fs.forget(&key),
            }
        }
        let entry = self.resolve_song(ctx, req, &token)?;
        if let Some(fs) = &self.fast {
            fs.put(&key, entry.clone());
        }
        self.song_session(req, &token, &entry)
    }

    /// What opening a song asks the network: the catalog entry, then the master playlist and the choice of variant (or the
    /// webplayback asset for AAC). The answer is what the fast-start cache keeps.
    fn resolve_song(&self, ctx: &Context, req: &OpenRequest, token: &str) -> Result<FastStartEntry> {
        let tr = Tracer::from_context(ctx);
        tr.record_catalog_fetch_start();
        let song = self
            .api
            .get_song_ctx(ctx, &req.storefront, &req.asset_id, &req.language, token);
        tr.record_catalog_fetch_end();
        let song = song.map_err(|e| wrap(format!("song {} not found in {}", req.asset_id, req.storefront), e))?;
        // an unknown id is an empty list with no error
        let Some(data) = song.data.as_ref().and_then(|d| d.first()) else {
            bail!("song {} not found in {}", req.asset_id, req.storefront);
        };
        let a = &data.attributes;

        let traits: Vec<&str> = a.audio_traits.iter().flatten().map(String::as_str).collect();
        let has = |t: &str| traits.contains(&t);

        // The catalog's enhanced HLS only exists for lossless/Atmos renditions. AAC-only tracks have none and play
        // through webplayback, so a missing URL selects AAC rather than failing.
        let has_enhanced = !a.extended_asset_urls.enhanced_hls.is_empty();
        let (codec, hls_filter) = if has_enhanced && req.atmos && has("atmos") {
            (Codec::Atmos, "ec-3")
        } else if has_enhanced && req.lossless && (has("lossless") || has("hi-res-lossless")) {
            (Codec::Alac, "alac")
        } else {
            (Codec::Aac, "mp4a.40.2")
        };

        let (mut sr, mut bd) = (0i64, 0i64);
        let playlist_url;
        if codec == Codec::Aac {
            // Standard AAC content (256 kbps) is CTR-encrypted in the webplayback API's "28:ctrp256" asset. Those
            // media playlists carry URI="data:;base64,[kid]" in EXT-X-KEY, the format the HLS parser and the
            // Widevine licence provider both understand. The catalog's enhanced-HLS variants use URI="skd://..."
            // (FairPlay CBCS), which is a different key path.
            playlist_url = self
                .webplayback_asset_url(
                    ctx,
                    &req.asset_id,
                    &req.storefront,
                    token,
                    &req.mut_,
                    AssetFlavor::CTR256,
                )
                .map_err(|e| wrap("webplayback AAC asset", e))?;
        } else {
            let master = bad_apple_hls::open_master(self.get(), ctx, &a.extended_asset_urls.enhanced_hls)
                .map_err(|e| wrap("open master playlist", e))?;
            if codec == Codec::Alac {
                // The playlist states each rendition's real format; report that, not a guess from the catalog traits.
                let master = self.device_master(ctx, master, req, has("hi-res-lossless"));
                let Some(v) = master.select_alac_max(req.hi_res, self.opts.alac_max) else {
                    bail!("no HLS variant matching codec {:?}", hls_filter);
                };
                playlist_url = v.url.clone();
                (sr, bd) = (v.sample_rate, v.bit_depth);
            } else {
                playlist_url = master.select_by_codec(hls_filter);
                if playlist_url.is_empty() {
                    bail!("no HLS variant matching codec {:?}", hls_filter);
                }
            }
        }
        let name = match codec {
            Codec::Alac => "alac",
            Codec::Atmos => "atmos",
            _ => "aac",
        };
        let mut e = FastStartEntry::new(name, &playlist_url);
        e.sample_rate = sr;
        e.bit_depth = bd;
        e.title = a.name.clone();
        e.artist_name = a.artist_name.clone();
        e.album_name = a.album_name.clone();
        e.duration_ms = a.duration_in_millis;
        e.artwork_url = fmt_artwork(&a.artwork.url, 500);
        e.has_lyrics = a.has_lyrics;
        Ok(e)
    }

    /// The session for a resolved song: the track opener of its DRM family and its metadata.
    fn song_session(&self, req: &OpenRequest, token: &str, e: &FastStartEntry) -> Result<Session> {
        let codec = match e.codec.as_str() {
            "alac" => Codec::Alac,
            "atmos" => Codec::Atmos,
            "aac" => Codec::Aac,
            other => bail!("unknown codec {other:?} in a fast-start entry"),
        };
        // The track opener depends on the DRM family: AAC uses the CTR/Widevine path, ALAC and Atmos the CBCS/FairPlay
        // path (catalog enhanced HLS plus the CBCS dialer).
        let track_open: OpenFn = if codec == Codec::Aac {
            self.seekable_track_opener(
                &req.asset_id,
                token,
                &req.mut_,
                &e.playlist_url,
                StreamKind::Audio,
                codec,
                false,
            )
        } else {
            if self.dialer.is_none() {
                bail!("ALAC/Atmos requires CBCS decryption (no CBCSDialer configured)");
            }
            self.cbcs_track_opener(&req.asset_id, &e.playlist_url, StreamKind::Audio, codec, e.duration_ms)
        };

        // An Atmos track is rendered to binaural stereo when a renderer exists: Cavern gives lossless PCM, FFmpeg gives AAC (which
        // the AAC path then plays as any other). With neither it stays EC-3.
        let spatial = if codec == Codec::Atmos {
            self.spatial.as_ref().and_then(|r| {
                let kind = if req.player_renders {
                    r.kind_for_player()
                } else {
                    r.kind()
                };
                kind.map(|k| (r.clone(), k))
            })
        } else {
            None
        };
        let (mut br, mut ch, mut mime) = audio_format_fields(codec);
        let (mut track_codec, mut bit_depth, mut spatial_audio) = (codec, e.bit_depth as u32, String::new());
        let mut track_open = track_open;
        if let Some((renderer, kind)) = spatial {
            (ch, spatial_audio) = (2, kind.label().to_owned());
            if let crate::SpatialKind::Speakers { channels, .. } = kind {
                ch = channels;
            }
            match kind {
                crate::SpatialKind::Lossless | crate::SpatialKind::Speakers { .. } => {
                    // A streaming WAV of 32-bit float at 48 kHz (what `writeStreamingWAVHeader` declares).
                    (br, mime, bit_depth) = (48_000 * ch * 32, "audio/wav".into(), 32);
                }
                crate::SpatialKind::Bed => {
                    // What the player makes of the bed: stereo.
                    (br, mime, bit_depth) = (48_000 * ch * 32, "audio/wav".into(), 32);
                }
                crate::SpatialKind::Lossy => {
                    (br, mime, track_codec) = (256_000, audio_format_fields(Codec::Aac).2, Codec::Aac);
                }
            }
            let inner = track_open;
            track_open = Arc::new(move |ctx: &Context| {
                let mut st = inner(ctx)?;
                st.source = renderer.wrap(kind, st.source);
                if kind == crate::SpatialKind::Lossy {
                    st.codec = Codec::Aac;
                }
                Ok(st)
            });
        }
        Ok(Session {
            kind: "song".into(),
            metadata: Metadata {
                title: e.title.clone(),
                artist_name: e.artist_name.clone(),
                album_name: e.album_name.clone(),
                duration_ms: e.duration_ms,
                artwork_url: e.artwork_url.clone(),
                has_lyrics: e.has_lyrics,
            },
            tracks: vec![Track {
                kind: StreamKind::Audio,
                codec: track_codec,
                codec_string: String::new(),
                sample_rate: e.sample_rate as u32,
                bit_depth,
                bit_rate: br,
                channel_count: ch,
                codec_mime_type: mime,
                spatial_audio,
                open: track_open,
            }],
            ..Default::default()
        })
    }

    /// A session built from a cached entry, whose tracks fall back to resolving the song again if the playlist the entry names
    /// will not open (it has expired, or moved): the entry is dropped and the song is resolved and opened afresh, once.
    fn healing(&self, req: &OpenRequest, key: &str, fs: Arc<FastStart>, mut s: Session) -> Session {
        let parts = (
            self.http.clone(),
            self.fp.clone(),
            self.dialer.clone(),
            self.acct.clone(),
            self.getenv,
        );
        for t in &mut s.tracks {
            let inner = t.open.clone();
            let (req, key, fs, parts) = (req.clone(), key.to_owned(), fs.clone(), parts.clone());
            t.open = Arc::new(move |ctx: &Context| match inner(ctx) {
                Ok(stream) => Ok(stream),
                // A cancelled request is not a stale entry.
                Err(e) if ctx.err().is_none() => {
                    eprintln!("[fast-start] {key}: the cached playlist would not open ({e}); resolving the song again");
                    fs.forget(&key);
                    let mut p =
                        AppleMusicProvider::new(parts.0.clone(), parts.1.clone(), parts.2.clone(), parts.3.clone());
                    p.getenv = parts.4;
                    p.fast = Some(fs.clone());
                    let mut fresh = p.open_song(ctx, &req)?;
                    let track = fresh
                        .tracks
                        .pop()
                        .ok_or_else(|| anyhow!("no track after resolving again"))?;
                    (track.open)(ctx)
                }
                Err(e) => Err(e),
            });
        }
        s
    }
}

/// `audioFormatFields`: (bit rate bps, channel count, codec MIME type) for a codec. The values are Apple Music
/// defaults, informational only and never used in the decryption path.
pub(crate) fn audio_format_fields(codec: Codec) -> (u32, u32, String) {
    match codec {
        Codec::Aac => (256_000, 2, r#"audio/mp4; codecs="mp4a.40.2""#.into()),
        // Lossless bitrate is track-dependent; report 0 (unknown).
        Codec::Alac => (0, 2, r#"audio/mp4; codecs="alac""#.into()),
        // Dolby Atmos EC-3 7.1+objects; the base bed is 7.1 (8 channels).
        Codec::Atmos => (768_000, 8, r#"audio/mp4; codecs="ec-3""#.into()),
        Codec::H264 => (0, 0, String::new()),
    }
}

// ── Music video ───────────────────────────────────────────────────────────────

impl AppleMusicProvider {
    pub(crate) fn open_mv(&self, ctx: &Context, req: &OpenRequest) -> Result<Session> {
        let mut max_height = if req.mv_max_height == 0 {
            1080
        } else {
            i64::from(req.mv_max_height)
        }; // 1080p H.264: safe for Linux/Electron
        let priorities: Vec<String> = if req.mv_audio_priorities.is_empty() {
            vec!["audio-atmos".into(), "audio-ac3".into(), "audio-stereo-256".into()]
        } else {
            req.mv_audio_priorities.clone()
        };

        // Resolve the developer token once; all downstream API calls share the same value.
        let token = self.resolve_token(ctx, &req.token)?;
        let mv = self
            .api
            .get_music_video_ctx(ctx, &req.storefront, &req.asset_id, &req.language, &token)
            .map_err(|e| wrap(format!("MV catalog lookup {}/{}", req.storefront, req.asset_id), e))?;
        let Some(data) = mv.data.as_ref().and_then(|d| d.first()) else {
            bail!("MV {} not found in {}", req.asset_id, req.storefront);
        };
        let a = &data.attributes;

        let master_url = self
            .webplayback_url(ctx, &req.asset_id, &req.storefront, &token, &req.mut_)
            .map_err(|e| wrap("webplayback API", e))?;
        let master = bad_apple_hls::open_master_auth(self.get(), ctx, &master_url, &token, &req.mut_)
            .map_err(|e| wrap("open MV master playlist", e))?;
        eprintln!(
            "[mv] assetID={} masterURL={} nVariants={} videoHeights={:?}",
            req.asset_id,
            redact_url(&master_url),
            master.variants.len(),
            master.video_heights()
        );

        let prio: Vec<&str> = priorities.iter().map(String::as_str).collect();
        let audio_url = master
            .select_audio_variant(&prio)
            .map_err(|e| wrap("select audio variant", e))?;

        // Always use the HLS CBCS segment pipeline for video. The progressive CDN files carry iTunes FairPlay DRM
        // (drmi/drms, Scheme Type: itun) which Chrome on Linux cannot decrypt and FFmpeg cannot process. Only the HLS
        // path goes through proper CBCS decryption.
        let requested_height = max_height;
        max_height = cap_by_refusal(&req.asset_id, max_height);
        if max_height != requested_height {
            eprintln!(
                "[mv-quality] {}: requested {}, capped to {}p: the licence for a taller tier was refused earlier",
                req.asset_id,
                quality_name(requested_height),
                max_height
            );
        }
        let (video_url, video_codecs, video_resolution) = master
            .select_video_variant_with_codec(max_height)
            .map_err(|e| wrap("select video variant", e))?;
        mvlabel::set(&video_resolution);
        if let Some(v) = master.variant_for(&video_url) {
            eprintln!(
                "[mv-quality] {}: requested {} (limit {}p), selected {} {} range={} hdcp={:?} allowed key systems: {}",
                req.asset_id,
                quality_name(requested_height),
                max_height,
                video_resolution,
                video_codecs,
                v.video_range,
                v.hdcp_level,
                bad_apple_hls::cpc_summary(&v.allowed_cpc)
            );
            eprintln!(
                "[mv-quality] {}: variants offered: {}",
                req.asset_id,
                describe_variants(&master.variants)
            );
        }

        let first = first_video_variant(&master, &video_url, &video_codecs, &video_resolution);
        let me = self.opener_parts();
        let (asset_id, mut_, tok) = (req.asset_id.clone(), req.mut_.clone(), token.clone());
        let video_open = open_video_with_fallback(
            master.clone(),
            first,
            req.asset_id.clone(),
            requested_height,
            Arc::new(move |v: &Variant| {
                make_seekable_track_opener(
                    &me,
                    &asset_id,
                    &tok,
                    &mut_,
                    &v.url,
                    StreamKind::Video,
                    Codec::H264,
                    true,
                )
            }),
        );
        let video_track = Track {
            kind: StreamKind::Video,
            codec: Codec::H264,
            codec_string: video_codecs.clone(),
            sample_rate: 0,
            bit_depth: 0,
            bit_rate: 0,
            channel_count: 0,
            codec_mime_type: String::new(),
            spatial_audio: String::new(),
            open: video_open,
        };
        let audio_track = Track {
            kind: StreamKind::Audio,
            codec: Codec::Aac,
            codec_string: String::new(),
            sample_rate: 0,
            bit_depth: 0,
            bit_rate: 0,
            channel_count: 0,
            codec_mime_type: String::new(),
            spatial_audio: String::new(),
            open: self.seekable_track_opener(
                &req.asset_id,
                &token,
                &req.mut_,
                &audio_url,
                StreamKind::Audio,
                Codec::Aac,
                true,
            ),
        };

        let mut sess = Session {
            kind: "mv".into(),
            metadata: Metadata {
                title: a.name.clone(),
                artist_name: a.artist_name.clone(),
                album_name: a.album_name.clone(),
                duration_ms: a.duration_in_millis,
                artwork_url: fmt_artwork(&a.artwork.url, 500),
                has_lyrics: false,
            },
            video_heights: master.video_heights().into_iter().map(|h| h as i32).collect(),
            tracks: vec![video_track, audio_track],
            ..Default::default()
        };

        // Try to obtain the progressive CDN URL and downloadKey from the DRM backend (the native backend does not
        // provide them). The downloadKey is sent as an HTTP cookie to the CDN (Android pattern); the CDN authorises
        // server-side decryption. Non-fatal: the HLS CBCS path is always the primary. Opt-in
        // (ADAM_MV_PROGRESSIVE=1): the request costs seconds on every open, and nothing consumes the result unless the
        // native <video> backend is in use.
        if let Some(acct) = &self.acct
            && (self.getenv)("ADAM_MV_PROGRESSIVE").as_deref() == Some("1")
            && let Ok(adam_id) = goparse::parse_uint(&req.asset_id)
        {
            let (prog_ctx, cancel) = ctx.with_timeout(Duration::from_secs(5));
            let r = acct.progressive_mv_url(&prog_ctx, adam_id);
            cancel.cancel();
            match r {
                Ok((url, key)) if !url.is_empty() => {
                    eprintln!(
                        "[mv] progressive URL obtained for adamID={} keyLen={}",
                        req.asset_id,
                        key.len()
                    );
                    sess.mv_progressive_url = url;
                    sess.mv_download_key = key;
                }
                Ok(_) => {}
                Err(e) => eprintln!("[mv] GetProgressiveMVURL adamID={}: {e} (non-fatal)", req.asset_id),
            }
        }

        eprintln!(
            "[mv] openMV {}: returning sess with {} tracks mvProgressiveURL={}",
            req.asset_id,
            sess.tracks.len(),
            !sess.mv_progressive_url.is_empty()
        );
        Ok(sess)
    }
}

/// What the track openers hold on to: the HTTP client and the FairPlay seam.
#[derive(Clone)]
pub(crate) struct OpenerParts {
    http: Arc<dyn HttpClient>,
    fp: Arc<dyn FairPlay>,
}

impl OpenerParts {
    #[cfg(test)]
    pub(crate) fn new(http: Arc<dyn HttpClient>, fp: Arc<dyn FairPlay>) -> OpenerParts {
        OpenerParts { http, fp }
    }
}

impl AppleMusicProvider {
    pub(crate) fn opener_parts(&self) -> OpenerParts {
        OpenerParts {
            http: self.http.clone(),
            fp: self.fp.clone(),
        }
    }

    /// `makeSeekableTrackOpener` (`auth` false) and `makeAuthSeekableTrackOpener` (`auth` true: the media playlist is
    /// fetched with Apple Music auth headers, for MV tracks).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn seekable_track_opener(
        &self,
        asset_id: &str,
        token: &str,
        mut_: &str,
        playlist_url: &str,
        kind: StreamKind,
        codec: Codec,
        auth: bool,
    ) -> OpenFn {
        make_seekable_track_opener(
            &self.opener_parts(),
            asset_id,
            token,
            mut_,
            playlist_url,
            kind,
            codec,
            auth,
        )
    }

    /// `makeCBCSTrackOpener`: the `Track.Open` for a FairPlay CBCS track (ALAC or Atmos). On call it parses the media
    /// playlist and builds a source that decrypts through the dialer (in-process DRM); the stream has no further
    /// stages, since all decryption happens inside the source.
    pub(crate) fn cbcs_track_opener(
        &self,
        asset_id: &str,
        playlist_url: &str,
        kind: StreamKind,
        codec: Codec,
        duration_ms: i64,
    ) -> OpenFn {
        let parts = self.opener_parts();
        let dialer = self.dialer.clone();
        let (asset_id, playlist_url) = (asset_id.to_string(), playlist_url.to_string());
        Arc::new(move |ctx: &Context| {
            let Some(dialer) = &dialer else {
                bail!("ALAC/Atmos requires CBCS decryption (no CBCSDialer configured)");
            };
            let cbcs = bad_apple_hls::open_media_cbcs(&*parts.http, ctx, &playlist_url)
                .map_err(|e| wrap("open CBCS media playlist", e))?;
            // Pre-warm the FairPlay key in the background so it is already in the Android SQLite cache by the time the
            // CBCS pipeline needs it. This overlaps the ~2 s hybris key fetch with the ~2 s CDN init-segment download,
            // cutting ALAC start latency roughly in half for first plays.
            let first_key = parts.fp.first_audio_key_uri(&cbcs.key_uris);
            if !first_key.is_empty() {
                let (fp, dialer, asset_id) = (parts.fp.clone(), dialer.clone(), asset_id.clone());
                std::thread::spawn(move || fp.warm_cbcs_key(&dialer, &asset_id, &first_key));
            }
            // The file's own length wins over the catalog's: it is stored in the moov (the player reports it) and is
            // where the stream really ends.
            let declared = declared_duration_ms(&cbcs.segment_durations);
            let duration = media::reconcile_duration_ms(duration_ms, declared);
            Ok(Stream {
                source: parts.fp.cbcs_seekable_source(&asset_id, dialer, &cbcs, duration),
                stages: Vec::new(),
                kind,
                codec,
                duration_ms: declared,
                codec_string: String::new(),
            })
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn make_seekable_track_opener(
    parts: &OpenerParts,
    asset_id: &str,
    token: &str,
    mut_: &str,
    playlist_url: &str,
    kind: StreamKind,
    codec: Codec,
    auth: bool,
) -> OpenFn {
    let (parts, asset_id, token, mut_, playlist_url) = (
        parts.clone(),
        asset_id.to_string(),
        token.to_string(),
        mut_.to_string(),
        playlist_url.to_string(),
    );
    Arc::new(move |ctx: &Context| {
        vlog::log(format_args!(
            "[apple] {kind}: opening media playlist url={playlist_url} auth={auth}"
        ));
        let med = if auth {
            bad_apple_hls::open_media_auth(&*parts.http, ctx, &playlist_url, &token, &mut_)
        } else {
            bad_apple_hls::open_media(&*parts.http, ctx, &playlist_url)
        };
        let med = med.map_err(|e| {
            eprintln!("[apple] {kind}: open media playlist FAILED: {e}");
            wrap("open media playlist", e)
        })?;
        vlog::log(format_args!(
            "[apple] {kind}: media playlist OK nSegs={} enc={}",
            med.segment_urls.len(),
            med.encryption.is_some()
        ));
        let dec = match &med.encryption {
            None => {
                eprintln!(
                    "[apple] {kind} {}: enc=nil → passthrough (no content-level encryption detected)",
                    redact_url(&playlist_url)
                );
                parts.fp.passthrough_decryptor()
            }
            Some(enc) => {
                vlog::log(format_args!(
                    "[apple] {kind} {playlist_url}: enc detected prefix={:?} → acquiring licence",
                    enc.uri_prefix
                ));
                let lic = LicenseRequest {
                    asset_id: asset_id.clone(),
                    kid_base64: enc.kid_base64.clone(),
                    uri_prefix: enc.uri_prefix.clone(),
                    token: token.clone(),
                    media_user_token: mut_.clone(),
                };
                parts.fp.open_license(ctx, &lic).map_err(|e| {
                    eprintln!(
                        "[apple] {kind} {asset_id}: licence refused: method={} keyformat={:?} keys={} uriPrefix={:?} kidLen={}: {e}",
                        enc.method,
                        enc.key_format,
                        enc.key_count,
                        enc.uri_prefix,
                        enc.kid_base64.len()
                    );
                    wrap("acquire licence", e)
                })?
            }
        };
        let source = if kind == StreamKind::Video {
            parts.fp.hls_mv_video_source(&med) // uses the separate MV cache
        } else {
            parts.fp.hls_seekable_source(&med)
        };
        Ok(Stream {
            source,
            stages: vec![pipeline::decrypt_stage(dec)],
            kind,
            codec,
            duration_ms: declared_duration_ms(&med.segment_durations),
            codec_string: String::new(),
        })
    })
}

/// `declaredDurationMs`: a media playlist's segment durations (seconds) summed into milliseconds; 0 when it declares
/// none.
pub(crate) fn declared_duration_ms(segments: &[f64]) -> i64 {
    let mut total = 0.0;
    for &d in segments {
        if d > 0.0 {
            total += d;
        }
    }
    (total * 1000.0 + 0.5) as i64
}

/// `firstVideoVariant`: the variant the selection picked, with its details from the master when it lists it.
pub(crate) fn first_video_variant(master: &Master, url: &str, codecs: &str, resolution: &str) -> Variant {
    master.variant_for(url).cloned().unwrap_or_else(|| Variant {
        url: url.to_string(),
        codecs: codecs.to_string(),
        resolution: resolution.to_string(),
        ..Default::default()
    })
}

/// Builds the opener for one video variant.
type VariantOpener = Arc<dyn Fn(&Variant) -> OpenFn + Send + Sync>;

/// `openVideoWithFallback`: opens the video track on `first` and, when the licence server refuses its key (a tier this
/// client may not play, such as 4K for a software Widevine identity), retries on the next lower variant until one
/// opens or none is left. The variant that opened sets the stream's codec string and the quality label, and the
/// refusal is remembered so a reopen of the same video does not repeat it.
pub(crate) fn open_video_with_fallback(
    master: Master,
    first: Variant,
    asset_id: String,
    requested_height: i64,
    opener: VariantOpener,
) -> OpenFn {
    Arc::new(move |ctx: &Context| {
        let mut v = first.clone();
        loop {
            match (opener(&v))(ctx) {
                Ok(mut st) => {
                    st.codec_string = v.codecs.clone();
                    if v.url != first.url {
                        mvlabel::set(&v.resolution);
                    }
                    eprintln!("{}", quality_line(&asset_id, requested_height, &first, &v));
                    return Ok(st);
                }
                Err(err) => {
                    if !bad_apple_core::is::<LicenceRefused>(&err) || ctx.err().is_some() {
                        return Err(err);
                    }
                    remember_refusal(&asset_id, v.height());
                    let Some(next) = master.video_fallback(&v) else {
                        eprintln!(
                            "[mv-quality] {asset_id}: requested {}: NO PLAYABLE VARIANT, the licence was refused for every tier",
                            quality_name(requested_height)
                        );
                        return Err(err);
                    };
                    eprintln!(
                        "[mv-quality] {asset_id}: licence refused for {} {}; trying {} {}",
                        v.resolution, v.codecs, next.resolution, next.codecs
                    );
                    v = next;
                }
            }
        }
    })
}

/// `describeVariants`: a master's video variants as `height:codec:range:hdcp:[allowed key systems]`, tallest first, so
/// a log shows which tiers exist and what each declares (HDCP-LEVEL says whether a tier demands output protection).
pub(crate) fn describe_variants(variants: &[Variant]) -> String {
    let mut out: Vec<String> = Vec::new();
    for v in variants {
        if v.height() == 0 {
            continue;
        }
        let codec = v.codecs.split(',').next().unwrap_or("");
        let codec = codec.find('.').filter(|&i| i > 0).map_or(codec, |i| &codec[..i]);
        let d = format!(
            "{}p:{}:{}:{}:[{}]",
            v.height(),
            codec,
            v.video_range,
            v.hdcp_level,
            bad_apple_hls::cpc_summary(&v.allowed_cpc)
        );
        if !out.contains(&d) {
            out.push(d);
        }
    }
    // Go sorts with `sort.Slice`, which is insertion sort (so stable) up to twelve entries
    out.sort_by_key(|d| std::cmp::Reverse(goparse::Scanner::new(d).int().unwrap_or(0)));
    out.join(" ")
}

/// `qualityName`: a requested maximum height as the quality menu names it: 2160 is 4K, the rest are NNNp.
pub(crate) fn quality_name(height: i64) -> String {
    if height >= 2160 {
        "4K (2160p)".into()
    } else {
        format!("{height}p")
    }
}

/// `qualityLine`: the one line that says what quality a music video was asked for and what it plays at. `selected` is
/// what the quality choice picked from the master; `played` is what actually opened, which differs after a fallback.
pub(crate) fn quality_line(asset_id: &str, requested_height: i64, selected: &Variant, played: &Variant) -> String {
    let mut line = format!(
        "[mv-quality] {asset_id}: requested {} -> PLAYING {} {} range={} {:.1} Mbps",
        quality_name(requested_height),
        played.resolution,
        played.codecs,
        played.video_range,
        f64::from(played.bandwidth) / 1e6
    );
    if played.url != selected.url {
        line += &format!(
            " (FELL BACK from {} {}: licence refused)",
            selected.resolution, selected.codecs
        );
    } else if requested_height > 0 && played.height() > 0 && played.height() < requested_height {
        line += " (the tallest this video offers within the request)";
    }
    line
}

// ── Refusals ──────────────────────────────────────────────────────────────────

struct Refusal {
    height: i64,
    at: Instant,
}

/// Remembers, per video, the height whose licence was refused, so later opens start below it.
static REFUSALS: LazyLock<Mutex<HashMap<String, Refusal>>> = LazyLock::new(Mutex::default);

const REFUSAL_TTL: Duration = Duration::from_secs(3600);

pub(crate) fn remember_refusal(asset_id: &str, height: i64) {
    if height <= 0 {
        return;
    }
    let mut m = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = m.get(asset_id)
        && r.at.elapsed() <= REFUSAL_TTL
        && r.height <= height
    {
        return; // keep the lower ceiling
    }
    m.insert(
        asset_id.to_string(),
        Refusal {
            height,
            at: Instant::now(),
        },
    );
    // Entries are otherwise dropped only when the same video is opened again; sweep the ones that will never be.
    m.retain(|_, r| r.at.elapsed() <= REFUSAL_TTL);
}

/// Lowers a requested maximum height to just below one whose licence was refused for this video recently.
pub(crate) fn cap_by_refusal(asset_id: &str, max_height: i64) -> i64 {
    let mut m = REFUSALS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(r) = m.get(asset_id) else {
        return max_height;
    };
    if r.at.elapsed() > REFUSAL_TTL {
        m.remove(asset_id);
        return max_height;
    }
    if max_height >= r.height {
        r.height - 1
    } else {
        max_height
    }
}

// ── webplayback API ───────────────────────────────────────────────────────────

/// Go's `json.Marshal` of a string: HTML characters and U+2028/9 escaped.
fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `strings.ToUpper`: each rune to its upper case when that is a single rune.
fn go_to_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(x), None) => x,
                _ => c,
            }
        })
        .collect()
}

impl AppleMusicProvider {
    /// `fetchWebplayback`: posts to Apple's webplayback endpoint and returns the raw response body.
    pub(crate) fn fetch_webplayback(
        &self,
        ctx: &Context,
        adam_id: &str,
        storefront: &str,
        token: &str,
        mut_: &str,
    ) -> Result<Vec<u8>> {
        let tr = Tracer::from_context(ctx);
        tr.record_webplayback_start();
        let r = (|| {
            // json.Marshal writes a map's keys in order
            let mut body = String::from("{");
            if !storefront.is_empty() && storefront != "us" {
                body += &format!("\"country\":{},", json_string(&go_to_upper(storefront)));
            }
            body += &format!("\"salableAdamId\":{}}}", json_string(adam_id));
            let auth = format!("Bearer {token}");
            let resp = self.http.post(
                ctx,
                "https://play.music.apple.com/WebObjects/MZPlay.woa/wa/webPlayback",
                &[
                    ("Content-Type", "application/json"),
                    ("Authorization", &auth),
                    ("x-apple-music-user-token", mut_),
                    ("Origin", "https://music.apple.com"),
                    ("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36"),
                ],
                body.as_bytes(),
            )?;
            // Without this, a 401 (expired token) or 5xx outage surfaced as "no song list", hiding the cause from
            // users and from the open circuit breaker.
            if resp.status != 200 {
                bail!("webplayback: HTTP {}", resp.status);
            }
            let mut raw = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(resp.body, 1 << 20), &mut raw)?; // 1 MB cap for API JSON
            Ok(raw)
        })();
        tr.record_webplayback_end();
        r
    }

    /// `webplaybackURL`: the HLS master playlist URL for a music video.
    pub(crate) fn webplayback_url(
        &self,
        ctx: &Context,
        adam_id: &str,
        storefront: &str,
        token: &str,
        mut_: &str,
    ) -> Result<String> {
        let raw = self.fetch_webplayback(ctx, adam_id, storefront, token, mut_)?;
        match webplayback::master_url(&raw) {
            Err(e) => bail!("parse webplayback response: {e}"),
            Ok(Some(u)) if !u.is_empty() => Ok(u),
            Ok(_) => bail!("webplayback response contained no HLS playlist"),
        }
    }

    /// `webplaybackAssetURL`: the media playlist URL for the given DRM flavor from the webplayback assets list. For
    /// standard AAC songs use `28:ctrp256`: its media playlist carries `URI="data:;base64,[kid]"` in EXT-X-KEY, which
    /// the HLS parser and the Widevine licence provider both handle.
    pub(crate) fn webplayback_asset_url(
        &self,
        ctx: &Context,
        adam_id: &str,
        storefront: &str,
        token: &str,
        mut_: &str,
        flavor: AssetFlavor,
    ) -> Result<String> {
        let raw = self.fetch_webplayback(ctx, adam_id, storefront, token, mut_)?;
        let assets = match webplayback::assets(&raw) {
            Err(e) => bail!("parse webplayback response: {e}"),
            Ok(None) => bail!("webplayback response contained no song list"),
            Ok(Some(a)) => a,
        };
        assets
            .into_iter()
            .find(|(f, _)| f == flavor.0)
            .map(|(_, url)| url)
            .ok_or_else(|| anyhow!("webplayback response has no asset with flavor {:?}", flavor.0))
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// `fmtArtwork`: the artwork URL template with `{w}` and `{h}` filled in.
pub(crate) fn fmt_artwork(template: &str, size: i64) -> String {
    let s = size.to_string();
    template.replace("{w}", &s).replace("{h}", &s)
}

// Test hooks: the refusal table and the opt-in environment variable.
#[cfg(test)]
pub(crate) fn forget_refusal(asset_id: &str) {
    REFUSALS.lock().unwrap_or_else(|e| e.into_inner()).remove(asset_id);
}

#[cfg(test)]
pub(crate) fn has_refusal(asset_id: &str) -> bool {
    REFUSALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(asset_id)
}

#[cfg(test)]
pub(crate) fn insert_old_refusal(asset_id: &str, height: i64) {
    let at = Instant::now()
        .checked_sub(2 * REFUSAL_TTL)
        .expect("the clock is past two hours");
    REFUSALS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(asset_id.to_string(), Refusal { height, at });
}

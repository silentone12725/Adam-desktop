use std::collections::VecDeque;
use std::io::{Cursor, Read};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bad_apple_core::context::Context;
use bad_apple_core::media::{OpenRequest, Provider};
use bad_apple_core::pipeline::{Codec, StreamKind};
use bad_apple_hls::Variant;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};
use flate2::read::GzDecoder;
use serde_json::Value;

use super::*;
use crate::provider::OpenMasterFn;
use crate::provider::{
    audio_format_fields, cap_by_refusal, declared_duration_ms, describe_variants, first_video_variant, fmt_artwork,
    make_seekable_track_opener, open_video_with_fallback, quality_line, quality_name, remember_refusal,
};
use crate::{DEFAULT_TTL, FastStart, FastStartEntry};

fn gz_lines(name: &str) -> Vec<Value> {
    let path = format!("{}/../../testdata/compat/apple/{name}", env!("CARGO_MANIFEST_DIR"));
    let mut text = String::new();
    GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

type Request = (String, String, Vec<(String, String)>, Vec<u8>);

/// Answers requests from a script (by order) and records them: (method, url, headers, body).
#[derive(Default)]
struct Fake {
    script: Mutex<VecDeque<(u16, Vec<u8>)>>,
    reqs: Mutex<Vec<Request>>,
}

impl Fake {
    fn answer(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> anyhow::Result<HttpResponse> {
        self.reqs.lock().unwrap().push((
            method.into(),
            url.into(),
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body.to_vec(),
        ));
        let (status, body) = self.script.lock().unwrap().pop_front().unwrap_or((500, b"{}".to_vec()));
        Ok(HttpResponse {
            status,
            body: Box::new(Cursor::new(body)),
        })
    }
}

impl HttpGet for Fake {
    fn get(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        self.answer("GET", url, headers, &[])
    }
}

impl HttpClient for Fake {
    fn post(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> anyhow::Result<HttpResponse> {
        self.answer("POST", url, headers, body)
    }
}

/// A FairPlay seam that does nothing but remember what it was asked.
#[derive(Default)]
struct NoFairPlay {
    licences: Mutex<Vec<fairplay::LicenseRequest>>,
    refuse: Mutex<VecDeque<bool>>,
}

struct Passthrough;
impl bad_apple_core::pipeline::Decryptor for Passthrough {
    fn decrypt(&self, _ctx: &Context, r: &mut dyn Read, w: &mut dyn std::io::Write) -> anyhow::Result<()> {
        std::io::copy(r, w)?;
        Ok(())
    }
}

struct NoSource;
impl bad_apple_core::pipeline::Source for NoSource {
    fn stream(&self, _ctx: &Context, _w: &mut dyn std::io::Write) -> anyhow::Result<()> {
        Ok(())
    }
}

impl fairplay::FairPlay for NoFairPlay {
    fn open_license(
        &self,
        _ctx: &Context,
        req: &fairplay::LicenseRequest,
    ) -> anyhow::Result<Arc<dyn bad_apple_core::pipeline::Decryptor>> {
        self.licences.lock().unwrap().push(req.clone());
        if self.refuse.lock().unwrap().pop_front().unwrap_or(false) {
            return Err(fairplay::LicenceRefused.into());
        }
        Ok(Arc::new(Passthrough))
    }
    fn passthrough_decryptor(&self) -> Arc<dyn bad_apple_core::pipeline::Decryptor> {
        Arc::new(Passthrough)
    }
    fn hls_seekable_source(&self, _med: &bad_apple_hls::Media) -> Arc<dyn bad_apple_core::pipeline::Source> {
        Arc::new(NoSource)
    }
    fn hls_mv_video_source(&self, _med: &bad_apple_hls::Media) -> Arc<dyn bad_apple_core::pipeline::Source> {
        Arc::new(NoSource)
    }
    fn cbcs_seekable_source(
        &self,
        _asset_id: &str,
        _dialer: &Arc<dyn fairplay::CbcsDialer>,
        _media: &bad_apple_hls::CbcsMedia,
        _duration_ms: i64,
    ) -> Arc<dyn bad_apple_core::pipeline::Source> {
        Arc::new(NoSource)
    }
    fn warm_cbcs_key(&self, _dialer: &Arc<dyn fairplay::CbcsDialer>, _asset_id: &str, _key_uri: &str) {}
    fn first_audio_key_uri(&self, key_uris: &[String]) -> String {
        key_uris.iter().find(|k| !k.is_empty()).cloned().unwrap_or_default()
    }
}

fn provider(fake: &Arc<Fake>) -> AppleMusicProvider {
    AppleMusicProvider::new(fake.clone(), Arc::new(NoFairPlay::default()), None, None)
}

fn variant_from(v: &Value) -> Variant {
    let g = |k: &str| v[k].as_str().unwrap_or("").to_string();
    Variant {
        url: g("URL"),
        codecs: g("Codecs"),
        resolution: g("Resolution"),
        video_range: g("VideoRange"),
        hdcp_level: g("HDCPLevel"),
        allowed_cpc: g("AllowedCPC"),
        bandwidth: v["Bandwidth"].as_u64().unwrap_or(0) as u32,
        ..Default::default()
    }
}

fn variants_of(inp: &Value) -> Vec<Variant> {
    let list: Value = serde_json::from_str(s(inp)).unwrap_or(Value::Null);
    list.as_array()
        .map(|a| a.iter().map(variant_from).collect())
        .unwrap_or_default()
}

#[test]
fn webplayback_requests_and_replies_agree_with_go() {
    let cases = gz_lines("web.jsonl.gz");
    assert!(cases.len() >= 4000);
    let (mut ok_url, mut ok_asset) = (0, 0);
    for c in &cases {
        let raw = base64::decode(s(&c["raw"]));
        let status = c["status"].as_u64().unwrap() as u16;
        let fake = Arc::new(Fake {
            script: Mutex::new(VecDeque::from([(status, raw.clone()), (status, raw.clone())])),
            reqs: Mutex::default(),
        });
        let p = provider(&fake);
        let ctx = Context::background();
        let url = p.webplayback_url(&ctx, s(&c["id"]), s(&c["storefront"]), s(&c["token"]), s(&c["mut"]));
        let flavor = ["28:ctrp256", "34:cbcp64", "30:cbcp256", "x"]
            .into_iter()
            .find(|f| *f == s(&c["flavor"]))
            .unwrap();
        let asset = p.webplayback_asset_url(
            &ctx,
            s(&c["id"]),
            s(&c["storefront"]),
            s(&c["token"]),
            s(&c["mut"]),
            AssetFlavor(flavor),
        );
        let what = format!("{c}");

        match &url {
            Ok(u) => {
                ok_url += 1;
                assert_eq!((u.as_str(), ""), (s(&c["url_out"]), s(&c["url_err"])), "{what}");
            }
            Err(e) => assert_eq!(e.to_string(), s(&c["url_err"]), "{what}"),
        }
        match &asset {
            Ok(u) => {
                ok_asset += 1;
                assert_eq!((u.as_str(), ""), (s(&c["asset_out"]), s(&c["asset_err"])), "{what}");
            }
            Err(e) => assert_eq!(e.to_string(), s(&c["asset_err"]), "{what}"),
        }

        let reqs = fake.reqs.lock().unwrap();
        let (method, req_url, headers, body) = &reqs[0];
        assert_eq!(
            (method.as_str(), req_url.as_str()),
            ("POST", s(&c["req_url"])),
            "{what}"
        );
        assert_eq!(String::from_utf8_lossy(body), s(&c["req_body"]), "{what}");
        let want: Vec<(String, String)> = {
            let mut v: Vec<_> = c["req_header"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), s(v).to_string()))
                .collect();
            v.sort();
            v
        };
        let mut got: Vec<_> = headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
            .collect();
        got.sort();
        assert_eq!(got, want, "{what}");
    }
    assert!(ok_url > 100 && ok_asset > 50, "{ok_url} {ok_asset}");
}

/// Standard base64 for the fixture's byte strings.
mod base64 {
    pub fn decode(s: &str) -> Vec<u8> {
        let val = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let mut out = Vec::new();
        let (mut buf, mut bits) = (0u32, 0);
        for c in s.bytes().take_while(|&c| c != b'=') {
            buf = buf << 6 | u32::from(val(c));
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buf >> bits) as u8);
                buf &= (1 << bits) - 1;
            }
        }
        out
    }
}

#[test]
fn log_lines_and_helpers_agree_with_go() {
    let cases = gz_lines("fmt.jsonl.gz");
    assert!(cases.len() > 4000);
    for c in &cases {
        let inp = c["in"].as_array().unwrap();
        let got = match s(&c["kind"]) {
            "describe" => describe_variants(&variants_of(&inp[0])),
            "quality" => {
                let vs = variants_of(&inp[0]);
                quality_line("42", s(&inp[1]).parse().unwrap(), &vs[0], &vs[1])
            }
            "duration" => {
                let ds: Vec<f64> = serde_json::from_str::<Option<Vec<f64>>>(s(&inp[0]))
                    .unwrap()
                    .unwrap_or_default();
                declared_duration_ms(&ds).to_string()
            }
            "artwork" => fmt_artwork(s(&inp[0]), 500),
            "name" => quality_name(s(&inp[0]).parse().unwrap()),
            other => panic!("{other}"),
        };
        assert_eq!(got, s(&c["out"]), "{c}");
    }
}

/// The quality label is process-wide, so the tests that set or read it take turns.
fn mv_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ── Ports of the Go tests that drive the provider through fakes ─────────────

/// Serves canned answers by URL prefix (the newest route first) and records every request.
#[derive(Default)]
struct Router {
    routes: Mutex<Vec<(String, u16, String)>>,
    reqs: Mutex<Vec<Request>>,
}

impl Router {
    fn new() -> Arc<Router> {
        Arc::new(Router::default())
    }

    fn route(&self, prefix: &str, status: u16, body: &str) {
        self.routes
            .lock()
            .unwrap()
            .insert(0, (prefix.into(), status, body.into()));
    }

    fn answer(&self, method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> anyhow::Result<HttpResponse> {
        self.reqs.lock().unwrap().push((
            method.into(),
            url.into(),
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body.to_vec(),
        ));
        let (status, body) = self
            .routes
            .lock()
            .unwrap()
            .iter()
            .find(|(p, ..)| url.starts_with(p.as_str()))
            .map_or((404, String::new()), |(_, s, b)| (*s, b.clone()));
        Ok(HttpResponse {
            status,
            body: Box::new(Cursor::new(body.into_bytes())),
        })
    }

    fn count(&self, prefix: &str) -> usize {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.1.starts_with(prefix))
            .count()
    }

    fn last(&self, prefix: &str) -> Request {
        self.reqs
            .lock()
            .unwrap()
            .iter()
            .rfind(|r| r.1.starts_with(prefix))
            .cloned()
            .unwrap()
    }
}

impl HttpGet for Router {
    fn get(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        self.answer("GET", url, headers, &[])
    }
}

impl HttpClient for Router {
    fn post(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> anyhow::Result<HttpResponse> {
        self.answer("POST", url, headers, body)
    }
}

const SONG_URL: &str = "https://amp-api.music.apple.com/v1/catalog/us/songs/1?";
const MV_URL: &str = "https://amp-api.music.apple.com/v1/catalog/us/music-videos/";
const WEBPLAYBACK: &str = "https://play.music.apple.com/WebObjects/MZPlay.woa/wa/webPlayback";
const JWT: &str = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJ4In0.c2ln-_=";

fn song_json(enhanced: &str, traits: &[&str]) -> String {
    let traits: Vec<String> = traits.iter().map(|t| format!("{t:?}")).collect();
    format!(
        r#"{{"data":[{{"id":"1","type":"songs","attributes":{{"name":"Song","artistName":"Artist","albumName":"Album","durationInMillis":123456,"hasLyrics":true,"artwork":{{"url":"https://img/{{w}}x{{h}}.jpg"}},"audioTraits":[{}],"extendedAssetUrls":{{"enhancedHls":{enhanced:?}}}}}}}]}}"#,
        traits.join(",")
    )
}

const MV_JSON: &str = r#"{"data":[{"id":"9","type":"music-videos","attributes":{"name":"Clip","artistName":"A","albumName":"B","durationInMillis":2000,"artwork":{"url":"https://img/{w}x{h}.jpg"}}}]}"#;

const ENHANCED_MASTER: &str = "#EXTM3U\n#EXT-X-VERSION:7\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-44100-16\",AUTOSELECT=YES,CHANNELS=\"2\",NAME=\"songEnhanced\",SAMPLE-RATE=44100,BIT-DEPTH=16\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-alac-stereo-192000-24\",AUTOSELECT=YES,CHANNELS=\"2\",NAME=\"songEnhanced\",SAMPLE-RATE=192000,BIT-DEPTH=24\n\
#EXT-X-STREAM-INF:BANDWIDTH=1000000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-44100-16\"\nalac_44.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=6500000,CODECS=\"alac\",AUDIO=\"audio-alac-stereo-192000-24\"\nalac_192.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3000000,CODECS=\"ec-3\"\natmos.m3u8\n";

const AAC_ONLY_MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=270000,CODECS=\"mp4a.40.2\"\naac.m3u8\n";

const MV_MASTER: &str = "#EXTM3U\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-stereo-256\",NAME=\"stereo\",URI=\"audio_256.m3u8\"\n\
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-atmos\",NAME=\"atmos\",URI=\"audio_atmos.m3u8\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=20000000,CODECS=\"hvc1.2.4,mp4a.40.2\",RESOLUTION=3840x2160\nuhd.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=10000000,CODECS=\"avc1.640028,mp4a.40.2\",RESOLUTION=1918x1080\nhd.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=1000000,CODECS=\"avc1.64001e,mp4a.40.2\",RESOLUTION=864x486\nsd.m3u8\n";

struct NoDialer;
impl fairplay::CbcsDialer for NoDialer {
    fn dial_cbcs(&self, _ctx: &Context) -> anyhow::Result<Box<dyn fairplay::Conn>> {
        Err(anyhow::anyhow!("no dial in tests"))
    }
}

fn req(id: &str, token: &str) -> OpenRequest {
    OpenRequest {
        asset_id: id.into(),
        storefront: "us".into(),
        token: token.into(),
        ..Default::default()
    }
}

fn webplayback_for(r: &Router, master_url: &str, ctr_url: &str) {
    r.route(
        WEBPLAYBACK,
        200,
        &format!(r#"{{"songList":[{{"hls-playlist-url":{master_url:?},"assets":[{{"flavor":"28:ctrp256","URL":{ctr_url:?}}}]}}]}}"#),
    );
}

fn lossless_provider(r: &Arc<Router>, dialer: bool) -> AppleMusicProvider {
    let d: Option<Arc<dyn fairplay::CbcsDialer>> = dialer.then(|| Arc::new(NoDialer) as Arc<dyn fairplay::CbcsDialer>);
    AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), d, None)
}

#[test]
fn open_routes_video_requests_to_the_mv_path() {
    let r = Router::new();
    r.route(MV_URL, 500, "");
    r.route(SONG_URL, 500, "");
    let p = AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), None, None);
    let ctx = Context::background();
    let e = p
        .open(
            &ctx,
            &OpenRequest {
                video: true,
                ..req("9", "t")
            },
        )
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("MV catalog lookup us/9"), "{e}");
    let e = p.open(&ctx, &req("1", "t")).err().unwrap().to_string();
    assert!(e.contains("song 1 not found in us"), "{e}");
}

#[test]
fn a_supplied_token_loses_its_bearer_prefix_and_a_missing_one_is_fetched_once() {
    let r = Router::new();
    r.route(SONG_URL, 500, "");
    r.route("https://music.apple.com", 200, "/assets/index~abc.js");
    r.route("https://music.apple.com/assets/index", 200, JWT);
    let p = AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), None, None);
    let ctx = Context::background();
    let _ = p.open_song(&ctx, &req("1", "Bearer abc"));
    let auth = |r: &Router| {
        r.last(SONG_URL)
            .2
            .iter()
            .find(|(k, _)| k == "Authorization")
            .unwrap()
            .1
            .clone()
    };
    assert_eq!(
        (auth(&r).as_str(), r.count("https://music.apple.com")),
        ("Bearer abc", 0)
    );
    let _ = p.open_song(&ctx, &req("1", ""));
    assert_eq!(auth(&r), format!("Bearer {JWT}"));
    assert_eq!(r.count("https://music.apple.com"), 2);

    let down = Router::new();
    down.route("https://music.apple.com", 200, "no script");
    let p = AppleMusicProvider::new(down, Arc::new(NoFairPlay::default()), None, None);
    assert!(
        p.open_song(&ctx, &req("1", ""))
            .err()
            .unwrap()
            .to_string()
            .contains("auto-fetch developer token")
    );
    assert!(
        p.open_mv(&ctx, &req("9", ""))
            .err()
            .unwrap()
            .to_string()
            .contains("auto-fetch developer token")
    );
}

#[test]
fn a_song_that_is_not_found_says_so() {
    let r = Router::new();
    let p = AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), None, None);
    let ctx = Context::background();
    let mut q = req("7", "t");
    q.storefront = "gb".into();
    r.route("https://amp-api.music.apple.com/v1/catalog/gb/songs/7", 404, "");
    let e = p.open_song(&ctx, &q).err().unwrap().to_string();
    assert!(e.contains("song 7 not found in gb") && e.contains("404"), "{e}");
    r.route(
        "https://amp-api.music.apple.com/v1/catalog/gb/songs/7",
        200,
        r#"{"data":[]}"#,
    );
    assert_eq!(
        p.open_song(&ctx, &q).err().unwrap().to_string(),
        "song 7 not found in gb"
    );
}

#[test]
fn aac_goes_through_webplayback_even_when_lossless_is_asked_for() {
    let r = Router::new();
    r.route(SONG_URL, 200, &song_json("", &["lossless"]));
    webplayback_for(&r, "unused", "https://cdn.example/ctr.m3u8");
    let p = AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), None, None);
    let sess = p
        .open_song(
            &Context::background(),
            &OpenRequest {
                lossless: true,
                ..req("1", "t")
            },
        )
        .unwrap();
    assert_eq!((sess.kind.as_str(), sess.tracks.len()), ("song", 1));
    let t = &sess.tracks[0];
    assert_eq!(
        (t.codec, t.bit_rate, t.channel_count, t.sample_rate),
        (Codec::Aac, 256_000, 2, 0)
    );
    let m = &sess.metadata;
    assert_eq!(
        (
            m.title.as_str(),
            m.artist_name.as_str(),
            m.album_name.as_str(),
            m.duration_ms,
            m.has_lyrics,
            m.artwork_url.as_str()
        ),
        ("Song", "Artist", "Album", 123456, true, "https://img/500x500.jpg")
    );

    r.route(WEBPLAYBACK, 503, "x");
    let e = p
        .open_song(&Context::background(), &req("1", "t"))
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("webplayback AAC asset"), "{e}");
}

#[test]
fn lossless_reports_the_playlists_real_format() {
    let r = Router::new();
    r.route("https://cdn.test/master.m3u8", 200, ENHANCED_MASTER);
    r.route(
        SONG_URL,
        200,
        &song_json(
            "https://cdn.test/master.m3u8",
            &["lossless", "hi-res-lossless", "atmos"],
        ),
    );
    let p = lossless_provider(&r, true);
    let ctx = Context::background();
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                lossless: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!(
        (t.codec, t.sample_rate, t.bit_depth, t.codec_mime_type.as_str()),
        (Codec::Alac, 44100, 16, r#"audio/mp4; codecs="alac""#)
    );
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                lossless: true,
                hi_res: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!((t.sample_rate, t.bit_depth), (192000, 24));
}

#[test]
fn atmos_and_its_fallbacks() {
    let r = Router::new();
    r.route("https://cdn.test/master.m3u8", 200, ENHANCED_MASTER);
    let p = lossless_provider(&r, true);
    let ctx = Context::background();
    r.route(
        SONG_URL,
        200,
        &song_json("https://cdn.test/master.m3u8", &["atmos", "lossless"]),
    );
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                atmos: true,
                lossless: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!((t.codec, t.channel_count, t.bit_rate), (Codec::Atmos, 8, 768_000));
    // the engine's own player cannot read E-AC-3 and there is no renderer here: lossless instead
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                atmos: true,
                lossless: true,
                player_renders: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!(t.codec, Codec::Alac);
    // atmos asked for but the track has no atmos trait: lossless wins
    r.route(SONG_URL, 200, &song_json("https://cdn.test/master.m3u8", &["lossless"]));
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                atmos: true,
                lossless: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!(t.codec, Codec::Alac);
}

#[test]
fn lossless_needs_a_dialer_and_a_playable_master() {
    let r = Router::new();
    let ctx = Context::background();
    let lossless = OpenRequest {
        lossless: true,
        ..req("1", "t")
    };
    r.route("https://cdn.test/master.m3u8", 200, ENHANCED_MASTER);
    r.route(SONG_URL, 200, &song_json("https://cdn.test/master.m3u8", &["lossless"]));
    let e = lossless_provider(&r, false)
        .open_song(&ctx, &lossless)
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("no CBCSDialer configured"), "{e}");

    let p = lossless_provider(&r, true);
    r.route("https://cdn.test/master.m3u8", 404, "");
    assert!(
        p.open_song(&ctx, &lossless)
            .err()
            .unwrap()
            .to_string()
            .contains("open master playlist")
    );
    r.route("https://cdn.test/master.m3u8", 200, AAC_ONLY_MASTER);
    assert!(
        p.open_song(&ctx, &lossless)
            .err()
            .unwrap()
            .to_string()
            .contains("no HLS variant matching codec \"alac\"")
    );
    r.route(SONG_URL, 200, &song_json("https://cdn.test/master.m3u8", &["atmos"]));
    let t = p
        .open_song(
            &ctx,
            &OpenRequest {
                atmos: true,
                ..req("1", "t")
            },
        )
        .unwrap()
        .tracks
        .remove(0);
    assert_eq!(
        t.codec,
        Codec::Atmos,
        "atmos with only an aac variant falls back to the highest-bandwidth variant"
    );
}

#[test]
fn mv_lookup_failures_are_named() {
    let _g = mv_guard();
    let r = Router::new();
    let p = AppleMusicProvider::new(r.clone(), Arc::new(NoFairPlay::default()), None, None);
    let ctx = Context::background();
    let mv = req("9", "t");
    r.route(&format!("{MV_URL}9"), 500, "");
    assert!(
        p.open_mv(&ctx, &mv)
            .err()
            .unwrap()
            .to_string()
            .contains("MV catalog lookup us/9")
    );
    r.route(&format!("{MV_URL}9"), 200, r#"{"data":[]}"#);
    assert!(
        p.open_mv(&ctx, &mv)
            .err()
            .unwrap()
            .to_string()
            .contains("MV 9 not found in us")
    );
    r.route(&format!("{MV_URL}9"), 200, MV_JSON);
    r.route(WEBPLAYBACK, 401, "x");
    assert!(
        p.open_mv(&ctx, &mv)
            .err()
            .unwrap()
            .to_string()
            .contains("webplayback API")
    );
    webplayback_for(&r, "https://cdn.test/mv.m3u8", "");
    r.route("https://cdn.test/mv.m3u8", 404, "");
    assert!(
        p.open_mv(&ctx, &mv)
            .err()
            .unwrap()
            .to_string()
            .contains("open MV master playlist")
    );
    r.route(
        "https://cdn.test/mv.m3u8",
        200,
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1,CODECS=\"avc1.64001e\",RESOLUTION=864x486\nsd.m3u8\n",
    );
    assert!(
        p.open_mv(&ctx, &mv)
            .err()
            .unwrap()
            .to_string()
            .contains("select audio variant")
    );
}

fn mv_router() -> Arc<Router> {
    let r = Router::new();
    r.route(MV_URL, 200, MV_JSON);
    webplayback_for(&r, "https://cdn.test/mv.m3u8", "");
    r.route("https://cdn.test/mv.m3u8", 200, MV_MASTER);
    r
}

#[test]
fn an_mv_session_has_a_video_and_an_audio_track() {
    let _g = mv_guard();
    let r = mv_router();
    let p = AppleMusicProvider::new(r, Arc::new(NoFairPlay::default()), None, None);
    let sess = p
        .open_mv(
            &Context::background(),
            &OpenRequest {
                mut_: "m".into(),
                ..req("mv-open-1", "t")
            },
        )
        .unwrap();
    assert_eq!((sess.kind.as_str(), sess.tracks.len()), ("mv", 2));
    let (v, a) = (&sess.tracks[0], &sess.tracks[1]);
    assert_eq!((v.kind, v.codec), (StreamKind::Video, Codec::H264));
    assert!(
        v.codec_string.contains("avc1"),
        "the default 1080p cap must pick the H.264 variant: {}",
        v.codec_string
    );
    assert_eq!((a.kind, a.codec), (StreamKind::Audio, Codec::Aac));
    assert!(!sess.video_heights.is_empty());
    assert_eq!(
        (sess.metadata.title.as_str(), sess.metadata.artwork_url.as_str()),
        ("Clip", "https://img/500x500.jpg")
    );
}

#[test]
fn an_mv_open_honours_a_cap_and_a_remembered_refusal() {
    let _g = mv_guard();
    let r = mv_router();
    let p = AppleMusicProvider::new(r, Arc::new(NoFairPlay::default()), None, None);
    let ctx = Context::background();
    let id = "mv-open-2";
    let q = |h, prio: Vec<String>| OpenRequest {
        mv_max_height: h,
        mv_audio_priorities: prio,
        ..req(id, "t")
    };
    let sess = p.open_mv(&ctx, &q(500, vec!["audio-atmos".into()])).unwrap();
    assert!(
        sess.tracks[0].codec_string.contains("avc1.64001e"),
        "a 500p cap must pick the 486p variant"
    );
    assert!(
        p.open_mv(&ctx, &q(100, vec![]))
            .err()
            .unwrap()
            .to_string()
            .contains("select video variant")
    );

    remember_refusal(id, 1080); // a licence for 1080p was refused before: the next open starts below it
    let sess = p.open_mv(&ctx, &q(1080, vec![])).unwrap();
    assert!(
        sess.tracks[0].codec_string.contains("avc1.64001e"),
        "{}",
        sess.tracks[0].codec_string
    );
    crate::provider::forget_refusal(id);
}

struct Account {
    url: Mutex<String>,
    err: Mutex<bool>,
    calls: Mutex<u32>,
}

impl AccountTokenSource for Account {
    fn music_token(&self, _ctx: &Context) -> anyhow::Result<(String, String)> {
        Ok((String::new(), String::new()))
    }
    fn progressive_mv_url(&self, _ctx: &Context, _id: u64) -> anyhow::Result<(String, String)> {
        *self.calls.lock().unwrap() += 1;
        if *self.err.lock().unwrap() {
            anyhow::bail!("unsupported");
        }
        Ok((self.url.lock().unwrap().clone(), "k".into()))
    }
    fn decrypt_itun_samples(&self, _ctx: &Context, _id: u64, _s: &[Vec<u8>]) -> anyhow::Result<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }
}

#[test]
fn the_progressive_mv_url_is_opt_in() {
    let _g = mv_guard();
    let acct = Arc::new(Account {
        url: Mutex::new("https://prog/clip.mp4".into()),
        err: Mutex::new(false),
        calls: Mutex::new(0),
    });
    let mut p = AppleMusicProvider::new(mv_router(), Arc::new(NoFairPlay::default()), None, Some(acct.clone()));
    let ctx = Context::background();
    p.getenv = |_| None;
    let sess = p.open_mv(&ctx, &req("123", "t")).unwrap();
    assert_eq!((*acct.calls.lock().unwrap(), sess.mv_progressive_url.as_str()), (0, ""));

    p.getenv = |k| (k == "ADAM_MV_PROGRESSIVE").then(|| "1".to_string());
    let sess = p.open_mv(&ctx, &req("123", "t")).unwrap();
    assert_eq!(
        (sess.mv_progressive_url.as_str(), sess.mv_download_key.as_str()),
        ("https://prog/clip.mp4", "k")
    );
    *acct.err.lock().unwrap() = true;
    let sess = p.open_mv(&ctx, &req("123", "t")).unwrap();
    assert_eq!(sess.mv_progressive_url, "", "a failing progressive lookup is not fatal");
    let before = *acct.calls.lock().unwrap();
    let sess = p.open_mv(&ctx, &req("not-a-number", "t")).unwrap();
    assert_eq!(
        (sess.mv_progressive_url.as_str(), *acct.calls.lock().unwrap()),
        ("", before),
        "a non-numeric id skips the lookup"
    );
}

#[test]
fn an_expired_refusal_is_swept_when_another_is_recorded() {
    crate::provider::insert_old_refusal("old-refusal", 480);
    remember_refusal("new-refusal", 720);
    assert!(!crate::provider::has_refusal("old-refusal"));
    assert!(cap_by_refusal("new-refusal", 1080) < 720);
    remember_refusal("zero", 0);
    assert!(
        !crate::provider::has_refusal("zero"),
        "a non-positive height is not remembered"
    );
    crate::provider::forget_refusal("new-refusal");
}

// ── video fallback ──

fn fallback_master() -> (bad_apple_hls::Master, Variant) {
    let v = |url: &str, res: &str, codecs: &str, bw| Variant {
        url: url.into(),
        resolution: res.into(),
        codecs: codecs.into(),
        bandwidth: bw,
        ..Default::default()
    };
    let m = bad_apple_hls::Master {
        variants: vec![
            v("uhd", "3840x1598", "hvc1.2.4", 20_000_000),
            v("hd", "1918x798", "avc1.640028", 10_000_000),
            v("sd", "864x360", "avc1.64001e", 1_000_000),
        ],
        ..Default::default()
    };
    let first = m.variant_for("uhd").cloned().unwrap();
    (m, first)
}

fn refused() -> anyhow::Error {
    bad_apple_core::wrap(
        "acquire licence",
        bad_apple_core::wrap("fairplay licence", fairplay::LicenceRefused.into()),
    )
}

/// Fails the variants in `refuse` and opens any other; the order tried is recorded.
fn fake_opener(
    refuse: Vec<(&'static str, bool)>,
    tried: Arc<Mutex<Vec<String>>>,
) -> Arc<dyn Fn(&Variant) -> bad_apple_core::media::OpenFn + Send + Sync> {
    Arc::new(move |v: &Variant| {
        let (url, refuse, tried) = (v.url.clone(), refuse.clone(), tried.clone());
        Arc::new(move |_ctx: &Context| {
            tried.lock().unwrap().push(url.clone());
            match refuse.iter().find(|(u, _)| *u == url) {
                Some((_, true)) => Err(refused()),
                Some((_, false)) => Err(anyhow::anyhow!("dial tcp: i/o timeout")),
                None => Ok(bad_apple_core::pipeline::Stream {
                    kind: StreamKind::Video,
                    ..bad_apple_core::pipeline::Stream::new(Arc::new(NoSource))
                }),
            }
        })
    })
}

#[test]
fn a_refused_licence_moves_a_video_down_a_tier_and_is_remembered() {
    let _g = mv_guard();
    let id = "fallback-asset-1";
    let (m, first) = fallback_master();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let open = open_video_with_fallback(
        m,
        first,
        id.into(),
        2160,
        fake_opener(vec![("uhd", true)], tried.clone()),
    );
    let st = open(&Context::background()).unwrap();
    assert_eq!(*tried.lock().unwrap(), ["uhd", "hd"]);
    assert_eq!(st.codec_string, "avc1.640028");
    assert_eq!(bad_apple_core::mvlabel::get(), "1918x798");
    assert_eq!(cap_by_refusal(id, 2160), 1597);
    assert_eq!(
        cap_by_refusal(id, 720),
        720,
        "a request already below the refused height must not change"
    );
    assert_eq!(cap_by_refusal("other-asset", 2160), 2160);
    crate::provider::forget_refusal(id);
}

#[test]
fn the_fallback_keeps_going_and_fails_when_every_tier_is_refused() {
    let _g = mv_guard();
    let (m, first) = fallback_master();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let open = open_video_with_fallback(
        m.clone(),
        first.clone(),
        "fallback-asset-2".into(),
        2160,
        fake_opener(vec![("uhd", true), ("hd", true)], tried.clone()),
    );
    open(&Context::background()).unwrap();
    assert_eq!(*tried.lock().unwrap(), ["uhd", "hd", "sd"]);
    crate::provider::forget_refusal("fallback-asset-2");

    let tried = Arc::new(Mutex::new(Vec::new()));
    let open = open_video_with_fallback(
        m,
        first,
        "fallback-asset-3".into(),
        2160,
        fake_opener(vec![("uhd", true), ("hd", true), ("sd", true)], tried.clone()),
    );
    let e = open(&Context::background()).err().unwrap();
    assert!(bad_apple_core::is::<fairplay::LicenceRefused>(&e), "{e}");
    assert_eq!(*tried.lock().unwrap(), ["uhd", "hd", "sd"]);
    crate::provider::forget_refusal("fallback-asset-3");
}

#[test]
fn only_a_refusal_moves_down_a_tier() {
    let _g = mv_guard();
    let (m, first) = fallback_master();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let open = open_video_with_fallback(
        m.clone(),
        first.clone(),
        "fallback-asset-4".into(),
        2160,
        fake_opener(vec![("uhd", false)], tried.clone()),
    );
    let e = open(&Context::background()).err().unwrap();
    assert!(e.to_string().contains("i/o timeout"));
    assert_eq!(*tried.lock().unwrap(), ["uhd"]);

    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let open = open_video_with_fallback(
        m,
        first,
        "fallback-asset-5".into(),
        2160,
        fake_opener(vec![("uhd", true)], tried.clone()),
    );
    assert!(open(&ctx).is_err(), "a cancelled open must fail, not fall back");
    assert_eq!(*tried.lock().unwrap(), ["uhd"]);
    crate::provider::forget_refusal("fallback-asset-5");
}

#[test]
fn the_quality_line_and_the_variant_list_read_as_expected() {
    let uhd = Variant {
        url: "uhd".into(),
        resolution: "3840x1598".into(),
        codecs: "hvc1.2.4".into(),
        video_range: "PQ".into(),
        bandwidth: 20_000_000,
        ..Default::default()
    };
    let hd = Variant {
        url: "hd".into(),
        resolution: "1918x798".into(),
        codecs: "avc1.640028".into(),
        video_range: "SDR".into(),
        bandwidth: 10_200_000,
        ..Default::default()
    };
    assert_eq!(
        quality_line("a1", 2160, &uhd, &hd),
        "[mv-quality] a1: requested 4K (2160p) -> PLAYING 1918x798 avc1.640028 range=SDR 10.2 Mbps (FELL BACK from 3840x1598 hvc1.2.4: licence refused)"
    );
    assert_eq!(
        quality_line("a1", 1080, &hd, &hd),
        "[mv-quality] a1: requested 1080p -> PLAYING 1918x798 avc1.640028 range=SDR 10.2 Mbps (the tallest this video offers within the request)"
    );
    assert_eq!(
        quality_line("a1", 798, &hd, &hd),
        "[mv-quality] a1: requested 798p -> PLAYING 1918x798 avc1.640028 range=SDR 10.2 Mbps"
    );

    let v = |res: &str, codecs: &str, hdcp: &str, cpc: &str| Variant {
        resolution: res.into(),
        codecs: codecs.into(),
        video_range: if res.is_empty() { String::new() } else { "SDR".into() },
        hdcp_level: hdcp.into(),
        allowed_cpc: cpc.into(),
        ..Default::default()
    };
    let got = describe_variants(&[
        v("864x360", "avc1.64001e,mp4a.40.2", "", ""),
        v(
            "3840x1598",
            "hvc1.2.20000000.H150.B0,mp4a.40.2",
            "TYPE-1",
            "com.apple.streamingkeydelivery:Main/AppleMain,com.microsoft.playready:SL3000",
        ),
        v("1918x798", "avc1.640028,mp4a.40.2", "", ""),
        v("1918x798", "avc1.640028,mp4a.40.2", "", ""),
        v("", "mp4a.40.2", "", ""),
    ]);
    assert_eq!(
        got,
        "1598p:hvc1:SDR:TYPE-1:[fairplay:Main/AppleMain playready:SL3000] 798p:avc1:SDR::[unspecified] 360p:avc1:SDR::[unspecified]"
    );
}

// ── track openers ──

const CLEAR_PLAYLIST: &str = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:9.5,\nseg0.m4s\n#EXTINF:4.25,\nseg1.m4s\n#EXT-X-ENDLIST\n";
const ENCRYPTED_PLAYLIST: &str = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://license.example/x,AAAAAAAAAAAAAAAAAAAAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\",KEYFORMATVERSIONS=\"1\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:9.5,\nseg0.m4s\n#EXT-X-ENDLIST\n";

fn opener(
    r: &Arc<Router>,
    fp: &Arc<NoFairPlay>,
    url: &str,
    kind: StreamKind,
    auth: bool,
    asset: &str,
) -> bad_apple_core::media::OpenFn {
    let parts = crate::provider::OpenerParts::new(r.clone(), fp.clone());
    make_seekable_track_opener(&parts, asset, "tok", "mut", url, kind, Codec::Aac, auth)
}

#[test]
fn a_clear_playlist_needs_no_licence_and_an_encrypted_one_asks_for_it() {
    let r = Router::new();
    r.route("https://cdn.test/clear.m3u8", 200, CLEAR_PLAYLIST);
    r.route("https://cdn.test/enc.m3u8", 200, ENCRYPTED_PLAYLIST);
    let fp = Arc::new(NoFairPlay::default());
    let ctx = Context::background();

    let st = opener(
        &r,
        &fp,
        "https://cdn.test/clear.m3u8",
        StreamKind::Audio,
        false,
        "asset",
    )(&ctx)
    .unwrap();
    assert_eq!(
        (st.kind, st.codec, st.duration_ms, st.stages.len()),
        (StreamKind::Audio, Codec::Aac, 13750, 1)
    );
    assert!(
        fp.licences.lock().unwrap().is_empty(),
        "an unencrypted playlist must not ask for a licence"
    );

    opener(
        &r,
        &fp,
        "https://cdn.test/enc.m3u8",
        StreamKind::Audio,
        false,
        "asset-9",
    )(&ctx)
    .unwrap();
    let lic = fp.licences.lock().unwrap()[0].clone();
    assert_eq!(
        lic,
        fairplay::LicenseRequest {
            asset_id: "asset-9".into(),
            kid_base64: "AAAAAAAAAAAAAAAAAAAAAA".into(),
            uri_prefix: "skd://license.example/x".into(),
            token: "tok".into(),
            media_user_token: "mut".into(),
        }
    );

    fp.refuse.lock().unwrap().push_back(true);
    let e = opener(&r, &fp, "https://cdn.test/enc.m3u8", StreamKind::Video, false, "a")(&ctx)
        .err()
        .unwrap();
    assert!(
        bad_apple_core::is::<fairplay::LicenceRefused>(&e) && e.to_string().contains("acquire licence"),
        "{e}"
    );

    let e = opener(&r, &fp, "https://cdn.test/missing.m3u8", StreamKind::Audio, false, "a")(&ctx)
        .err()
        .unwrap();
    assert!(e.to_string().contains("open media playlist"), "{e}");
}

#[test]
fn the_auth_opener_sends_the_user_tokens() {
    let r = Router::new();
    r.route("https://cdn.test/clear.m3u8", 200, CLEAR_PLAYLIST);
    let fp = Arc::new(NoFairPlay::default());
    let st =
        opener(&r, &fp, "https://cdn.test/clear.m3u8", StreamKind::Video, true, "a")(&Context::background()).unwrap();
    assert_eq!(st.kind, StreamKind::Video);
    let h = r.last("https://cdn.test/clear.m3u8").2;
    let get = |k: &str| {
        h.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.clone())
    };
    assert_eq!(get("Authorization").as_deref(), Some("Bearer tok"));
    assert!(
        get("Media-User-Token").is_some() || get("x-apple-music-user-token").is_some(),
        "{h:?}"
    );
}

const CBCS_PLAYLIST: &str = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:10\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-MAP:URI=\"song.m4a\",BYTERANGE=\"740@0\"\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://itunes.apple.com/P000000000/s1/e1\",KEYFORMAT=\"com.apple.streamingkeydelivery\",KEYFORMATVERSIONS=\"1\"\n#EXTINF:9.5,\n#EXT-X-BYTERANGE:1000@740\nsong.m4a\n#EXTINF:4.5,\n#EXT-X-BYTERANGE:900@1740\nsong.m4a\n#EXT-X-ENDLIST\n";

#[test]
fn the_cbcs_opener_builds_a_lossless_stream_with_no_stages() {
    let r = Router::new();
    r.route("https://cdn.test/p.m3u8", 200, CBCS_PLAYLIST);
    let p = lossless_provider(&r, true);
    let ctx = Context::background();
    let st = p.cbcs_track_opener(
        "asset",
        "https://cdn.test/p.m3u8",
        StreamKind::Audio,
        Codec::Alac,
        99_000,
    )(&ctx)
    .unwrap();
    assert_eq!(
        (st.kind, st.codec, st.duration_ms, st.stages.len()),
        (StreamKind::Audio, Codec::Alac, 14000, 0)
    );
    let e = p.cbcs_track_opener(
        "asset",
        "https://cdn.test/missing.m3u8",
        StreamKind::Audio,
        Codec::Alac,
        0,
    )(&ctx)
    .err()
    .unwrap();
    assert!(e.to_string().contains("CBCS media playlist"), "{e}");
}

#[test]
fn small_helpers() {
    assert_eq!(declared_duration_ms(&[9.5, 4.25]), 13750);
    for (codec, br, ch, mime) in [
        (Codec::Aac, 256_000, 2, r#"audio/mp4; codecs="mp4a.40.2""#),
        (Codec::Alac, 0, 2, r#"audio/mp4; codecs="alac""#),
        (Codec::Atmos, 768_000, 8, r#"audio/mp4; codecs="ec-3""#),
        (Codec::H264, 0, 0, ""),
    ] {
        assert_eq!(audio_format_fields(codec), (br, ch, mime.to_string()));
    }
    let m = bad_apple_hls::Master {
        variants: vec![Variant {
            url: "u1".into(),
            codecs: "avc1".into(),
            resolution: "1920x1080".into(),
            bandwidth: 5,
            ..Default::default()
        }],
        ..Default::default()
    };
    let v = first_video_variant(&m, "u1", "ignored", "ignored");
    assert_eq!((v.bandwidth, v.codecs.as_str()), (5, "avc1"));
    let v = first_video_variant(&m, "unlisted", "hvc1", "3840x2160");
    assert_eq!(
        (v.url.as_str(), v.codecs.as_str(), v.resolution.as_str()),
        ("unlisted", "hvc1", "3840x2160")
    );
    assert_eq!(fmt_artwork("https://img/{w}x{h}.jpg", 500), "https://img/500x500.jpg");
    assert_eq!(fmt_artwork("none", 500), "none");
}

#[test]
fn the_recorded_webplayback_response_parses() {
    let raw = std::fs::read(format!(
        "{}/../../testdata/compat/apple/webplayback_response.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let r = Router::new();
    r.route(WEBPLAYBACK, 200, &String::from_utf8(raw).unwrap());
    let p = AppleMusicProvider::new(r, Arc::new(NoFairPlay::default()), None, None);
    if let Err(e) = p.webplayback_url(&Context::background(), "1", "us", "t", "m") {
        assert!(
            e.to_string().contains("no HLS playlist"),
            "the recorded response must parse: {e}"
        );
    }
}

#[test]
fn a_provider_built_by_the_public_constructor_opens_songs() {
    let r = Router::new();
    r.route(SONG_URL, 404, "");
    let p = new_provider_with_cbcs(r, Arc::new(NoFairPlay::default()), None, None);
    assert!(
        p.open(&Context::background(), &req("1", "t"))
            .err()
            .unwrap()
            .to_string()
            .contains("song 1 not found in us")
    );
}

// ── the fast-start cache ──

fn lossless_router() -> Arc<Router> {
    let r = Router::new();
    r.route("https://cdn.test/master.m3u8", 200, ENHANCED_MASTER);
    r.route("https://cdn.test/alac_44.m3u8", 200, CBCS_PLAYLIST);
    r.route(SONG_URL, 200, &song_json("https://cdn.test/master.m3u8", &["lossless"]));
    r
}

fn lossless_req() -> OpenRequest {
    OpenRequest {
        lossless: true,
        mut_: "mut".into(),
        ..req("1", "t")
    }
}

fn fast_key_of(r: &OpenRequest) -> String {
    FastStart::key(
        &r.asset_id,
        &r.storefront,
        &r.language,
        r.lossless,
        r.hi_res,
        r.atmos,
        &r.mut_,
    )
}

#[test]
fn a_replay_skips_the_catalog_and_the_master_playlist() {
    let r = lossless_router();
    let fast = Arc::new(FastStart::new(None, DEFAULT_TTL));
    let p = lossless_provider(&r, true).with_fast_start(fast.clone());
    let ctx = Context::background();
    let first = p.open_song(&ctx, &lossless_req()).unwrap();
    assert_eq!((r.count(SONG_URL), r.count("https://cdn.test/master.m3u8")), (1, 1));
    (first.tracks[0].open)(&ctx).unwrap();
    assert_eq!(r.count("https://cdn.test/alac_44.m3u8"), 1);

    let again = p.open_song(&ctx, &lossless_req()).unwrap();
    assert_eq!(
        (r.count(SONG_URL), r.count("https://cdn.test/master.m3u8")),
        (1, 1),
        "nothing asked of the network"
    );
    // The media playlist is still fetched fresh when the stream opens: that is where its URLs come from.
    (again.tracks[0].open)(&ctx).unwrap();
    assert_eq!(r.count("https://cdn.test/alac_44.m3u8"), 2);
    let (a, b) = (&first.tracks[0], &again.tracks[0]);
    assert_eq!(
        (a.codec, a.sample_rate, a.bit_depth),
        (b.codec, b.sample_rate, b.bit_depth)
    );
    assert_eq!(first.metadata.title, again.metadata.title);
    assert_eq!(first.metadata.artwork_url, again.metadata.artwork_url);
    assert_eq!(first.metadata.duration_ms, again.metadata.duration_ms);
    assert_eq!(fast.stats().hits, 1);
}

#[test]
fn another_quality_or_account_is_a_miss() {
    let r = lossless_router();
    let p = lossless_provider(&r, true).with_fast_start(Arc::new(FastStart::new(None, DEFAULT_TTL)));
    let ctx = Context::background();
    p.open_song(&ctx, &lossless_req()).unwrap();
    p.open_song(
        &ctx,
        &OpenRequest {
            hi_res: true,
            ..lossless_req()
        },
    )
    .unwrap();
    assert_eq!(r.count(SONG_URL), 2, "hi-res is a different answer");
    p.open_song(
        &ctx,
        &OpenRequest {
            mut_: "someone else".into(),
            ..lossless_req()
        },
    )
    .unwrap();
    assert_eq!(r.count(SONG_URL), 3, "so is another account");
    p.open_song(&ctx, &lossless_req()).unwrap();
    assert_eq!(r.count(SONG_URL), 3, "while the first is still held");
}

#[test]
fn an_expired_entry_is_resolved_again() {
    let r = lossless_router();
    let now = Arc::new(std::sync::atomic::AtomicI64::new(5_000_000));
    let c = now.clone();
    let fast = Arc::new(FastStart::with_clock(
        None,
        Duration::from_secs(60),
        Arc::new(move || c.load(Ordering::SeqCst)),
    ));
    let p = lossless_provider(&r, true).with_fast_start(fast);
    let ctx = Context::background();
    p.open_song(&ctx, &lossless_req()).unwrap();
    now.fetch_add(61, Ordering::SeqCst);
    p.open_song(&ctx, &lossless_req()).unwrap();
    assert_eq!(r.count(SONG_URL), 2);
}

#[test]
fn a_stale_entry_heals_itself_once_when_its_playlist_will_not_open() {
    let r = lossless_router();
    let fast = Arc::new(FastStart::new(None, DEFAULT_TTL));
    let rq = lossless_req();
    let mut stale = FastStartEntry::new("alac", "https://cdn.test/gone.m3u8");
    stale.sample_rate = 44_100;
    stale.bit_depth = 16;
    stale.title = "Song".into();
    fast.put(&fast_key_of(&rq), stale);
    let p = lossless_provider(&r, true).with_fast_start(fast.clone());
    let ctx = Context::background();
    let s = p.open_song(&ctx, &rq).unwrap();
    assert_eq!(r.count(SONG_URL), 0, "the session came from the cache");
    // The stream opens through the song resolved again.
    (s.tracks[0].open)(&ctx).expect("healed");
    assert_eq!(r.count("https://cdn.test/gone.m3u8"), 1);
    assert_eq!((r.count(SONG_URL), r.count("https://cdn.test/master.m3u8")), (1, 1));
    assert_eq!(r.count("https://cdn.test/alac_44.m3u8"), 1);
    assert_eq!(fast.stats().forgotten, 1);
    assert_eq!(
        fast.get(&fast_key_of(&rq)).unwrap().playlist_url,
        "https://cdn.test/alac_44.m3u8",
        "the good answer is kept"
    );
}

#[test]
fn a_song_that_cannot_open_even_afresh_fails_with_its_error_and_is_not_kept_stale() {
    let r = lossless_router();
    r.route("https://cdn.test/alac_44.m3u8", 404, "");
    let fast = Arc::new(FastStart::new(None, DEFAULT_TTL));
    let p = lossless_provider(&r, true).with_fast_start(fast.clone());
    let ctx = Context::background();
    let s = p.open_song(&ctx, &lossless_req()).unwrap();
    assert!(
        (s.tracks[0].open)(&ctx).is_err(),
        "no cache involved yet: the first open simply fails"
    );
    let again = p.open_song(&ctx, &lossless_req()).unwrap();
    assert!(
        (again.tracks[0].open)(&ctx).is_err(),
        "healed once, failed again, and the error reaches the caller"
    );
    assert_eq!(fast.stats().forgotten, 1);
}

#[test]
fn an_entry_with_an_unknown_codec_is_dropped_and_the_song_resolved() {
    let r = lossless_router();
    let fast = Arc::new(FastStart::new(None, DEFAULT_TTL));
    let rq = lossless_req();
    fast.put(&fast_key_of(&rq), FastStartEntry::new("wat", "https://cdn.test/x.m3u8"));
    let p = lossless_provider(&r, true).with_fast_start(fast.clone());
    let s = p.open_song(&Context::background(), &rq).unwrap();
    assert_eq!(s.tracks[0].codec, Codec::Alac);
    assert_eq!(r.count(SONG_URL), 1);
}

#[test]
fn without_the_cache_every_open_resolves_as_before() {
    let r = lossless_router();
    let p = lossless_provider(&r, true);
    let ctx = Context::background();
    p.open_song(&ctx, &lossless_req()).unwrap();
    p.open_song(&ctx, &lossless_req()).unwrap();
    assert_eq!(r.count(SONG_URL), 2);
}

// ── device playlist for hi-res lossless (Go: devicehls_test.go) ─────────────────────────────────────────────

struct HlsSource {
    url: Result<String, String>,
    asked: Mutex<Vec<u64>>,
}

impl AccountTokenSource for HlsSource {
    fn music_token(&self, _: &Context) -> anyhow::Result<(String, String)> {
        Ok((String::new(), String::new()))
    }
    fn progressive_mv_url(&self, _: &Context, _: u64) -> anyhow::Result<(String, String)> {
        anyhow::bail!("unused")
    }
    fn decrypt_itun_samples(&self, _: &Context, _: u64, _: &[Vec<u8>]) -> anyhow::Result<Vec<Vec<u8>>> {
        anyhow::bail!("unused")
    }
    fn hls_url(&self, _: &Context, id: u64) -> Option<anyhow::Result<String>> {
        self.asked.lock().unwrap().push(id);
        Some(self.url.clone().map_err(|e| anyhow::anyhow!(e)))
    }
}

fn alac_master(rates: &[i64]) -> bad_apple_hls::Master {
    bad_apple_hls::Master {
        variants: rates
            .iter()
            .map(|&r| Variant {
                url: "v".into(),
                codecs: "alac".into(),
                sample_rate: r,
                bandwidth: r as _,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

#[test]
fn the_device_master_is_used_only_when_the_catalog_lacks_the_hi_res_tier() {
    const DEV: &str = "https://aod.itunes.apple.com/p/master.m3u8";
    let ctx = Context::background();
    let hi = OpenRequest {
        asset_id: "123".into(),
        hi_res: true,
        ..Default::default()
    };
    let device_rates = |opened: Option<Result<Vec<i64>, ()>>| -> Option<OpenMasterFn> {
        opened.map(|o| -> OpenMasterFn {
            Arc::new(move |_c, u| {
                assert_eq!(u, DEV);
                o.clone().map(|r| alac_master(&r)).map_err(|_| anyhow::anyhow!("boom"))
            })
        })
    };
    // (name, device_hls, all, source, request, trait, opener, catalog rates, want device master, asked)
    type Case = (
        &'static str,
        bool,
        bool,
        Option<Result<String, String>>,
        OpenRequest,
        bool,
        Option<Result<Vec<i64>, ()>>,
        Vec<i64>,
        bool,
        usize,
    );
    let cases: Vec<Case> = vec![
        (
            "hi-res track, catalog lacks the tier",
            true,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            true,
            Some(Ok(vec![48000, 96000])),
            vec![48000],
            true,
            1,
        ),
        (
            "catalog already has the tier",
            true,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            true,
            None,
            vec![48000, 192000],
            false,
            0,
        ),
        (
            "setting off",
            false,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            true,
            None,
            vec![48000],
            false,
            0,
        ),
        (
            "hi-res off in the request",
            true,
            false,
            Some(Ok(DEV.into())),
            OpenRequest {
                asset_id: "123".into(),
                ..Default::default()
            },
            true,
            None,
            vec![48000],
            false,
            0,
        ),
        (
            "track without the trait",
            true,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            false,
            None,
            vec![48000],
            false,
            0,
        ),
        (
            "mode all asks for any track",
            true,
            true,
            Some(Ok(DEV.into())),
            hi.clone(),
            false,
            Some(Ok(vec![48000, 96000])),
            vec![48000],
            true,
            1,
        ),
        (
            "lookup fails",
            true,
            false,
            Some(Err("no asset".into())),
            hi.clone(),
            true,
            None,
            vec![48000],
            false,
            1,
        ),
        (
            "answer is not a playlist",
            true,
            false,
            Some(Ok("https://x/y.mp4".into())),
            hi.clone(),
            true,
            None,
            vec![48000],
            false,
            1,
        ),
        (
            "device playlist cannot be read",
            true,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            true,
            Some(Err(())),
            vec![48000],
            false,
            1,
        ),
        (
            "device playlist has no higher tier",
            true,
            false,
            Some(Ok(DEV.into())),
            hi.clone(),
            true,
            Some(Ok(vec![48000])),
            vec![48000],
            false,
            1,
        ),
        (
            "id that is not a number",
            true,
            false,
            Some(Ok(DEV.into())),
            OpenRequest {
                asset_id: "x".into(),
                hi_res: true,
                ..Default::default()
            },
            true,
            None,
            vec![48000],
            false,
            0,
        ),
        (
            "source cannot give a playlist",
            true,
            false,
            None,
            hi.clone(),
            true,
            None,
            vec![48000],
            false,
            0,
        ),
    ];
    for (name, on, all, src, request, hi_trait, opened, catalog, want_device, asked) in cases {
        let fake = Arc::new(Fake::default());
        let source = src.map(|u| {
            Arc::new(HlsSource {
                url: u,
                asked: Mutex::new(vec![]),
            })
        });
        let mut p = AppleMusicProvider::new(
            fake,
            Arc::new(NoFairPlay::default()),
            None,
            source.clone().map(|s| s as Arc<dyn AccountTokenSource>),
        )
        .with_options(ProviderOptions {
            alac_max: 0,
            device_hls: on,
            device_hls_all: all,
        });
        p.open_master = device_rates(opened);
        let got = p.device_master(&ctx, alac_master(&catalog), &request, hi_trait);
        let used_device = got.variants.iter().map(|v| v.sample_rate).collect::<Vec<_>>() != catalog;
        assert_eq!(used_device, want_device, "{name}");
        if let Some(s) = &source {
            assert_eq!(s.asked.lock().unwrap().len(), asked, "{name}: times asked");
        }
    }
}

struct FakeSpatial(Option<crate::SpatialKind>);

impl crate::SpatialRenderer for FakeSpatial {
    fn kind(&self) -> Option<crate::SpatialKind> {
        self.0
    }
    fn wrap(
        &self,
        _: crate::SpatialKind,
        inner: Arc<dyn bad_apple_core::pipeline::Source>,
    ) -> Arc<dyn bad_apple_core::pipeline::Source> {
        inner
    }
}

/// An Atmos track is described as the renderer that will play it: Cavern is lossless PCM in a WAV, FFmpeg is AAC (and so is
/// served as AAC), and with no renderer the track stays EC-3 as it was.
#[test]
fn an_atmos_track_is_described_as_its_binaural_rendering() {
    let r = Router::new();
    r.route("https://cdn.test/master.m3u8", 200, ENHANCED_MASTER);
    r.route(
        SONG_URL,
        200,
        &song_json("https://cdn.test/master.m3u8", &["atmos", "lossless"]),
    );
    let atmos = OpenRequest {
        atmos: true,
        lossless: true,
        ..req("1", "t")
    };
    let ctx = Context::background();
    let open = |spatial: Option<crate::SpatialKind>, atmos: &OpenRequest| {
        let p = lossless_provider(&r, true).with_spatial(Arc::new(FakeSpatial(spatial)));
        p.open_song(&ctx, atmos).unwrap().tracks.remove(0)
    };
    let t = open(Some(crate::SpatialKind::Lossless), &atmos);
    assert_eq!(
        (
            t.codec,
            t.channel_count,
            t.spatial_audio.as_str(),
            t.codec_mime_type.as_str(),
            t.bit_depth
        ),
        (Codec::Atmos, 2, "binaural-lossless", "audio/wav", 32)
    );
    let t = open(
        Some(crate::SpatialKind::Speakers {
            channels: 12,
            label: "speakers-7.1.4",
        }),
        &atmos,
    );
    assert_eq!(
        (
            t.codec,
            t.channel_count,
            t.spatial_audio.as_str(),
            t.codec_mime_type.as_str(),
            t.bit_rate
        ),
        (Codec::Atmos, 12, "speakers-7.1.4", "audio/wav", 48_000 * 12 * 32)
    );
    let t = open(Some(crate::SpatialKind::Lossy), &atmos);
    assert_eq!(
        (t.codec, t.channel_count, t.spatial_audio.as_str(), t.bit_rate),
        (Codec::Aac, 2, "binaural", 256_000)
    );
    assert!(t.codec_mime_type.contains("mp4a.40.2"));
    // no renderer: EC-3 as before
    let t = open(None, &atmos);
    assert_eq!(
        (t.codec, t.channel_count, t.spatial_audio.as_str()),
        (Codec::Atmos, 8, "")
    );
    // a track that is not Atmos is not touched
    r.route(SONG_URL, 200, &song_json("https://cdn.test/master.m3u8", &["lossless"]));
    let t = open(Some(crate::SpatialKind::Lossless), &atmos);
    assert_eq!((t.codec, t.spatial_audio.as_str()), (Codec::Alac, ""));
}

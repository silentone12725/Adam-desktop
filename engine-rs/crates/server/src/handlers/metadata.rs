//! `handlers_metadata.go`: track metadata, artwork and lyrics.

use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde::Serialize;

use super::library::CATALOG_ID_RE;
use super::{catalog_params, lang};
use crate::app::{Body, Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

/// `registerMetadataRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let (a, b, c) = (e.clone(), e.clone(), e.clone());
    mux.handle("GET /api/v1/metadata/{id}", handler(move |r| metadata(&a, &r)));
    mux.handle("GET /api/v1/artwork/{id}", handler(move |r| artwork(&b, &r)));
    mux.handle("GET /api/v1/lyrics/{id}", handler(move |r| lyrics(&c, &r)));
}

/// `StreamInfo`.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct StreamInfo {
    pub codec: String,
    #[serde(rename = "sampleRate", skip_serializing_if = "is_zero")]
    pub sample_rate: i64,
    #[serde(rename = "bitDepth", skip_serializing_if = "is_zero")]
    pub bit_depth: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub bitrate: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn stream(codec: &str, sample_rate: i64, bit_depth: i64, bitrate: i64) -> StreamInfo {
    StreamInfo {
        codec: codec.into(),
        sample_rate,
        bit_depth,
        bitrate,
    }
}

#[derive(Serialize)]
struct Meta {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    title: String,
    #[serde(rename = "artistName")]
    artist_name: String,
    #[serde(rename = "albumName", skip_serializing_if = "String::is_empty")]
    album_name: String,
    #[serde(rename = "durationMs")]
    duration_ms: i64,
    #[serde(rename = "artworkUrl")]
    artwork_url: String,
    #[serde(rename = "hasLyrics", skip_serializing_if = "std::ops::Not::not")]
    has_lyrics: bool,
    #[serde(rename = "has4k", skip_serializing_if = "std::ops::Not::not")]
    has_4k: bool,
    #[serde(rename = "hasHdr", skip_serializing_if = "std::ops::Not::not")]
    has_hdr: bool,
    #[serde(rename = "availableStreams")]
    available_streams: Option<Vec<StreamInfo>>,
}

/// `fmtArtworkURL`.
pub fn fmt_artwork_url(template: &str, size: i64) -> String {
    template
        .replace("{w}", &size.to_string())
        .replace("{h}", &size.to_string())
}

/// `fmt.Sscanf(s, "%d", &n)` on the first thing in `s`: an optional sign and digits, leading spaces skipped.
fn sscan_int(s: &str) -> Option<i64> {
    let t = s.trim_start_matches(' ');
    let end = t
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && (*c == '+' || *c == '-')))
        .map(|(i, c)| i + c.len_utf8())
        .last()?;
    t[..end].parse().ok()
}

/// The requested artwork size: `fmt.Sscanf("%d")` of the query, 500 when it is not a number, then clamped to 50..=3000.
pub fn artwork_size(q: &str) -> i64 {
    sscan_int(q).unwrap_or(500).clamp(50, 3000)
}

/// `streamsFromTraits`.
pub fn streams_from_traits(traits: &[String]) -> Vec<StreamInfo> {
    let has = |n: &str| traits.iter().any(|t| t == n);
    let mut out = Vec::new();
    if has("hi-res-lossless") {
        let (mut sr, mut bd) = (96000, 24);
        for t in traits {
            let parts: Vec<&str> = t.split('-').collect();
            if parts.len() >= 2 {
                if let Some(n) = sscan_int(parts[parts.len() - 2]) {
                    sr = n;
                }
                if let Some(n) = sscan_int(parts[parts.len() - 1]) {
                    bd = n;
                }
                if sr > 0 && bd > 0 {
                    break;
                }
            }
        }
        out.push(stream("ALAC", sr, bd, 0));
    } else if has("lossless") {
        out.push(stream("ALAC", 44100, 16, 0));
    }
    if has("atmos") {
        out.push(stream("E-AC-3", 0, 0, 0));
    }
    out.push(stream("AAC", 0, 0, 256000));
    out
}

fn metadata(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let Some(amp) = &e.amp else {
        return Response::error(503, "apple client unavailable");
    };
    let (tok, language) = (e.token(), lang(r));

    if let Ok(song) = amp.get_song_ctx(&r.ctx, &sf, &id, &language, &tok)
        && let Some(d) = song.data.as_ref().and_then(|d| d.first())
    {
        let a = &d.attributes;
        return Response::json(
            200,
            &Meta {
                id,
                kind: "song",
                title: a.name.clone(),
                artist_name: a.artist_name.clone(),
                album_name: a.album_name.clone(),
                duration_ms: a.duration_in_millis,
                artwork_url: fmt_artwork_url(&a.artwork.url, 500),
                has_lyrics: a.has_lyrics,
                has_4k: false,
                has_hdr: false,
                available_streams: Some(streams_from_traits(a.audio_traits.as_deref().unwrap_or(&[]))),
            },
        );
    }
    if let Ok(mv) = amp.get_music_video_ctx(&r.ctx, &sf, &id, &language, &tok)
        && let Some(d) = mv.data.as_ref().and_then(|d| d.first())
    {
        let a = &d.attributes;
        return Response::json(
            200,
            &Meta {
                id,
                kind: "mv",
                title: a.name.clone(),
                artist_name: a.artist_name.clone(),
                album_name: a.album_name.clone(),
                duration_ms: a.duration_in_millis,
                artwork_url: fmt_artwork_url(&a.artwork.url, 500),
                has_lyrics: false,
                has_4k: a.has4k,
                has_hdr: a.has_hdr,
                available_streams: Some(vec![stream("H.264", 0, 0, 0), stream("AAC", 0, 0, 0)]),
            },
        );
    }
    if let Ok(album) = amp.get_album_ctx(&r.ctx, &sf, &id, &language, &tok)
        && let Some(d) = album.data.as_ref().and_then(|d| d.first())
    {
        let a = &d.attributes;
        return Response::json(
            200,
            &Meta {
                id,
                kind: "album",
                title: a.name.clone(),
                artist_name: a.artist_name.clone(),
                album_name: String::new(),
                duration_ms: 0,
                artwork_url: fmt_artwork_url(&a.artwork.url, 500),
                has_lyrics: false,
                has_4k: false,
                has_hdr: false,
                available_streams: None,
            },
        );
    }
    Response::error(404, "asset not found")
}

fn artwork(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let size = artwork_size(&r.query("size"));
    let (Some(amp), Some(http)) = (&e.amp, &e.artwork_http) else {
        return Response::error(503, "apple client unavailable");
    };
    let (tok, language) = (e.token(), lang(r));
    let raw = if let Ok(song) = amp.get_song_ctx(&r.ctx, &sf, &id, &language, &tok)
        && let Some(d) = song.data.as_ref().and_then(|d| d.first())
    {
        d.attributes.artwork.url.clone()
    } else if let Ok(mv) = amp.get_music_video_ctx(&r.ctx, &sf, &id, &language, &tok)
        && let Some(d) = mv.data.as_ref().and_then(|d| d.first())
    {
        d.attributes.artwork.url.clone()
    } else {
        return Response::error(404, "not found");
    };
    let Ok((resp, headers)) = http.get_with_headers(&r.ctx, &fmt_artwork_url(&raw, size), &[]) else {
        return Response::error(502, "artwork fetch failed");
    };
    // An error page from the CDN must not be served as the image with a day's cache lifetime.
    if resp.status != 200 {
        return Response::error(502, "artwork not available");
    }
    let ctype = headers
        .iter()
        .find(|(k, _)| k == "content-type")
        .map_or("", |(_, v)| v.as_str());
    Response::new(200)
        .header("Content-Type", ctype)
        .header("Cache-Control", "public, max-age=86400")
        .body(Body::Stream(resp.body))
}

static LYRIC_TYPE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z-]{1,32}$").expect("static regex"));

fn lyrics(e: &Engine, r: &Request) -> Response {
    let id = r.param("id").to_owned();
    let mut sf = r.query("sf");
    if sf.is_empty() {
        sf = e.storefront();
    }
    let mut format = r.query("format");
    if format.is_empty() {
        format = "lrc".into();
    }
    let mut lrc_type = r.query("type");
    if lrc_type.is_empty() {
        lrc_type = "lyrics".into();
    }
    // These become amp-api path segments on a request carrying the user's media-user-token, so only plain single segments
    // pass (the renderer uses "lyrics" and "syllable-lyrics").
    if !CATALOG_ID_RE.is_match(&id) || !CATALOG_ID_RE.is_match(&sf) || !LYRIC_TYPE_RE.is_match(&lrc_type) {
        return Response::error(400, "invalid id, storefront or type");
    }
    let Some(l) = &e.lyrics else {
        return Response::error(503, "apple client unavailable");
    };
    let mut_ = e.media_user_token();
    match l.get_context(&r.ctx, &sf, &id, &lrc_type, &lang(r), &format, &e.token(), &mut_) {
        Err(err) => Response::error(404, &err.to_string()),
        Ok(text) => {
            let ctype = match format.as_str() {
                "ttml" => "application/xml; charset=utf-8",
                "vtt" => "text/vtt; charset=utf-8",
                _ => "text/plain; charset=utf-8",
            };
            Response::text(200, ctype, text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{App, test_request};
    use bad_apple_ampapi::Api;
    use bad_apple_core::context::Context;
    use bad_apple_http::{HttpGet, HttpResponse};
    use std::io::Cursor;

    /// Serves one canned body per URL fragment, 404 otherwise.
    struct Fake(Vec<(&'static str, u16, &'static str)>);

    impl HttpGet for Fake {
        fn get(&self, _: &Context, url: &str, _: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
            for (frag, status, body) in &self.0 {
                if url.contains(frag) {
                    return Ok(HttpResponse {
                        status: *status,
                        body: Box::new(Cursor::new(body.as_bytes().to_vec())),
                    });
                }
            }
            Ok(HttpResponse {
                status: 404,
                body: Box::new(Cursor::new(Vec::new())),
            })
        }
    }

    fn app(fake: Fake) -> App {
        let http: Arc<dyn HttpGet> = Arc::new(fake);
        let mut e = Engine::bare(20025);
        e.amp = Some(Arc::new(Api::new(http.clone())));
        e.artwork_http = Some(http);
        e.set_token("t");
        let e = Arc::new(e);
        let mut a = App::new(e.port);
        register(&e, &mut a.mux);
        super::super::catalog::register(&e, &mut a.mux);
        super::super::audioanalysis::register(&e, &mut a.mux);
        a
    }

    fn get(a: &App, target: &str) -> Response {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut r = test_request("GET", path, "127.0.0.1:20025");
        r.raw_query = query.to_owned();
        a.handle(r)
    }

    const SONG: &str = r#"{"data":[{"attributes":{"name":"N","artistName":"A","albumName":"Al","durationInMillis":1000,
        "hasLyrics":true,"audioTraits":["lossless","atmos"],"artwork":{"url":"https://x/{w}x{h}.jpg"}}}]}"#;

    #[test]
    fn a_song_gets_its_streams_and_sized_artwork() {
        let a = app(Fake(vec![("/songs/1", 200, SONG)]));
        let r = get(&a, "/api/v1/metadata/1?sf=us");
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).expect("json");
        assert_eq!(v["type"], "song");
        assert_eq!(v["artworkUrl"], "https://x/500x500.jpg");
        assert_eq!(v["hasLyrics"], true);
        assert!(v.get("has4k").is_none());
        let codecs: Vec<_> = v["availableStreams"]
            .as_array()
            .expect("streams")
            .iter()
            .map(|s| s["codec"].as_str().unwrap_or("").to_owned())
            .collect();
        assert_eq!(codecs, ["ALAC", "E-AC-3", "AAC"]);
    }

    #[test]
    fn an_unknown_asset_is_404_and_a_hostile_id_400() {
        let a = app(Fake(vec![]));
        assert_eq!(get(&a, "/api/v1/metadata/1").status, 404);
        let r = get(&a, "/api/v1/metadata/1?sf=..");
        assert_eq!((r.status, r.bytes()), (400, &b"invalid id or storefront\n"[..]));
    }

    #[test]
    fn artwork_is_proxied_with_a_cache_lifetime() {
        let a = app(Fake(vec![
            ("/songs/1", 200, SONG),
            ("x/100x100.jpg", 200, "IMG"),
            ("x/50x50.jpg", 200, "IMG"),
        ]));
        let r = get(&a, "/api/v1/artwork/1?size=10");
        assert_eq!(r.status, 200);
        assert_eq!(r.get("Cache-Control"), Some("public, max-age=86400"));
        let r = get(&a, "/api/v1/artwork/1?size=100");
        assert_eq!(r.status, 200);
        let a = app(Fake(vec![("/songs/1", 200, SONG)]));
        assert_eq!(get(&a, "/api/v1/artwork/1?size=100").status, 502);
    }

    #[test]
    fn artwork_urls_take_their_size_and_the_size_is_clamped() {
        assert_eq!(
            fmt_artwork_url("https://cdn.example.com/{w}x{h}bb.jpg", 300),
            "https://cdn.example.com/300x300bb.jpg"
        );
        assert!(fmt_artwork_url("{w}/{h}/img.jpg", 0).contains('0'));
        for (q, want) in [
            ("0", 50),
            ("-100", 50),
            ("49", 50),
            ("3001", 3000),
            ("99999", 3000),
            ("", 500),
            ("abc", 500),
        ] {
            assert_eq!(artwork_size(q), want, "size={q:?}");
        }
        for s in [50, 500, 1000, 3000] {
            assert_eq!(artwork_size(&s.to_string()), s);
        }
    }

    #[test]
    fn the_streams_of_a_song_follow_its_traits() {
        let t = |v: &[&str]| streams_from_traits(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let streams = t(&[]);
        assert_eq!(streams.len(), 1, "AAC is the only baseline stream");
        assert_eq!(streams[0].codec, "AAC");
        let codecs = |v: &[StreamInfo]| v.iter().map(|s| s.codec.clone()).collect::<Vec<_>>();
        assert_eq!(codecs(&t(&["lossless"])), ["ALAC", "AAC"]);
        assert!(codecs(&t(&["atmos"])).contains(&"E-AC-3".to_owned()));
        let hi = t(&["hi-res-lossless"]);
        let alac = hi.iter().find(|s| s.codec == "ALAC").expect("ALAC for hi-res-lossless");
        assert!(
            alac.sample_rate != 0 && alac.bit_depth != 0,
            "hi-res ALAC has a rate and a depth"
        );
    }

    #[test]
    fn traits_map_to_streams_like_go() {
        let t = |v: &[&str]| streams_from_traits(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(t(&[]), [stream("AAC", 0, 0, 256000)]);
        assert_eq!(t(&["hi-res-lossless"])[0], stream("ALAC", 96000, 24, 0));
        assert_eq!(
            t(&["lossless-192000-24", "hi-res-lossless"])[0],
            stream("ALAC", 192000, 24, 0)
        );
    }

    #[test]
    fn recommendations_validate_their_query() {
        let a = app(Fake(vec![]));
        for (q, msg) in [
            ("limit=0", "limit must be 1-50"),
            ("limit=x", "limit must be 1-50"),
            ("offset=-1", "invalid offset"),
            ("types=A", "invalid types filter"),
        ] {
            let r = get(&a, &format!("/api/v1/recommendations?{q}"));
            assert_eq!((r.status, r.bytes()), (400, format!("{msg}\n").as_bytes()), "{q}");
        }
        let r = get(&a, "/api/v1/recommendations?limit=5&types=albums,playlists");
        assert_eq!(r.status, 401);
    }

    #[test]
    fn audio_analysis_is_trimmed_in_go_field_order() {
        let body = r#"{"data":[{"relationships":{"audio-analysis":{"data":[{"attributes":{
            "fadeIn":{"startInMilliseconds":0,"endInMilliseconds":1500},"bpm":120,"key":"C","loudness":{"main":-7.5}}}]}}}]}"#;
        let a = app(Fake(vec![("/songs/9", 200, body)]));
        let r = get(&a, "/api/v1/audioanalysis/9");
        assert_eq!(
            String::from_utf8_lossy(r.bytes()),
            "{\"assetId\":\"9\",\"fadeIn\":{\"startMs\":0,\"endMs\":1500},\"bpm\":120,\"key\":\"C\",\"loudness\":{\"main\":-7.5}}\n"
        );
        assert_eq!(r.get("Cache-Control"), Some("private, max-age=86400"));
        let a = app(Fake(vec![("/songs/9", 200, r#"{"data":[]}"#)]));
        assert_eq!(get(&a, "/api/v1/audioanalysis/9").status, 204);
        let a = app(Fake(vec![]));
        assert_eq!(get(&a, "/api/v1/audioanalysis/9").status, 502);
    }

    #[test]
    fn lang_takes_the_first_accept_language_tag() {
        let mut r = test_request("GET", "/", "h");
        assert_eq!(lang(&r), "en-US");
        r.headers.push(("accept-language".into(), "fr-CA;q=0.9, en".into()));
        assert_eq!(lang(&r), "fr-CA");
    }
}

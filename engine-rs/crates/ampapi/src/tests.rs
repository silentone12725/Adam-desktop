use std::collections::VecDeque;
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex};

use bad_apple_core::context::Context;
use bad_apple_http::{HttpGet, HttpResponse};
use flate2::read::GzDecoder;
use serde_json::{Value, json};

use super::*;

fn gz_lines(name: &str) -> Vec<Value> {
    let path = format!("{}/../../testdata/compat/ampapi/{name}", env!("CARGO_MANIFEST_DIR"));
    let mut text = String::new();
    GzDecoder::new(std::fs::File::open(path).unwrap())
        .read_to_string(&mut text)
        .unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

type Request = (String, Vec<(String, String)>);

/// Replays a script of replies in order and records the requests; past the end it answers 500 `{}` as the
/// oracle's transport does.
#[derive(Default)]
struct Fake {
    script: Mutex<VecDeque<(u16, String)>>,
    reqs: Mutex<Vec<Request>>,
}

impl Fake {
    fn new(script: Vec<(u16, String)>) -> Arc<Fake> {
        Arc::new(Fake {
            script: Mutex::new(script.into()),
            reqs: Mutex::default(),
        })
    }
}

impl HttpGet for Fake {
    fn get(&self, _ctx: &Context, url: &str, headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        self.reqs.lock().unwrap().push((
            url.to_string(),
            headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        let (status, body) = self.script.lock().unwrap().pop_front().unwrap_or((500, "{}".into()));
        Ok(HttpResponse {
            status,
            body: Box::new(Cursor::new(body.into_bytes())),
        })
    }
}

fn round<T>(input: &str) -> Result<String, ()>
where
    T: for<'de> Deserialize<'de> + serde::Serialize + Default,
{
    let mut de = serde_json::Deserializer::from_str(input);
    match Option::<T>::deserialize(&mut de) {
        Ok(v) => Ok(serde_json::to_string(&v.unwrap_or_default()).unwrap()),
        Err(_) => Err(()),
    }
}

#[test]
fn response_types_decode_and_write_as_go_does() {
    let cases = gz_lines("decode.jsonl.gz");
    assert!(cases.len() > 2000);
    for c in &cases {
        let (ty, input) = (c["type"].as_str().unwrap(), c["input"].as_str().unwrap());
        let got = match ty {
            "AlbumResp" => round::<AlbumResp>(input),
            "SongResp" => round::<SongResp>(input),
            "MusicVideoResp" => round::<MusicVideoResp>(input),
            "PlaylistResp" => round::<PlaylistResp>(input),
            "TrackResp" => round::<TrackResp>(input),
            "LibraryPlaylistTrackResp" => round::<LibraryPlaylistTrackResp>(input),
            "SearchResp" => round::<SearchResp>(input),
            other => panic!("unknown type {other}"),
        };
        if c["err"].as_bool().unwrap() {
            assert!(got.is_err(), "{ty}: Go rejected {input}, Rust read it");
        } else {
            let got = got.unwrap_or_else(|_| panic!("{ty}: Go read {input}, Rust rejected it"));
            let (a, b): (Value, Value) = (
                serde_json::from_str(&got).unwrap(),
                serde_json::from_str(c["out"].as_str().unwrap()).unwrap(),
            );
            assert_eq!(a, b, "{ty}: {input}");
        }
    }
}

fn classify(err: &anyhow::Error) -> String {
    if let Some(se) = err.downcast_ref::<StatusError>() {
        return format!("status {} {}", se.status, String::from_utf8_lossy(&se.body));
    }
    if err.downcast_ref::<NullResponse>().is_some() {
        return "null".into();
    }
    if err.chain().any(|e| e.is::<serde_json::Error>()) {
        return "json".into();
    }
    err.to_string()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn to<T: serde::Serialize>(r: Result<T, anyhow::Error>) -> Result<Value, anyhow::Error> {
    r.map(|v| serde_json::to_value(v).unwrap())
}

fn run(fn_name: &str, a: &[&str], api: &Api) -> (Result<Value, anyhow::Error>, bool) {
    let ctx = Context::background();
    match fn_name {
        "album" => (to(api.get_album(a[0], a[1], a[2], a[3])), false),
        "album_ctx" => (to(api.get_album_ctx(&ctx, a[0], a[1], a[2], a[3])), false),
        "song" => (to(api.get_song_ctx(&ctx, a[0], a[1], a[2], a[3])), false),
        "mv" => (to(api.get_music_video_ctx(&ctx, a[0], a[1], a[2], a[3])), false),
        "playlist" => (to(api.get_playlist(a[0], a[1], a[2], a[3])), false),
        "playlist_ctx" => (to(api.get_playlist_ctx(&ctx, a[0], a[1], a[2], a[3], a[4])), false),
        "library" => (to(api.get_library_playlist_tracks(&ctx, a[0], a[1], a[2], a[3])), false),
        "recs" => {
            let Some(kind) = RecommendationKind::parse(a[0]) else {
                return (Err(anyhow!("unknown recommendation kind {:?}", a[0])), false);
            };
            let opt = RecommendationsOptions {
                language: a[3].into(),
                limit: a[4].parse().unwrap(),
                offset: a[5].parse().unwrap(),
                types: a[6].into(),
            };
            let r = api.get_recommendations(&ctx, kind, a[1], a[2], &opt);
            (r.map(|b| Value::String(String::from_utf8(b).unwrap())), false)
        }
        "pages" => {
            let (v, e) = api.fetch_track_pages_partial(&ctx, a[0], a[1], a[2]);
            let out = if v.is_empty() {
                Value::Null
            } else {
                serde_json::to_value(v).unwrap()
            };
            (e.map_or(Ok(out), Err), true)
        }
        "token" => (api.get_token(&ctx).map(Value::String), false),
        other => panic!("unknown fn {other}"),
    }
}

#[test]
fn fetchers_send_and_return_what_go_does() {
    let cases = gz_lines("calls.jsonl.gz");
    assert!(cases.len() >= 3000);
    let mut ok = 0;
    for c in &cases {
        let script = c["script"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["status"].as_u64().unwrap() as u16, s(&r["body"]).to_string()))
            .collect();
        let fake = Fake::new(script);
        let api = Api::new(fake.clone());
        let args: Vec<&str> = c["args"]
            .as_array()
            .map(|a| a.iter().map(s).collect())
            .unwrap_or_default();
        let fn_name = s(&c["fn"]);
        let (res, _) = run(fn_name, &args, &api);
        let ctxt = format!("{fn_name} {args:?} script {}", c["script"]);

        let want_reqs = c["reqs"].as_array().cloned().unwrap_or_default();
        let got_reqs = fake.reqs.lock().unwrap().clone();
        assert_eq!(got_reqs.len(), want_reqs.len(), "{ctxt}: request count");
        for ((url, headers), want) in got_reqs.iter().zip(&want_reqs) {
            assert_eq!(url, s(&want["url"]), "{ctxt}");
            let mut got: Vec<_> = headers.clone();
            got.sort();
            let mut exp: Vec<(String, String)> = want["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), s(v).to_string()))
                .collect();
            exp.sort();
            assert_eq!(got, exp, "{ctxt}: headers of {url}");
        }

        let want_err = s(&c["err"]);
        match &res {
            Err(e) => assert_eq!(classify(e), want_err, "{ctxt}"),
            Ok(v) => {
                assert_eq!(want_err, "", "{ctxt}: Go failed with {want_err:?}");
                let want: Value = serde_json::from_str(s(&c["out"])).unwrap();
                // recs and token return a plain string; the others compare as JSON documents
                let want = if fn_name == "recs" || fn_name == "token" {
                    serde_json::from_str(s(&c["out"])).unwrap_or(want)
                } else {
                    want
                };
                assert_eq!(*v, want, "{ctxt}");
                ok += 1;
            }
        }
    }
    assert!(ok > 500, "only {ok} cases succeeded");
}

#[test]
fn null_body_is_an_error_where_go_panics_or_returns_nil() {
    let api = Api::new(Fake::new(vec![(200, "null".into())]));
    let e = api.get_album("us", "1", "en", "tok").unwrap_err();
    assert!(e.downcast_ref::<NullResponse>().is_some());
}

#[test]
fn token_scrape_and_recommendation_errors() {
    const JWT: &str = "eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJ4In0.c2ln-_=";
    let fake = Fake::new(vec![
        (200, r#"<script src="/assets/index~abc123.js"></script>"#.into()),
        (200, format!(r#"var x=1;const t="{JWT}";"#)),
    ]);
    let api = Api::new(fake.clone());
    assert_eq!(api.get_token(&Context::background()).unwrap(), JWT);
    let reqs = fake.reqs.lock().unwrap();
    assert_eq!(reqs[0].0, "https://music.apple.com");
    assert_eq!(reqs[1].0, "https://music.apple.com/assets/index~abc123.js");
    drop(reqs);

    let api = Api::new(Fake::new(vec![(403, "expired".into())]));
    let e = api
        .get_recommendations(
            &Context::background(),
            RecommendationKind::Recommendations,
            "tok",
            "u",
            &RecommendationsOptions::default(),
        )
        .unwrap_err();
    let se = e.downcast_ref::<StatusError>().unwrap();
    assert_eq!((se.status, se.body.as_slice()), (403, b"expired".as_slice()));
    assert!(e.to_string().contains("403"));
    assert_eq!(json!(RecommendationKind::parse("bogus").is_none()), json!(true));
}

struct Endless;

impl HttpGet for Endless {
    fn get(&self, _ctx: &Context, _url: &str, _headers: &[(&str, &str)]) -> anyhow::Result<HttpResponse> {
        Ok(HttpResponse {
            status: 200,
            body: Box::new(Cursor::new(br#"{"next":"/again","data":[]}"#.to_vec())),
        })
    }
}

#[test]
fn runaway_pagination_stops_at_the_page_cap() {
    let api = Api::new(Arc::new(Endless));
    let e = api
        .fetch_track_pages(&Context::background(), "/again", "tok", "")
        .unwrap_err();
    assert!(e.to_string().contains("exceeded"), "{e}");
    assert!(e.to_string().contains("200"));
}

#[test]
fn track_pages_follow_next_and_send_the_user_token_on_every_page() {
    let fake = Fake::new(vec![
        (200, r#"{"next":"/p3","data":[{"id":"2"}]}"#.into()),
        (200, r#"{"data":[{"id":"3"}]}"#.into()),
    ]);
    let api = Api::new(fake.clone());
    let got = api
        .fetch_track_pages(&Context::background(), "/p2", "tok", "mut")
        .unwrap();
    assert_eq!(got.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["2", "3"]);
    let reqs = fake.reqs.lock().unwrap();
    assert!(
        reqs.iter()
            .all(|(_, h)| h.contains(&("Media-User-Token".into(), "mut".into())))
    );
    assert_eq!(
        reqs[0].0,
        "https://amp-api.music.apple.com/p2?extend=editorialVideo%2CextendedAssetUrls&include=artists&omit%5Bresource%5D=autos"
    );
}

#[test]
fn a_playlist_keeps_its_partial_tracks_but_an_album_fails_when_a_page_fails() {
    let first = r#"{"data":[{"id":"p","relationships":{"tracks":{"next":"/p2","data":[{"id":"t1"}]}}}]}"#;
    let api = Api::new(Fake::new(vec![(200, first.into()), (500, "x".into())]));
    let got = api
        .get_playlist_ctx(&Context::background(), "us", "p", "en", "tok", "usermut")
        .unwrap();
    assert_eq!(
        got.data.unwrap()[0].relationships.tracks.data.as_ref().unwrap().len(),
        1
    );

    let api = Api::new(Fake::new(vec![(200, first.into()), (500, "x".into())]));
    assert!(api.get_album("us", "p", "en", "tok").is_err());
}

#[test]
fn caller_values_are_escaped_into_the_path() {
    let fake = Fake::new(vec![(200, r#"{"data":[{"id":"1"}]}"#.into())]);
    let api = Api::new(fake.clone());
    api.get_song_ctx(&Context::background(), "us/../x", "a b/c", "en", "tok")
        .unwrap();
    let url = fake.reqs.lock().unwrap()[0].0.clone();
    assert!(
        url.contains("us%2F..%2Fx") && url.contains("a%20b%2Fc") && !url.contains("/../"),
        "{url}"
    );
}

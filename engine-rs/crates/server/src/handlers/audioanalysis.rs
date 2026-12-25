//! `handlers_audioanalysis.go`: cross-fade timing and loudness data from Apple's audio-analysis relationship.

use std::sync::Arc;

use bad_apple_ampapi::USER_AGENT;
use bad_apple_core::gourl::Values;
use serde::{Deserialize, Serialize};

use super::catalog_params;
use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

/// `registerAudioAnalysisRoutes`.
pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    let e = e.clone();
    mux.handle("GET /api/v1/audioanalysis/{id}", Arc::new(move |r| analysis(&e, &r)));
}

#[derive(Deserialize, Default)]
struct Fade {
    #[serde(rename = "startInMilliseconds", default)]
    start: i64,
    #[serde(rename = "endInMilliseconds", default)]
    end: i64,
}

#[derive(Deserialize, Default)]
struct Loudness {
    #[serde(default)]
    beginning: f64,
    #[serde(default)]
    main: f64,
    #[serde(default)]
    ending: f64,
}

#[derive(Deserialize, Default)]
struct Attributes {
    #[serde(rename = "fadeIn")]
    fade_in: Option<Fade>,
    #[serde(rename = "fadeOut")]
    fade_out: Option<Fade>,
    #[serde(default)]
    bpm: f64,
    #[serde(default)]
    key: String,
    loudness: Option<Loudness>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    attributes: Attributes,
}

#[derive(Deserialize)]
struct Rel {
    #[serde(default)]
    data: Vec<Item>,
}

#[derive(Deserialize, Default)]
struct Relationships {
    #[serde(rename = "audio-analysis")]
    audio_analysis: Option<Rel>,
}

#[derive(Deserialize)]
struct Song {
    #[serde(default)]
    relationships: Relationships,
}

#[derive(Deserialize)]
struct Outer {
    #[serde(default)]
    data: Vec<Song>,
}

/// A float as Go writes it: a whole number has no fraction.
fn go_f64<S: serde::Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

fn zero_f64(v: &f64) -> bool {
    *v == 0.0
}

#[derive(Serialize)]
struct OutFade {
    #[serde(rename = "startMs")]
    start: i64,
    #[serde(rename = "endMs")]
    end: i64,
}

#[derive(Serialize)]
struct OutLoudness {
    #[serde(skip_serializing_if = "zero_f64", serialize_with = "go_f64")]
    beginning: f64,
    #[serde(skip_serializing_if = "zero_f64", serialize_with = "go_f64")]
    main: f64,
    #[serde(skip_serializing_if = "zero_f64", serialize_with = "go_f64")]
    ending: f64,
}

/// `AudioAnalysisResponse`, fields in Go's declaration order.
#[derive(Serialize)]
struct Out {
    #[serde(rename = "assetId")]
    asset_id: String,
    #[serde(rename = "fadeIn", skip_serializing_if = "Option::is_none")]
    fade_in: Option<OutFade>,
    #[serde(rename = "fadeOut", skip_serializing_if = "Option::is_none")]
    fade_out: Option<OutFade>,
    #[serde(skip_serializing_if = "zero_f64", serialize_with = "go_f64")]
    bpm: f64,
    #[serde(skip_serializing_if = "String::is_empty")]
    key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    loudness: Option<OutLoudness>,
}

impl Out {
    fn fade(f: &Fade) -> OutFade {
        OutFade {
            start: f.start,
            end: f.end,
        }
    }
}

fn analysis(e: &Engine, r: &Request) -> Response {
    let (sf, id) = match catalog_params(e, r) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let q = r.query("token");
    let mut token = q.strip_prefix("Bearer ").unwrap_or(&q).to_owned();
    if token.is_empty() {
        token = e.token();
    }
    if token.is_empty() {
        let Some(amp) = &e.amp else {
            return Response::error(500, "token: no Apple client");
        };
        match amp.get_token(&r.ctx) {
            Ok(t) => token = t,
            Err(err) => return Response::error(500, &format!("token: {err}")),
        }
    }
    let Some(http) = &e.artwork_http else {
        return Response::error(502, "audio-analysis fetch: no client");
    };
    let mut query = Values::new();
    query.set("include", "audio-analysis");
    query.set("extend", "extendedAssetUrls");
    let url = format!(
        "https://amp-api.music.apple.com/v1/catalog/{sf}/songs/{id}?{}",
        query.encode()
    );
    let auth = format!("Bearer {token}");
    let headers = [
        ("Authorization", auth.as_str()),
        ("Origin", "https://music.apple.com"),
        ("User-Agent", USER_AGENT),
    ];
    let mut resp = match http.get(&r.ctx, &url, &headers) {
        Ok(x) => x,
        Err(err) => return Response::error(502, &format!("audio-analysis fetch: {err}")),
    };
    if resp.status != 200 {
        return Response::error(502, &format!("audio-analysis: HTTP {}", resp.status));
    }
    let mut body = Vec::new();
    if std::io::Read::read_to_end(&mut resp.body, &mut body).is_err() {
        return Response::error(502, "audio-analysis decode: read failed");
    }
    let outer: Outer = match serde_json::Deserializer::from_slice(&body)
        .into_iter::<Outer>()
        .next()
        .unwrap_or_else(|| Err(serde::de::Error::custom("EOF")))
    {
        Ok(o) => o,
        Err(err) => return Response::error(502, &format!("audio-analysis decode: {err}")),
    };
    let Some(first) = outer
        .data
        .first()
        .and_then(|s| s.relationships.audio_analysis.as_ref())
        .and_then(|a| a.data.first())
    else {
        return Response::new(204); // analysis not available for this track
    };
    let a = &first.attributes;
    let out = Out {
        asset_id: id,
        fade_in: a.fade_in.as_ref().map(Out::fade),
        fade_out: a.fade_out.as_ref().map(Out::fade),
        bpm: a.bpm,
        key: a.key.clone(),
        loudness: a.loudness.as_ref().map(|l| OutLoudness {
            beginning: l.beginning,
            main: l.main,
            ending: l.ending,
        }),
    };
    let mut resp = Response::json(200, &out);
    resp.set("Cache-Control", "private, max-age=86400"); // analysis is stable per track
    resp
}

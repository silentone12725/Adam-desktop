//! `/api/v1/eq/*`: the headphone EQ (AutoEQ) the Go engine never exposed. Rust-only routes, so they are not in the Go
//! contract. The stored settings (`~/.config/adam/eq.json`) are what the FFmpeg binaural stage applies; the VLC and MSE paths
//! do not use them.

use std::sync::Arc;

use bad_apple_dsp::autoeq::{self, AutoEq, Band, Settings};
use serde::Deserialize;
use serde_json::json;

use crate::app::{Handler, Request, Response};
use crate::engine::Engine;
use crate::router::Mux;

/// Body limit for settings and imports: a parametric EQ is a few hundred bytes.
const MAX_BODY: usize = 64 << 10;
/// Most bands one EQ may hold (AutoEQ's own files have 10).
const MAX_BANDS: usize = 32;
/// Longest value of a model/source/form/rig/target field; these go into autoeq.app URLs and cache file names.
const MAX_FIELD: usize = 200;

fn handler(f: impl Fn(Request) -> Response + Send + Sync + 'static) -> Handler {
    Arc::new(f)
}

pub fn register(e: &Arc<Engine>, mux: &mut Mux<Handler>) {
    macro_rules! route {
        ($pat:expr, $f:ident) => {{
            let e = e.clone();
            mux.handle($pat, handler(move |r| $f(&e, r)));
        }};
    }
    route!("GET /api/v1/eq", get_settings);
    route!("PUT /api/v1/eq", put_settings);
    route!("DELETE /api/v1/eq", delete_settings);
    route!("GET /api/v1/eq/models", models);
    route!("GET /api/v1/eq/targets", targets);
    route!("GET /api/v1/eq/bands", bands);
    route!("GET /api/v1/eq/response", response);
    route!("POST /api/v1/eq/apply", apply);
    route!("GET /api/v1/eq/export", export);
    route!("POST /api/v1/eq/import", import);
    route!("GET /api/v1/spatial", get_spatial);
    route!("PUT /api/v1/spatial", put_spatial);
    route!("GET /api/v1/cavern", get_cavern);
    route!("POST /api/v1/cavern/install", install_cavern);
}

/// The client, or the 503 a build with no EQ answers.
#[allow(clippy::result_large_err)]
fn client(e: &Engine) -> Result<&Arc<AutoEq>, Response> {
    e.autoeq.as_ref().ok_or_else(|| Response::error(503, "EQ unavailable"))
}

fn fail(status: u16, what: &str, err: impl std::fmt::Display) -> Response {
    eprintln!("WARN eq: {what}: {err}");
    Response::error(status, &format!("{what} failed"))
}

/// A field that ends up in a URL and a file name: printable, bounded.
fn clean_field(name: &str, v: &str, required: bool) -> Result<String, Response> {
    let v = v.trim();
    if v.is_empty() && required {
        return Err(Response::error(400, &format!("{name} is required")));
    }
    if v.len() > MAX_FIELD || v.chars().any(char::is_control) {
        return Err(Response::error(400, &format!("invalid {name}")));
    }
    Ok(v.to_owned())
}

/// What picks one headphone and target: `name` and `source` are needed, `form`, `rig` and `target` have defaults.
struct Pick {
    name: String,
    source: String,
    form: String,
    rig: String,
    target: String,
}

fn pick(get: impl Fn(&str) -> String) -> Result<Pick, Response> {
    let form = clean_field("form", &get("form"), false)?;
    Ok(Pick {
        name: clean_field("name", &get("name"), true)?,
        source: clean_field("source", &get("source"), true)?,
        form: if form.is_empty() { "over-ear".to_owned() } else { form },
        rig: clean_field("rig", &get("rig"), false)?,
        target: clean_field("target", &get("target"), false)?,
    })
}

/// What an Atmos track would be rendered to now, and the output layout that is chosen. `mode` is the renderer that exists:
/// `speakers-*` (Cavern to a speaker layout), `binaural-lossless` (Cavern to headphones), `binaural` (FFmpeg) or null.
fn spatial(e: &Engine) -> Response {
    let layout = e.spatial_dir.as_deref().map_or(
        bad_apple_dsp::cavern::Layout::Binaural,
        bad_apple_dsp::spatial::load_layout_in,
    );
    let (cavern, ffmpeg) = (
        bad_apple_dsp::cavern::is_available(),
        bad_apple_dsp::ffmpeg::Env::system().has_ffmpeg(),
    );
    let mode = bad_apple_dsp::spatial::mode_in(cavern, ffmpeg, layout).map(|m| m.label());
    let layouts: Vec<_> = bad_apple_dsp::cavern::Layout::ALL
        .into_iter()
        .map(|l| json!({"name": l.name(), "channels": l.channels()}))
        .collect();
    Response::json(
        200,
        &json!({"mode": mode, "cavern": cavern, "ffmpeg": ffmpeg, "layout": layout.name(), "layouts": layouts}),
    )
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct LayoutBody {
    layout: String,
}

static INSTALLER: std::sync::OnceLock<bad_apple_dsp::cavern_install::Installer> = std::sync::OnceLock::new();

fn installer() -> &'static bad_apple_dsp::cavern_install::Installer {
    INSTALLER.get_or_init(bad_apple_dsp::cavern_install::Installer::new)
}

/// Whether Cavern rendering is there, what an install needs, and how a running install is doing.
fn get_cavern(_: &Engine, _: Request) -> Response {
    use bad_apple_dsp::cavern_install as ci;
    let found = bad_apple_dsp::cavern::cavern_binary();
    Response::json(
        200,
        &json!({
            "supported": !cfg!(windows),
            "installed": found.is_some(),
            "path": found,
            "git": ci::tool_version("git").is_some(),
            "dotnet": ci::tool_version("dotnet"),
            "commit": ci::CAVERN_COMMIT,
            "install": installer().status(),
        }),
    )
}

/// Builds CavernPipeServer from the pinned commit in the background; progress is on `GET /api/v1/cavern`. The app asks only
/// after the user has accepted Cavern's licence.
fn install_cavern(_: &Engine, _: Request) -> Response {
    if cfg!(windows) {
        return Response::error(501, "Cavern rendering is not available on Windows");
    }
    if !installer().start(bad_apple_dsp::cavern_install::build_and_install) {
        return Response::error(409, "an install is already running");
    }
    Response::json(202, &json!({"install": installer().status()}))
}

fn get_spatial(e: &Engine, _: Request) -> Response {
    spatial(e)
}

/// Chooses the output layout of Atmos rendering: `binaural` or a speaker layout. It applies to tracks opened afterwards.
fn put_spatial(e: &Engine, r: Request) -> Response {
    let Some(dir) = e.spatial_dir.as_deref() else {
        return Response::error(503, "spatial audio unavailable");
    };
    if r.body.len() > 1024 {
        return Response::error(413, "request body too large");
    }
    let Ok(b) = serde_json::from_slice::<LayoutBody>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    let Some(layout) = bad_apple_dsp::cavern::Layout::parse(&b.layout) else {
        return Response::error(400, "unknown layout: use binaural, 5.1, 7.1, 7.1.2 or 7.1.4");
    };
    if let Err(err) = bad_apple_dsp::spatial::save_layout_in(dir, layout) {
        return fail(500, "saving the layout", err);
    }
    spatial(e)
}

fn get_settings(e: &Engine, _: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match eq.load_settings() {
        Ok(s) => Response::json(200, &s),
        Err(err) => fail(500, "reading the EQ", err),
    }
}

/// Checks what a client may store: finite numbers in a sane range, a known filter type, a bounded band count.
fn validate(s: &Settings) -> Result<(), String> {
    if !s.preamp.is_finite() || !(-60.0..=20.0).contains(&s.preamp) {
        return Err("preamp must be between -60 and 20 dB".into());
    }
    if s.bands.len() > MAX_BANDS {
        return Err(format!("at most {MAX_BANDS} bands"));
    }
    for (i, b) in s.bands.iter().enumerate() {
        validate_band(i, b)?;
    }
    Ok(())
}

fn validate_band(i: usize, b: &Band) -> Result<(), String> {
    if !matches!(b.kind.as_str(), "PK" | "LSC" | "HSC") {
        return Err(format!("band {}: type must be PK, LSC or HSC", i + 1));
    }
    if !b.freq.is_finite() || !(10.0..=24000.0).contains(&b.freq) {
        return Err(format!("band {}: frequency must be between 10 and 24000 Hz", i + 1));
    }
    if !b.gain.is_finite() || !(-40.0..=40.0).contains(&b.gain) {
        return Err(format!("band {}: gain must be between -40 and 40 dB", i + 1));
    }
    if !b.q.is_finite() || !(0.05..=100.0).contains(&b.q) {
        return Err(format!("band {}: Q must be between 0.05 and 100", i + 1));
    }
    Ok(())
}

fn save(e: &Engine, eq: &AutoEq, s: &Settings) -> Response {
    if let Err(m) = validate(s) {
        return Response::error(400, &m);
    }
    match eq.save_settings(s) {
        Ok(()) => {
            apply_to_vlc(e, s);
            Response::json(200, s)
        }
        Err(err) => fail(500, "saving the EQ", err),
    }
}

/// Puts the saved EQ on the libvlc player too, so lossless playback follows it (as a ten-band approximation).
pub fn apply_to_vlc(e: &Engine, s: &Settings) {
    if let Some(v) = &e.vlc {
        v.set_equalizer(s.vlc_equalizer());
    }
}

fn put_settings(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if r.body.len() > MAX_BODY {
        return Response::error(413, "request body too large");
    }
    match serde_json::from_slice::<Settings>(&r.body) {
        Ok(s) => save(e, eq, &s),
        Err(_) => Response::error(400, "invalid JSON body"),
    }
}

fn delete_settings(e: &Engine, _: Request) -> Response {
    match client(e) {
        Ok(eq) => save(e, eq, &Settings::default()),
        Err(r) => r,
    }
}

/// `?q=` filters the 8,850-model index by a case-insensitive substring of the name; `limit` (default 100, at most 1000)
/// bounds the answer.
fn models(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let limit = match r.query("limit").as_str() {
        "" => 100,
        v => match v.parse::<usize>() {
            Ok(n) if (1..=1000).contains(&n) => n,
            _ => return Response::error(400, "invalid limit"),
        },
    };
    let q = r.query("q").to_lowercase();
    match eq.fetch_index(&r.ctx) {
        Ok(all) => {
            let hits: Vec<_> = all
                .into_iter()
                .filter(|m| q.is_empty() || m.name.to_lowercase().contains(&q))
                .collect();
            let total = hits.len();
            let shown: Vec<_> = hits.into_iter().take(limit).collect();
            Response::json(200, &json!({"total": total, "models": shown}))
        }
        Err(err) => fail(502, "fetching the headphone list", err),
    }
}

fn targets(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match eq.fetch_targets(&r.ctx) {
        Ok(t) => Response::json(200, &t),
        Err(err) => fail(502, "fetching the target curves", err),
    }
}

fn bands(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let p = match pick(|k| r.query(k)) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match eq.fetch_bands(&r.ctx, &p.source, &p.form, &p.name, &p.rig, &p.target) {
        Ok(s) => Response::json(200, &s),
        Err(err) => fail(502, "fetching the EQ bands", err),
    }
}

fn response(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let p = match pick(|k| r.query(k)) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match eq.fetch_fr(&r.ctx, &p.source, &p.form, &p.name, &p.rig, &p.target) {
        Ok(d) => Response::json(200, &d),
        Err(err) => fail(502, "fetching the frequency response", err),
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct ApplyBody {
    name: String,
    source: String,
    form: String,
    rig: String,
    target: String,
}

/// Fetches a model's bands and stores them as the EQ.
fn apply(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if r.body.len() > MAX_BODY {
        return Response::error(413, "request body too large");
    }
    let Ok(b) = serde_json::from_slice::<ApplyBody>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    let p = match pick(|k| match k {
        "name" => b.name.clone(),
        "source" => b.source.clone(),
        "form" => b.form.clone(),
        "rig" => b.rig.clone(),
        _ => b.target.clone(),
    }) {
        Ok(p) => p,
        Err(r) => return r,
    };
    match eq.fetch_bands(&r.ctx, &p.source, &p.form, &p.name, &p.rig, &p.target) {
        Ok(s) => save(e, eq, &s),
        Err(err) => fail(502, "fetching the EQ bands", err),
    }
}

fn export(e: &Engine, _: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match eq.load_settings() {
        Ok(s) => Response::text(200, "text/plain; charset=utf-8", autoeq::export_apo(&s))
            .header("Content-Disposition", "attachment; filename=\"adam-eq.txt\""),
        Err(err) => fail(500, "reading the EQ", err),
    }
}

/// An EqualizerAPO text file in the body becomes the EQ.
fn import(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if r.body.len() > MAX_BODY {
        return Response::error(413, "request body too large");
    }
    match autoeq::parse_apo(&String::from_utf8_lossy(&r.body)) {
        Ok(s) => save(e, eq, &s),
        Err(_) => Response::error(400, "not an EqualizerAPO file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bad_apple_core::context::Context;

    fn req(method: &str, query: &str, body: &str) -> Request {
        Request {
            method: method.into(),
            path: "/api/v1/eq".into(),
            raw_query: query.into(),
            host: "127.0.0.1".into(),
            headers: vec![],
            body: body.as_bytes().to_vec(),
            params: vec![],
            ctx: Context::background(),
        }
    }

    /// An HTTP client that is never meant to be reached.
    struct NoNet;
    impl bad_apple_http::HttpGet for NoNet {
        fn get(&self, _: &Context, _: &str, _: &[(&str, &str)]) -> anyhow::Result<bad_apple_http::HttpResponse> {
            anyhow::bail!("no network in this test")
        }
    }
    impl bad_apple_http::HttpClient for NoNet {
        fn post(
            &self,
            _: &Context,
            _: &str,
            _: &[(&str, &str)],
            _: &[u8],
        ) -> anyhow::Result<bad_apple_http::HttpResponse> {
            anyhow::bail!("no network in this test")
        }
    }

    fn engine() -> (Engine, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::bare(20025);
        e.autoeq = Some(Arc::new(AutoEq::with(
            Arc::new(NoNet),
            dir.path().join("config"),
            dir.path().join("cache"),
        )));
        (e, dir)
    }

    fn body(r: &Response) -> String {
        String::from_utf8_lossy(r.bytes()).into_owned()
    }

    #[test]
    fn the_cavern_route_reports_what_an_install_needs() {
        let r = get_cavern(&Engine::bare(1), req("GET", "", ""));
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).unwrap();
        for k in ["supported", "installed", "git", "dotnet", "commit", "install"] {
            assert!(v.get(k).is_some(), "{k}");
        }
        assert_eq!(v["commit"], bad_apple_dsp::cavern_install::CAVERN_COMMIT);
        assert_eq!(v["install"]["phase"], "idle");
    }

    #[test]
    fn the_layout_is_chosen_saved_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::bare(1);
        assert_eq!(put_spatial(&e, req("PUT", "", r#"{"layout":"7.1.4"}"#)).status, 503);
        e.spatial_dir = Some(dir.path().to_path_buf());
        let v = |r: Response| serde_json::from_slice::<serde_json::Value>(r.bytes()).unwrap();
        assert_eq!(v(get_spatial(&e, req("GET", "", "")))["layout"], "binaural");
        let r = put_spatial(&e, req("PUT", "", r#"{"layout":"7.1.4"}"#));
        assert_eq!(r.status, 200);
        let got = v(r);
        assert_eq!(got["layout"], "7.1.4");
        assert_eq!(got["layouts"][4], json!({"name": "7.1.4", "channels": 12}));
        assert_eq!(v(get_spatial(&e, req("GET", "", "")))["layout"], "7.1.4");
        for bad in [r#"{"layout":"9.1.6"}"#, r#"{}"#, "nope", r#"{"layout":"5.1","x":1}"#] {
            assert_eq!(put_spatial(&e, req("PUT", "", bad)).status, 400, "{bad}");
        }
        assert_eq!(
            v(get_spatial(&e, req("GET", "", "")))["layout"],
            "7.1.4",
            "a bad request changes nothing"
        );
    }

    #[test]
    fn the_spatial_route_names_the_renderer_and_what_it_found() {
        let r = spatial(&Engine::bare(1));
        assert_eq!(r.status, 200);
        let v: serde_json::Value = serde_json::from_slice(r.bytes()).unwrap();
        let (c, f) = (v["cavern"].as_bool().unwrap(), v["ffmpeg"].as_bool().unwrap());
        let want = if c {
            json!("binaural-lossless")
        } else if f {
            json!("binaural")
        } else {
            serde_json::Value::Null
        };
        assert_eq!(v["mode"], want);
    }

    #[test]
    fn without_a_client_every_route_is_a_503() {
        let e = Engine::bare(1);
        assert_eq!(get_settings(&e, req("GET", "", "")).status, 503);
        assert_eq!(put_settings(&e, req("PUT", "", "{}")).status, 503);
        assert_eq!(models(&e, req("GET", "", "")).status, 503);
        assert_eq!(import(&e, req("POST", "", "")).status, 503);
    }

    #[test]
    fn settings_are_saved_read_exported_imported_and_cleared() {
        let (e, _d) = engine();
        assert_eq!(
            body(&get_settings(&e, req("GET", "", ""))).trim(),
            r#"{"preamp":0,"bands":null}"#
        );
        let put = r#"{"preamp":-3.5,"bands":[{"type":"PK","freq":1000,"gain":-2,"q":1.4,"enabled":true}]}"#;
        let r = put_settings(&e, req("PUT", "", put));
        assert_eq!(r.status, 200, "{}", body(&r));
        let got = get_settings(&e, req("GET", "", ""));
        assert!(body(&got).contains(r#""freq":1000"#), "{}", body(&got));
        let apo = export(&e, req("GET", "", ""));
        assert_eq!(apo.status, 200);
        assert!(body(&apo).contains("Preamp: -3.5 dB"), "{}", body(&apo));
        // clear, then import what was exported
        assert_eq!(delete_settings(&e, req("DELETE", "", "")).status, 200);
        assert!(body(&get_settings(&e, req("GET", "", ""))).contains(r#""bands":null"#));
        let r = import(&e, req("POST", "", &body(&apo)));
        assert_eq!(r.status, 200, "{}", body(&r));
        assert!(body(&r).contains(r#""freq":1000"#), "{}", body(&r));
    }

    #[test]
    fn bad_settings_are_refused_and_nothing_is_stored() {
        let (e, _d) = engine();
        let band = |kind: &str, f: f64, g: f64, q: f64| {
            format!(r#"{{"preamp":0,"bands":[{{"type":"{kind}","freq":{f},"gain":{g},"q":{q},"enabled":true}}]}}"#)
        };
        for (what, b) in [
            ("a type", band("XX", 1000.0, 0.0, 1.0)),
            ("a frequency", band("PK", 5.0, 0.0, 1.0)),
            ("a gain", band("PK", 1000.0, 90.0, 1.0)),
            ("a Q", band("PK", 1000.0, 0.0, 0.0)),
            ("a preamp", r#"{"preamp":99,"bands":[]}"#.to_owned()),
            ("not json", "nope".to_owned()),
        ] {
            let r = put_settings(&e, req("PUT", "", &b));
            assert_eq!(r.status, 400, "{what}: {}", body(&r));
        }
        let many = format!(
            r#"{{"preamp":0,"bands":[{}]}}"#,
            vec![r#"{"type":"PK","freq":100,"gain":1,"q":1,"enabled":true}"#; MAX_BANDS + 1].join(",")
        );
        assert_eq!(put_settings(&e, req("PUT", "", &many)).status, 400);
        assert!(body(&get_settings(&e, req("GET", "", ""))).contains(r#""bands":null"#));
        assert_eq!(import(&e, req("POST", "", "this is not an EQ")).status, 400);
        assert_eq!(put_settings(&e, req("PUT", "", &"x".repeat(MAX_BODY + 1))).status, 413);
    }

    #[test]
    fn lookups_check_their_inputs_before_going_to_the_network() {
        let (e, _d) = engine();
        assert_eq!(bands(&e, req("GET", "source=oratory1990", "")).status, 400);
        assert_eq!(bands(&e, req("GET", "name=HD600", "")).status, 400);
        assert_eq!(bands(&e, req("GET", "name=HD600&source=a%0Ab", "")).status, 400);
        let long = "n".repeat(MAX_FIELD + 1);
        assert_eq!(
            response(&e, req("GET", &format!("name={long}&source=s"), "")).status,
            400
        );
        assert_eq!(apply(&e, req("POST", "", r#"{"name":"HD600"}"#)).status, 400);
        assert_eq!(apply(&e, req("POST", "", r#"{"nope":1}"#)).status, 400);
        assert_eq!(apply(&e, req("POST", "", "x")).status, 400);
        assert_eq!(models(&e, req("GET", "limit=0", "")).status, 400);
        assert_eq!(models(&e, req("GET", "limit=5000", "")).status, 400);
        // a valid request reaches the (absent) network and is a 502, with no detail leaked
        let r = bands(&e, req("GET", "name=HD600&source=oratory1990", ""));
        assert_eq!(r.status, 502);
        assert_eq!(body(&r), "fetching the EQ bands failed\n");
    }
}

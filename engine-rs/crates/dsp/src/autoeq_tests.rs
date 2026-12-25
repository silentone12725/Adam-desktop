//! `apo_test.go` and `autoeq_fetch_test.go`.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use bad_apple_http::{HttpClient, HttpGet, HttpResponse};
use base64::Engine as _;

use crate::autoeq::*;

type Handler = Box<dyn Fn(&str, &str, &[(String, String)], &[u8]) -> (u16, String) + Send + Sync>;

/// `fakeAutoEQ`: routes every request to a handler without touching the network, counting them.
struct Fake {
    handler: Handler,
    hits: AtomicUsize,
}

impl Fake {
    fn call(
        &self,
        ctx: &Context,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpResponse> {
        if let Some(e) = ctx.err() {
            return Err(anyhow!("{e}"));
        }
        self.hits.fetch_add(1, Ordering::SeqCst);
        let h: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let (status, text) = (self.handler)(method, url, &h, body);
        Ok(HttpResponse {
            status,
            body: Box::new(Cursor::new(text.into_bytes())),
        })
    }
}

impl HttpGet for Fake {
    fn get(&self, ctx: &Context, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        self.call(ctx, "GET", url, headers, b"")
    }
}

impl HttpClient for Fake {
    fn post(&self, ctx: &Context, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpResponse> {
        self.call(ctx, "POST", url, headers, body)
    }
}

struct T {
    eq: AutoEq,
    fake: Arc<Fake>,
    config: PathBuf,
    cache: PathBuf,
    _dir: tempfile::TempDir,
}

fn fake(h: impl Fn(&str, &str, &[(String, String)], &[u8]) -> (u16, String) + Send + Sync + 'static) -> T {
    let dir = tempfile::tempdir().unwrap();
    let (config, cache) = (dir.path().join("config"), dir.path().join("cache/autoeq"));
    let fake = Arc::new(Fake {
        handler: Box::new(h),
        hits: AtomicUsize::new(0),
    });
    T {
        eq: AutoEq::with(fake.clone(), config.clone(), cache.clone()),
        fake,
        config,
        cache,
        _dir: dir,
    }
}

fn ok(body: &str) -> (u16, String) {
    (200, body.to_owned())
}

fn bg() -> Context {
    Context::background()
}

fn hits(t: &T) -> usize {
    t.fake.hits.load(Ordering::SeqCst)
}

fn band(kind: &str, freq: f64, gain: f64, q: f64, enabled: bool) -> Band {
    Band {
        kind: kind.into(),
        freq,
        gain,
        q,
        enabled,
    }
}

// ── apo_test.go ──

/// `ExportAPO` and `parseAPO` are the two halves of EqualizerAPO text import and export: what one writes the other reads
/// back (disabled bands are exported as OFF and not imported).
#[test]
fn an_apo_export_reads_back() {
    let input = Settings {
        preamp: -3.5,
        bands: vec![
            band("PK", 1000.0, 2.5, 1.41, true),
            band("LSC", 105.0, -4.0, 0.7, true),
            band("HSC", 8000.0, 1.5, 0.7, false),
            band("PK", 250.0, -1.2, 2.0, true),
        ],
    };
    let out = parse_apo(&export_apo(&input)).unwrap();
    assert!((out.preamp - input.preamp).abs() <= 0.05, "preamp = {}", out.preamp);
    let want: Vec<&Band> = input.bands.iter().filter(|b| b.enabled).collect();
    assert_eq!(out.bands.len(), want.len(), "the OFF band must be dropped");
    for (b, w) in out.bands.iter().zip(want) {
        assert!(
            b.kind == w.kind
                && (b.freq - w.freq).abs() <= 0.5
                && (b.gain - w.gain).abs() <= 0.05
                && (b.q - w.q).abs() <= 0.01
                && b.enabled,
            "band = {b:?}, want {w:?}"
        );
    }
}

#[test]
fn apo_text_without_filters_is_an_error() {
    assert!(
        parse_apo("Preamp: -2.0 dB\nnot a filter line\n").is_err(),
        "no filter bands must be an error, not an empty EQ"
    );
}

// ── autoeq_fetch_test.go ──

#[test]
fn slugs() {
    for (i, w) in [
        (
            "oratory1990_Sennheiser HD 600_Harman over-ear 2018",
            "oratory1990_sennheiser_hd_600_harman_over_ear_2018",
        ),
        ("", ""),
        ("A/b\\c", "a_b_c"),
        ("Ünï", "_n_"),
    ] {
        assert_eq!(slugify(i), w, "slugify({i:?})");
    }
}

#[test]
fn half_floats_decode() {
    for (h, want) in [
        (0x0000u16, 0.0f64),
        (0x3C00, 1.0),
        (0xC000, -2.0),
        (0x3800, 0.5),
        (0x4900, 10.0),
        (0x7BFF, 65504.0),
        (0x0001, 2f64.powi(-24)), // the smallest subnormal
        (0x03FF, 1023.0 * 2f64.powi(-24)),
        (0x7C00, f64::INFINITY),
        (0xFC00, f64::NEG_INFINITY),
    ] {
        assert_eq!(f64::from(f16_to_f32(h)), want, "f16ToF32({h:#06x})");
    }
    assert!(f16_to_f32(0x7E00).is_nan(), "0x7E00 must decode to NaN");
    let z = f16_to_f32(0x8000);
    assert!(
        z == 0.0 && z.is_sign_negative(),
        "0x8000 must be negative zero, got {z}"
    );
}

fn f16_bytes(vals: &[u16]) -> Vec<u8> {
    vals.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn b64f16(vals: &[u16]) -> String {
    base64::engine::general_purpose::STANDARD.encode(f16_bytes(vals))
}

#[test]
fn a_decoded_curve_keeps_only_the_audible_range() {
    // 10 Hz (0x4900) is below 20 Hz and is dropped; 1000 Hz is 0x63D0, 20 Hz is 0x4D00.
    let pts = decode_fr_curve(
        &f16_bytes(&[0x4900, 0x4D00, 0x63D0]),
        &f16_bytes(&[0x3C00, 0x4000, 0xC000]),
    )
    .unwrap();
    assert!(
        pts.len() == 2 && pts[0].freq == 20.0 && pts[0].gain == 2.0 && pts[1].freq == 1000.0 && pts[1].gain == -2.0,
        "points = {pts:?}"
    );
    assert!(decode_fr_curve(&[], &[]).is_err());
    assert!(decode_fr_curve(&f16_bytes(&[0x3C00]), &f16_bytes(&[0x3C00, 0x3C00])).is_err());
}

#[test]
fn the_default_target_follows_the_form() {
    assert!(default_target("in-ear") == "Harman in-ear 2019" && default_target("IN-EAR") == "Harman in-ear 2019");
    assert!(default_target("over-ear") == "Harman over-ear 2018" && default_target("") == "Harman over-ear 2018");
}

#[test]
fn the_ffmpeg_chain() {
    assert_eq!(
        Settings {
            preamp: -3.0,
            bands: vec![]
        }
        .ffmpeg_chain(),
        "",
        "no bands must give no chain"
    );
    let s = Settings {
        preamp: -2.5,
        bands: vec![
            band("PK", 1000.0, 3.0, 1.41, true),
            band("lsc", 105.0, -4.0, 0.7, true),
            band("HSC", 8000.0, 1.0, 0.7, true),
            band("PK", 500.0, 1.0, 1.0, false), // disabled
            band("PK", 0.0, 1.0, 1.0, true),    // ffmpeg would reject the chain
            band("PK", 500.0, 1.0, 0.0, true),  // likewise
            band("XYZ", 500.0, 1.0, 1.0, true), // unknown type
            band("PK", f64::NAN, 1.0, 1.0, true),
        ],
    };
    assert_eq!(
        s.ffmpeg_chain(),
        "volume=-2.50dB,equalizer=f=1000:t=q:w=1.4100:g=3.00,lowshelf=f=105:t=q:w=0.7000:g=-4.00,highshelf=f=8000:t=q:w=0.7000:g=1.00"
    );
}

#[test]
fn settings_round_trip_and_bad_files() {
    let t = fake(|_, _, _, _| ok(""));
    let path = t.config.join("eq.json");
    let s = t.eq.load_settings().unwrap();
    assert!(s.bands.is_empty(), "a missing file must load as empty settings");
    let input = Settings {
        preamp: -1.5,
        bands: vec![band("PK", 250.0, 2.0, 1.0, true)],
    };
    t.eq.save_settings(&input).unwrap();
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&path).unwrap().permissions()) & 0o777,
        0o600
    );
    let out = t.eq.load_settings().unwrap();
    assert!(
        out.preamp == -1.5 && out.bands.len() == 1 && out.bands[0].freq == 250.0,
        "{out:?}"
    );
    // Go's encoder writes a whole float without a fraction.
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("\"freq\": 250,") && text.contains("\"preamp\": -1.5"),
        "{text}"
    );
    fs::write(&path, "{not json").unwrap();
    assert!(
        t.eq.load_settings().is_err(),
        "a corrupt eq.json must be an error, not silently empty"
    );
    // Settings with no bands are `null`, as a nil slice is in Go.
    t.eq.save_settings(&Settings::default()).unwrap();
    assert!(fs::read_to_string(&path).unwrap().contains("\"bands\": null"));
    assert!(
        t.eq.save_settings(&Settings {
            preamp: f64::NAN,
            bands: vec![]
        })
        .is_err(),
        "NaN cannot be written"
    );
}

#[test]
fn apo_noise_is_ignored_and_a_band_is_required() {
    let text = "# comment\nPreamp: -6.2 dB\nFilter 1: ON PK Fc 31 Hz Gain 5.8 dB Q 1.41\nFilter 2: OFF PK Fc 62 Hz Gain 1 dB Q 1\ngarbage\nFilter 3: on hsc Fc 10000 Hz Gain -2.0 dB Q 0.70\n";
    let s = parse_apo(text).unwrap();
    assert!(
        s.preamp == -6.2 && s.bands.len() == 2 && s.bands[1].kind == "HSC" && s.bands[1].gain == -2.0,
        "{s:?}"
    );
    assert!(
        parse_apo("Preamp: -3 dB\n").is_err(),
        "a file with no filters must be an error"
    );
}

#[test]
fn the_index_parses_and_caches() {
    let t = fake(|_, url, _, _| {
        if !url.ends_with("/entries") {
            return (404, "not found".into());
        }
        ok(
            r#"{"HD 600":[{"form":"over-ear","rig":"GRAS 43AG-7","source":"oratory1990"},{"form":"over-ear","rig":null,"source":"crinacle"}]}"#,
        )
    });
    let models = t.eq.fetch_index(&bg()).unwrap();
    assert_eq!(models.len(), 2, "{models:?}");
    for m in &models {
        assert!(m.name == "HD 600" && m.form == "over-ear", "bad model {m:?}");
        assert!(
            !(m.source == "crinacle" && !m.rig.is_empty()),
            "a null rig must be empty, got {:?}",
            m.rig
        );
    }
    let again = t.eq.fetch_index(&bg()).unwrap();
    assert!(
        again.len() == 2 && hits(&t) == 1,
        "the second call must come from the cache: {} requests",
        hits(&t)
    );
}

#[test]
fn index_errors_surface() {
    let t = fake(|_, _, _, _| (502, "down".into()));
    let e = t.eq.fetch_index(&bg()).unwrap_err();
    assert!(
        e.to_string().contains("502"),
        "an HTTP error must surface with its status, got {e}"
    );
    let t = fake(|_, _, _, _| ok("[1,2"));
    assert!(t.eq.fetch_index(&bg()).is_err(), "malformed JSON must be an error");
    let (ctx, c) = bg().with_cancel();
    c.cancel();
    let t = fake(|_, _, _, _| ok("{}"));
    assert!(t.eq.fetch_index(&ctx).is_err(), "a cancelled context must be an error");
}

#[test]
fn targets_parse_and_cache() {
    let t = fake(|_, _, _, _| {
        ok(
            r#"[{"label":"Harman over-ear 2018","compatible":[{"source":"oratory1990","form":"over-ear","rig":"GRAS"},{"source":"crinacle","form":"over-ear","rig":null}]}]"#,
        )
    });
    let got = t.eq.fetch_targets(&bg()).unwrap();
    assert!(
        got.len() == 1 && got[0].compatible.len() == 2 && got[0].compatible[1].rig.is_empty(),
        "targets = {got:?}"
    );
    t.eq.fetch_targets(&bg()).unwrap();
    assert_eq!(hits(&t), 1, "the second call must be cached");
    let t = fake(|_, _, _, _| (500, "x".into()));
    assert!(t.eq.fetch_targets(&bg()).is_err(), "HTTP 500 must be an error");
}

fn peq_body() -> String {
    r#"{"parametric_eq":{"fs":48000,"preamp":-4.1,"filters":[{"type":"LOW_SHELF","fc":105,"q":0.7,"gain":3},{"type":"PEAKING","fc":1000,"q":1.4,"gain":-2},{"type":"HIGH_SHELF","fc":9000,"q":0.7,"gain":1},{"type":"MYSTERY","fc":500,"q":1,"gain":1}]}}"#.into()
}

#[test]
fn bands_map_the_filter_types_and_cache() {
    let seen: Arc<std::sync::Mutex<serde_json::Value>> = Arc::default();
    let s2 = seen.clone();
    let t = fake(move |method, url, headers, body| {
        assert!(
            method == "POST"
                && url.ends_with("/equalize")
                && headers.iter().any(|(k, v)| k == "Origin" && v == "https://autoeq.app"),
            "bad request {method} {url} {headers:?}"
        );
        *s2.lock().unwrap() = serde_json::from_slice(body).unwrap();
        ok(&peq_body())
    });
    let s =
        t.eq.fetch_bands(&bg(), "oratory1990", "over-ear", "HD 600", "GRAS", "")
            .unwrap();
    let sent = seen.lock().unwrap().clone();
    assert!(
        sent["target"] == "Harman over-ear 2018"
            && sent["name"] == "HD 600"
            && sent["parametric_eq"] == true
            && sent["graphic_eq"] == false,
        "request = {sent}"
    );
    assert!(s.preamp == -4.1 && s.bands.len() == 4, "settings = {s:?}");
    for (i, want) in ["LSC", "PK", "HSC", "PK"].into_iter().enumerate() {
        // an unknown API type degrades to a peaking filter
        assert!(
            s.bands[i].kind == want && s.bands[i].enabled,
            "band {i} = {:?}, want type {want} enabled",
            s.bands[i]
        );
    }
    let again =
        t.eq.fetch_bands(&bg(), "oratory1990", "over-ear", "HD 600", "GRAS", "")
            .unwrap();
    assert!(
        again.bands.len() == 4 && hits(&t) == 1,
        "the second call must be cached: {} requests",
        hits(&t)
    );
}

#[test]
fn bands_fall_back_to_the_default_target() {
    let targets: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let t2 = targets.clone();
    let t = fake(move |_, _, _, body| {
        let req: serde_json::Value = serde_json::from_slice(body).unwrap();
        let target = req["target"].as_str().unwrap().to_owned();
        t2.lock().unwrap().push(target.clone());
        if target == "Odd Target" {
            (400, "unknown target".into())
        } else {
            ok(&peq_body())
        }
    });
    let s =
        t.eq.fetch_bands(&bg(), "src", "in-ear", "IEM", "", "Odd Target")
            .unwrap();
    assert!(!s.bands.is_empty());
    assert_eq!(*targets.lock().unwrap(), ["Odd Target", "Harman in-ear 2019"]);
}

#[test]
fn band_failures() {
    let t = fake(|_, _, _, _| (500, "no".into()));
    assert!(
        t.eq.fetch_bands(&bg(), "s", "over-ear", "X", "", "").is_err(),
        "a failing API must be an error"
    );
    let t = fake(|_, _, _, _| ok(r#"{"parametric_eq":{"filters":[]}}"#));
    let e = t.eq.fetch_bands(&bg(), "s", "over-ear", "X", "", "").unwrap_err();
    assert!(
        e.to_string().contains("no parametric EQ"),
        "an empty filter list must be an error, got {e}"
    );
}

#[test]
fn a_frequency_response_decodes_and_caches() {
    let t = fake(|_, _, _, _| {
        ok(&serde_json::json!({"fr": {
            "frequency": b64f16(&[0x4D00, 0x63D0]),
            "smoothed": b64f16(&[0x3C00, 0x4000]),
            "equalized_smoothed": b64f16(&[0x0000, 0xC000]),
        }})
        .to_string())
    });
    let d = t.eq.fetch_fr(&bg(), "src", "over-ear", "HD 600", "", "").unwrap();
    assert!(
        d.original.len() == 2
            && d.original[1].freq == 1000.0
            && d.original[1].gain == 2.0
            && d.corrected.len() == 2
            && d.corrected[1].gain == -2.0,
        "data = {d:?}"
    );
    t.eq.fetch_fr(&bg(), "src", "over-ear", "HD 600", "", "").unwrap();
    assert_eq!(hits(&t), 1, "the second call must be cached");
    assert!(fs::read_dir(&t.cache).unwrap().count() > 0);
}

#[test]
fn incomplete_frequency_responses_are_rejected() {
    for (name, fr) in [
        ("missing smoothed", serde_json::json!({"frequency": b64f16(&[0x4D00])})),
        ("bad base64", serde_json::json!({"frequency": "!!!", "smoothed": "!!!"})),
        (
            "all out of range",
            serde_json::json!({"frequency": b64f16(&[0x4900]), "smoothed": b64f16(&[0x3C00])}),
        ),
        ("not a map", serde_json::json!([1])),
    ] {
        let body = serde_json::json!({ "fr": fr }).to_string();
        let t = fake(move |_, _, _, _| ok(&body));
        assert!(
            t.eq.fetch_fr(&bg(), "s", "over-ear", "X", "", "").is_err(),
            "{name}: want an error"
        );
    }
    let t = fake(|_, _, _, _| (500, "x".into()));
    assert!(
        t.eq.fetch_fr(&bg(), "s", "over-ear", "X", "", "").is_err(),
        "an API failure must be an error"
    );
}

static WARM_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(()); // the progress is process-wide

const INDEX: &str = r#"{"HD 600":[{"form":"over-ear","rig":"GRAS","source":"oratory1990"}],"IEM":[{"form":"in-ear","rig":null,"source":"src"}]}"#;

#[test]
fn a_target_the_site_replaced_is_cached_under_the_asked_one_too() {
    let t = fake(|_, _, _, body| {
        let req: serde_json::Value = serde_json::from_slice(body).unwrap();
        if req["target"] == "Odd Target" {
            (400, "unknown target".into())
        } else {
            ok(&peq_body())
        }
    });
    t.eq.fetch_bands(&bg(), "src", "in-ear", "IEM", "", "Odd Target")
        .unwrap();
    let after_first = hits(&t);
    t.eq.fetch_bands(&bg(), "src", "in-ear", "IEM", "", "Odd Target")
        .unwrap();
    assert_eq!(hits(&t), after_first, "the asked target must now be a cache hit");
}

#[test]
fn the_kept_index_is_served_and_updated_only_when_a_week_old() {
    let down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let d2 = down.clone();
    let t = fake(move |_, _, _, _| {
        if d2.load(Ordering::SeqCst) {
            (503, "down".into())
        } else {
            ok(INDEX)
        }
    });
    let asked = || t.fake.hits.load(Ordering::SeqCst);
    assert_eq!(t.eq.fetch_index(&bg()).unwrap().len(), 2);
    let age = |days: u64| {
        let f = fs::File::options()
            .write(true)
            .open(t.cache.join("index.json"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 24 * 3600))
            .unwrap();
    };
    age(3);
    t.eq.refresh(&bg());
    assert_eq!(t.eq.fetch_index(&bg()).unwrap().len(), 2);
    assert_eq!(asked(), 1, "three days old: nothing is asked for");
    age(8);
    down.store(true, Ordering::SeqCst);
    t.eq.refresh(&bg());
    assert_eq!(asked(), 2, "a week old: the site is asked");
    assert_eq!(
        t.eq.fetch_index(&bg()).unwrap().len(),
        2,
        "a failure keeps what there is"
    );
    down.store(false, Ordering::SeqCst);
    t.eq.refresh(&bg());
    t.eq.refresh(&bg());
    assert_eq!(asked(), 3, "once updated, not again for a week");
    fs::remove_file(t.cache.join("index.json")).unwrap();
    down.store(true, Ordering::SeqCst);
    assert!(t.eq.fetch_index(&bg()).is_err(), "no cache at all is still an error");
}

#[test]
fn a_model_the_site_cannot_equalise_is_not_asked_for_at_every_start() {
    let _g = WARM_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let t = fake(|method, _, _, _| if method == "GET" { ok(INDEX) } else { (422, "no".into()) });
    t.eq.warm(&bg(), std::time::Duration::ZERO);
    let first = t.fake.hits.load(Ordering::SeqCst);
    t.eq.warm(&bg(), std::time::Duration::ZERO);
    assert_eq!(t.fake.hits.load(Ordering::SeqCst), first);
}

#[test]
fn warm_fills_the_cache_skips_what_is_there_and_is_resumable() {
    let _g = WARM_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let t = fake(|method, _, _, _| if method == "GET" { ok(INDEX) } else { ok(&peq_body()) });
    let ctx = bg();
    t.eq.warm(&ctx, std::time::Duration::ZERO);
    let s = warming();
    assert_eq!((s.running, s.done, s.total, s.failed), (false, 2, 2, 0));
    let first = hits(&t);
    assert_eq!(first, 3, "the index and two profiles");
    t.eq.warm(&ctx, std::time::Duration::ZERO);
    assert_eq!(hits(&t), first, "a second run finds everything cached (the index too)");
    // an offline engine gives up after a few failures instead of hammering
    let off = fake(|method, _, _, _| {
        if method == "GET" {
            ok(&many_index())
        } else {
            (500, "no".into())
        }
    });
    off.eq.warm(&ctx, std::time::Duration::ZERO);
    assert!(
        off.fake.hits.load(Ordering::SeqCst) <= 1 + 5,
        "stops after five failures in a row"
    );
    assert!(warming().failed >= 5 && !warming().running);
}

#[test]
fn warm_goes_past_models_the_site_cannot_equalise() {
    let _g = WARM_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let t = fake(|method, _, _, _| {
        if method == "GET" {
            ok(&many_index())
        } else {
            (422, "Measurement is required".into())
        }
    });
    t.eq.warm(&bg(), std::time::Duration::ZERO);
    let s = warming();
    assert_eq!((s.failed, s.total, s.running), (50, 50, false));
}

fn many_index() -> String {
    let rows: Vec<String> = (0..50)
        .map(|i| format!(r#""M{i}":[{{"form":"over-ear","rig":"","source":"s"}}]"#))
        .collect();
    format!("{{{}}}", rows.join(","))
}

#[test]
fn a_cancelled_warm_stops_at_once() {
    let _g = WARM_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let t = fake(|method, _, _, _| if method == "GET" { ok(INDEX) } else { ok(&peq_body()) });
    let (ctx, cancel) = Context::background().with_cancel();
    cancel.cancel();
    t.eq.warm(&ctx, std::time::Duration::ZERO);
    assert!(!warming().running);
}

#[test]
fn shelf_filters_lift_their_own_end_of_the_spectrum_only() {
    let shelf = |kind: &str, freq: f64| Band {
        kind: kind.into(),
        freq,
        gain: 6.0,
        q: 0.7,
        enabled: true,
    };
    let at = |b: &Band, f: f64| band_response_db(b, f);
    let low = shelf("LSC", 200.0);
    assert!((at(&low, 20.0) - 6.0).abs() < 0.3 && at(&low, 10_000.0).abs() < 0.3);
    let high = shelf("HSC", 4_000.0);
    assert!((at(&high, 20_000.0) - 6.0).abs() < 0.3 && at(&high, 100.0).abs() < 0.3);
    assert_eq!(at(&shelf("??", 100.0), 100.0), 0.0);
    assert_eq!(at(&shelf("PK", 0.0), 100.0), 0.0);
}

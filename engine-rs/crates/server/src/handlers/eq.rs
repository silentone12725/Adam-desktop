//! `/api/v1/eq/*`: the headphone EQ (AutoEQ) the Go engine never exposed. Rust-only routes, so they are not in the Go
//! contract. The stored settings (`~/.config/adam/eq.json`) are what the FFmpeg binaural stage applies; the VLC and MSE paths
//! do not use them.

use std::sync::Arc;

use bad_apple_dsp::autoeq::{self, AutoEq, Band, Settings};
use bad_apple_dsp::devices::{DeviceStore, PresetInfo};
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
    route!("GET /api/v1/eq/cache", cache_status);
    route!("GET /api/v1/eq/bands", bands);
    route!("GET /api/v1/eq/response", response);
    route!("POST /api/v1/eq/apply", apply);
    route!("GET /api/v1/eq/export", export);
    route!("POST /api/v1/eq/import", import);
    route!("GET /api/v1/eq/devices", devices);
    route!("GET /api/v1/eq/devices/{key}", device_get);
    route!("PUT /api/v1/eq/devices/{key}", device_put);
    route!("DELETE /api/v1/eq/devices/{key}", device_delete);
    route!("PUT /api/v1/eq/devices/{key}/alias", device_alias);
    route!("PUT /api/v1/eq/output-settings", output_settings);
    route!("PUT /api/v1/eq/output", output);
    route!("GET /api/v1/eq/backup", backup_get);
    route!("PUT /api/v1/eq/backup", backup_put);
    route!("PUT /api/v1/eq/active", active_put);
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

/// A settings value as the routes answer it: bands are always an array (an empty EQ has `[]`, not `null`).
fn settings_json(s: &Settings) -> serde_json::Value {
    let mut v = serde_json::to_value(s).unwrap_or_else(|_| json!({"preamp": 0, "bands": []}));
    if s.bands.is_empty() {
        v["bands"] = json!([]);
    }
    v
}

/// `eqState`: the active EQ (what plays) plus where it came from and the saved manual EQ.
fn state(eq: &AutoEq) -> anyhow::Result<serde_json::Value> {
    let manual = eq.load_settings()?;
    let a = eq.devices().active(&manual);
    let view = eq.devices().view()?;
    let mut v = settings_json(&a.settings);
    v["enabled"] = json!(view.enabled);
    v["mode"] = json!(a.mode);
    v["device"] = json!(a.device);
    v["manual"] = settings_json(&manual);
    Ok(v)
}

fn get_settings(e: &Engine, _: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match state(eq) {
        Ok(v) => Response::json(200, &v),
        Err(err) => fail(500, "reading the EQ", err),
    }
}

/// The EQ that plays now (the manual EQ, a device preset, or flat); flat on a build with no EQ client.
pub(crate) fn active_now(e: &Engine) -> Settings {
    e.autoeq.as_ref().map(|c| c.active_now()).unwrap_or_default()
}

/// Re-derives the active EQ, puts it on the libvlc player (through the exact chain when the playing track has one) and tells
/// clients, whose WebAudio chain and Equalizer section follow the `eq` event. `target` is `manual`, a device key or `active`.
pub(crate) fn refresh(e: &Engine, target: &str) {
    let active = active_now(e);
    // The direct player (lossless, and the native client's lossy audio) applies the EQ itself.
    e.direct.set_eq(&active);
    let exact = e.vlc_exact.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if let Some(x) = exact {
        // The playing track runs through the exact chain: change it there, and keep libvlc's own equalizer flat.
        x.set_chain(&active.ffmpeg_chain());
        if let Some(v) = &e.vlc {
            v.set_equalizer(None);
        }
    } else if let Some(v) = &e.vlc {
        v.set_equalizer(active.vlc_equalizer());
    }
    e.events.emit("eq", &json!({"target": target}));
}

/// The optional `?device=<key>` the writes use: a device preset instead of the manual EQ.
fn target_of(r: &Request) -> String {
    r.query("device")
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

/// Stores the settings in the target (the manual EQ, or a device preset) and re-derives the active EQ; it never applies the
/// written settings directly, so saving a target that is not playing does not change the sound.
fn save(e: &Engine, eq: &AutoEq, r: &Request, s: &Settings, info: Option<PresetInfo>) -> Response {
    if let Err(m) = validate(s) {
        return Response::error(400, &m);
    }
    let dev = target_of(r);
    let target = if dev.is_empty() {
        "manual".to_owned()
    } else {
        dev.clone()
    };
    if dev.is_empty() {
        if let Err(err) = eq.save_settings(s) {
            return fail(500, "saving the EQ", err);
        }
    } else if let Err(err) = eq.devices().put_preset(&dev, s.clone(), info) {
        return fail(400, "saving the device preset", err);
    }
    refresh(e, &target);
    Response::json(200, &settings_json(s))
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
        Ok(s) => save(e, eq, &r, &s, None),
        Err(_) => Response::error(400, "invalid JSON body"),
    }
}

fn delete_settings(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let dev = target_of(&r);
    if !dev.is_empty() {
        if let Err(err) = eq.devices().remove_preset(&dev) {
            return fail(500, "removing the preset", err);
        }
        refresh(e, &dev);
        return Response::json(200, &settings_json(&Settings::default()));
    }
    save(e, eq, &r, &Settings::default(), None)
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
        Ok(s) => {
            let info = PresetInfo {
                model: p.name.clone(),
                source: p.source.clone(),
                rig: p.rig.clone(),
                target: p.target.clone(),
            };
            save(e, eq, &r, &s, Some(info))
        }
        Err(err) => fail(502, "fetching the EQ bands", err),
    }
}

fn export(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let dev = target_of(&r);
    let (set, name) = if dev.is_empty() {
        (eq.load_settings(), "manual")
    } else {
        (
            eq.devices()
                .device(&dev)
                .map(|d| d.and_then(|d| d.settings).unwrap_or_default()),
            "device",
        )
    };
    match set {
        Ok(s) => Response::text(200, "text/plain; charset=utf-8", autoeq::export_apo(&s)).header(
            "Content-Disposition",
            &format!("attachment; filename=\"adam-eq-{name}.txt\""),
        ),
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
        Ok(s) => save(e, eq, &r, &s, None),
        Err(_) => Response::error(400, "not an EqualizerAPO file"),
    }
}

/// The background download of AutoEQ profiles into the local cache (for offline search and Apply).
fn cache_status(_: &Engine, _: Request) -> Response {
    Response::json(200, &autoeq::warming())
}

// ── Device presets ───────────────────────────────────────────────────────────

fn devices(e: &Engine, _: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match eq.devices().view() {
        Ok(v) => Response::json(200, &v),
        Err(err) => fail(500, "reading the device presets", err),
    }
}

/// 200 with blank settings for a key without a preset, so "Set up…" opens an empty editor.
fn device_get(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let d = match eq.devices().device(r.param("key")) {
        Ok(d) => d.unwrap_or_default(),
        Err(err) => return fail(500, "reading the device preset", err),
    };
    match &d.settings {
        None => Response::json(
            200,
            &json!({"exists": false, "settings": settings_json(&Settings::default()), "alias": d.alias, "preset": null}),
        ),
        Some(s) => Response::json(
            200,
            &json!({"exists": true, "settings": settings_json(s), "alias": d.alias, "preset": d.preset}),
        ),
    }
}

fn device_put(e: &Engine, mut r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if r.body.len() > MAX_BODY {
        return Response::error(413, "request body too large");
    }
    let Ok(set) = serde_json::from_slice::<Settings>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    // the path's key is the target, whatever ?device= says
    let key = r.param("key").to_owned();
    r.raw_query = format!("device={}", bad_apple_core::gourl::query_escape(&key));
    save(e, eq, &r, &set, None) // a hand edit is "Custom"
}

fn device_delete(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let key = r.param("key");
    if let Err(err) = eq.devices().remove_preset(key) {
        return fail(500, "removing the preset", err);
    }
    refresh(e, key);
    Response::json(200, &json!({"ok": true}))
}

fn device_alias(e: &Engine, r: Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct B {
        alias: String,
    }
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Ok(b) = serde_json::from_slice::<B>(&r.body)
        .map_err(|_| ())
        .and_then(|b| if r.body.len() > 4 << 10 { Err(()) } else { Ok(b) })
    else {
        return Response::error(400, "invalid JSON body");
    };
    if let Err(err) = eq.devices().set_alias(r.param("key"), &b.alias) {
        return Response::error(400, &err.to_string());
    }
    refresh(e, r.param("key"));
    Response::json(200, &json!({"ok": true}))
}

fn output_settings(e: &Engine, r: Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct B {
        enabled: Option<bool>,
        fallback: Option<String>,
    }
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Ok(b) = serde_json::from_slice::<B>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    if let Err(err) = eq.devices().set_output_settings(b.enabled, b.fallback.as_deref()) {
        return Response::error(400, &err.to_string());
    }
    refresh(e, "active");
    devices(e, r)
}

/// The main process reporting the current system output (at start and on every change).
fn output(e: &Engine, r: Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct B {
        key: String,
        name: String,
    }
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let Ok(b) = serde_json::from_slice::<B>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    let before = eq.devices().view().map(|v| v.key).unwrap_or_default();
    if let Err(err) = eq.devices().report_output(&b.key, &b.name) {
        return Response::error(400, &err.to_string());
    }
    if before != b.key {
        // the main process repeats this report; only a real change re-derives and notifies
        refresh(e, "active");
    }
    get_settings(e, r)
}

/// Quick control: `{"mode":"bypass"}` flattens the EQ until the next output change, `{"mode":"restore"}` re-derives.
fn active_put(e: &Engine, r: Request) -> Response {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct B {
        mode: String,
    }
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match serde_json::from_slice::<B>(&r.body) {
        Ok(b) if b.mode == "bypass" || b.mode == "restore" => {
            eq.devices().set_bypass(b.mode == "bypass");
            refresh(e, "active");
            get_settings(e, r)
        }
        _ => Response::error(400, "mode must be \"bypass\" or \"restore\""),
    }
}

// ── Backup ───────────────────────────────────────────────────────────────────

/// The EQ part of a settings backup: the manual EQ and the device presets.
#[derive(serde::Serialize, Deserialize, Default)]
#[serde(default)]
struct EqBackup {
    manual: Option<Settings>,
    devices: Option<DeviceStore>,
}

const MAX_BACKUP_BODY: usize = 4 << 20;

fn backup_get(e: &Engine, _: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let manual = eq.load_settings().unwrap_or_default();
    match eq.devices().snapshot() {
        Ok(d) => Response::json(200, &json!({"manual": settings_json(&manual), "devices": d})),
        Err(err) => fail(500, "reading the device presets", err),
    }
}

/// Restores a backup: every preset is validated first, and nothing is written when any is bad.
fn backup_put(e: &Engine, r: Request) -> Response {
    let eq = match client(e) {
        Ok(c) => c,
        Err(r) => return r,
    };
    if r.body.len() > MAX_BACKUP_BODY {
        return Response::error(400, "invalid JSON body");
    }
    let Ok(b) = serde_json::from_slice::<EqBackup>(&r.body) else {
        return Response::error(400, "invalid JSON body");
    };
    let manual = b.manual.unwrap_or_default();
    if let Err(m) = validate(&manual) {
        return Response::error(400, &format!("manual EQ: {m}"));
    }
    let devices = b.devices.unwrap_or_default();
    for (k, d) in &devices.devices {
        if let Some(s) = &d.settings
            && let Err(m) = validate(s)
        {
            return Response::error(400, &format!("preset {k}: {m}"));
        }
    }
    if let Err(err) = bad_apple_dsp::devices::check_store(&devices) {
        return Response::error(400, &err.to_string()); // before anything is written
    }
    if let Err(err) = eq.save_settings(&manual) {
        return fail(500, "restoring the EQ", err);
    }
    if let Err(err) = eq.devices().restore(devices) {
        return Response::error(400, &err.to_string());
    }
    refresh(e, "active");
    get_settings(e, r)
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
        let first: serde_json::Value = serde_json::from_slice(get_settings(&e, req("GET", "", "")).bytes()).unwrap();
        assert_eq!(first["bands"], json!([]));
        assert_eq!(
            (first["mode"].as_str(), first["enabled"].as_bool()),
            (Some("manual"), Some(false))
        );
        assert_eq!(first["manual"]["bands"], json!([]));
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
        assert!(body(&get_settings(&e, req("GET", "", ""))).contains(r#""bands":[]"#));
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
        assert!(body(&get_settings(&e, req("GET", "", ""))).contains(r#""bands":[]"#));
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

    fn json_of(r: &Response) -> serde_json::Value {
        serde_json::from_slice(r.bytes()).unwrap()
    }

    fn with_param(mut r: Request, key: &str) -> Request {
        r.params = vec![("key".into(), key.into())];
        r
    }

    const PRESET: &str = r#"{"preamp":-4,"bands":[{"type":"PK","freq":1000,"gain":5,"q":1,"enabled":true}]}"#;

    #[test]
    fn device_presets_follow_the_output_and_the_master_switch() {
        let (e, _d) = engine();
        let manual = r#"{"preamp":-1,"bands":[{"type":"PK","freq":100,"gain":2,"q":1,"enabled":true}]}"#;
        assert_eq!(put_settings(&e, req("PUT", "", manual)).status, 200);
        // a key with no preset answers 200 with a blank editor
        let g = json_of(&device_get(&e, with_param(req("GET", "", ""), "bt:AA")));
        assert_eq!(
            (g["exists"].as_bool(), g["settings"]["bands"].clone()),
            (Some(false), json!([]))
        );
        let r = device_put(&e, with_param(req("PUT", "", PRESET), "bt:AA"));
        assert_eq!(r.status, 200, "{}", body(&r));
        assert_eq!(
            output(&e, req("PUT", "", r#"{"key":"bt:AA","name":"Buds"}"#)).status,
            200
        );
        // the switch is off: the manual EQ still plays
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["mode"], "manual");
        let r = output_settings(&e, req("PUT", "", r#"{"enabled":true}"#));
        assert_eq!(json_of(&r)["enabled"], true);
        let st = json_of(&get_settings(&e, req("GET", "", "")));
        assert_eq!(
            (st["mode"].as_str(), st["device"].as_str()),
            (Some("device"), Some("bt:AA"))
        );
        assert_eq!(st["preamp"], -4);
        // an output with no preset is flat (fallback off), the manual EQ with "manual"
        output(&e, req("PUT", "", r#"{"key":"dev:spk","name":"Speakers"}"#));
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["mode"], "bypass");
        output_settings(&e, req("PUT", "", r#"{"fallback":"manual"}"#));
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["mode"], "manual");
        // quick control
        assert_eq!(active_put(&e, req("PUT", "", r#"{"mode":"bypass"}"#)).status, 200);
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["mode"], "bypass");
        active_put(&e, req("PUT", "", r#"{"mode":"restore"}"#));
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["mode"], "manual");
        assert_eq!(active_put(&e, req("PUT", "", r#"{"mode":"loud"}"#)).status, 400);
        // saving a preset for an output that is not playing changes nothing that plays
        let before = json_of(&get_settings(&e, req("GET", "", "")))["preamp"].clone();
        device_put(&e, with_param(req("PUT", "", PRESET), "bt:BB"));
        assert_eq!(json_of(&get_settings(&e, req("GET", "", "")))["preamp"], before);
        // remove keeps an alias; a bad body and a bad key are refused
        device_alias(&e, with_param(req("PUT", "", r#"{"alias":"Desk"}"#), "bt:AA"));
        assert_eq!(
            device_delete(&e, with_param(req("DELETE", "", ""), "bt:AA")).status,
            200
        );
        let d = json_of(&device_get(&e, with_param(req("GET", "", ""), "bt:AA")));
        assert_eq!(
            (d["exists"].as_bool(), d["alias"].as_str()),
            (Some(false), Some("Desk"))
        );
        assert_eq!(device_put(&e, with_param(req("PUT", "", "nope"), "k")).status, 400);
        assert_eq!(output(&e, req("PUT", "", r#"{"key":""}"#)).status, 400);
        assert_eq!(output_settings(&e, req("PUT", "", r#"{"fallback":"x"}"#)).status, 400);
        assert_eq!(devices(&e, req("GET", "", "")).status, 200);
    }

    #[test]
    fn a_device_export_uses_its_own_file_name_and_preset() {
        let (e, _d) = engine();
        device_put(&e, with_param(req("PUT", "", PRESET), "k"));
        let r = export(&e, req("GET", "device=k", ""));
        assert!(body(&r).contains("Preamp: -4.0 dB"), "{}", body(&r));
        assert!(
            r.headers.iter().any(|(_, v)| v.contains("adam-eq-device.txt")),
            "{:?}",
            r.headers
        );
    }

    #[test]
    fn a_backup_round_trips_and_a_bad_preset_writes_nothing() {
        let (e, _d) = engine();
        put_settings(&e, req("PUT", "", PRESET));
        device_put(&e, with_param(req("PUT", "", PRESET), "k"));
        let snap = body(&backup_get(&e, req("GET", "", "")));
        let (other, _d2) = engine();
        let r = backup_put(&other, req("PUT", "", &snap));
        assert_eq!(r.status, 200, "{}", body(&r));
        assert!(body(&devices(&other, req("GET", "", ""))).contains(r#""k""#));
        let bad =
            r#"{"manual":{"preamp":0,"bands":[]},"devices":{"devices":{"k":{"settings":{"preamp":99,"bands":[]}}}}}"#;
        assert_eq!(backup_put(&other, req("PUT", "", bad)).status, 400);
        assert_eq!(backup_put(&other, req("PUT", "", "nope")).status, 400);
    }
}

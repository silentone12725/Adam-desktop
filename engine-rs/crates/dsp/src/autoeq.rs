//! `core/autoeq`: AutoEQ headphone correction. Fetches the model list, target curves, optimised parametric bands and
//! frequency responses from autoeq.app, keeps the user's EQ in `eq.json`, and turns it into an FFmpeg filter chain.
//!
//! Filter format (EqualizerAPO):
//!
//! ```text
//! Preamp: -6.1 dB
//! Filter 1: ON LSC Fc 105 Hz Gain 6.4 dB Q 0.70
//! Filter 2: ON PK  Fc 8800 Hz Gain 5.1 dB Q 1.42
//! ```
//!
//! One difference from Go on a value that no caller can depend on: the model list comes back sorted by name (Go iterates a
//! map, so its order is random), and `eq.json` writes a Band-less settings as `"bands": null` only when it is empty.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpClient};
use base64::Engine as _;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// One parametric EQ biquad filter in EqualizerAPO format.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Band {
    /// "PK", "LSC" or "HSC".
    #[serde(rename = "type", default, deserialize_with = "bad_apple_core::gojson::null_default")]
    pub kind: String,
    /// Centre or shelf frequency in Hz.
    #[serde(
        default,
        deserialize_with = "bad_apple_core::gojson::null_default",
        serialize_with = "go_float"
    )]
    pub freq: f64,
    /// Gain in dB.
    #[serde(
        default,
        deserialize_with = "bad_apple_core::gojson::null_default",
        serialize_with = "go_float"
    )]
    pub gain: f64,
    /// Q factor (bandwidth).
    #[serde(
        default,
        deserialize_with = "bad_apple_core::gojson::null_default",
        serialize_with = "go_float"
    )]
    pub q: f64,
    /// False skips the band.
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    pub enabled: bool,
}

/// The stored EQ configuration (`eq.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Preamp gain in dB (already negative for AutoEQ files).
    #[serde(
        default,
        deserialize_with = "bad_apple_core::gojson::null_default",
        serialize_with = "go_float"
    )]
    pub preamp: f64,
    #[serde(
        default,
        deserialize_with = "bad_apple_core::gojson::null_default",
        serialize_with = "bands_as_go"
    )]
    pub bands: Vec<Band>,
}

/// Go prints a whole float as `250`, serde_json as `250.0`.
fn go_float<S: serde::Serializer>(v: &f64, s: S) -> std::result::Result<S::Ok, S::Error> {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

/// A nil slice is `null` in Go; an empty settings has no bands.
fn bands_as_go<S: serde::Serializer>(v: &[Band], s: S) -> std::result::Result<S::Ok, S::Error> {
    if v.is_empty() {
        s.serialize_none()
    } else {
        v.serialize(s)
    }
}

/// One entry of the AutoEQ headphone index.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub name: String,
    pub source: String,
    pub rig: String,
    pub form: String,
}

fn filter_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)Filter[\t\n\f\r ]+[0-9]+:[\t\n\f\r ]+ON[\t\n\f\r ]+(PK|LSC|HSC)[\t\n\f\r ]+Fc[\t\n\f\r ]+([0-9.]+)[\t\n\f\r ]+Hz[\t\n\f\r ]+Gain[\t\n\f\r ]+(-?[0-9.]+)[\t\n\f\r ]+dB[\t\n\f\r ]+Q[\t\n\f\r ]+([0-9.]+)",
        )
        .expect("static pattern")
    })
}

fn preamp_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)Preamp:[\t\n\f\r ]*(-?[0-9.]+)[\t\n\f\r ]*dB").expect("static pattern"))
}

/// libvlc's ten equalizer band centres, in Hz.
pub const VLC_BANDS: [f64; 10] = [
    31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Magnitude in dB at `f` Hz of one RBJ biquad (EqualizerAPO's PK, LSC and HSC) at a 48 kHz sample rate.
pub fn band_response_db(b: &Band, f: f64) -> f64 {
    use std::f64::consts::PI;
    const FS: f64 = 48000.0;
    if !(b.freq > 0.0 && b.q > 0.0) {
        return 0.0;
    }
    let a = 10f64.powf(b.gain / 40.0);
    let w0 = 2.0 * PI * b.freq / FS;
    let (sw, cw) = (w0.sin(), w0.cos());
    let alpha = sw / (2.0 * b.q);
    let sq = 2.0 * a.sqrt() * alpha;
    let (b0, b1, b2, a0, a1, a2) = match b.kind.as_str() {
        "PK" => (
            1.0 + alpha * a,
            -2.0 * cw,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cw,
            1.0 - alpha / a,
        ),
        "LSC" => (
            a * ((a + 1.0) - (a - 1.0) * cw + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
            a * ((a + 1.0) - (a - 1.0) * cw - sq),
            (a + 1.0) + (a - 1.0) * cw + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * cw),
            (a + 1.0) + (a - 1.0) * cw - sq,
        ),
        "HSC" => (
            a * ((a + 1.0) + (a - 1.0) * cw + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
            a * ((a + 1.0) + (a - 1.0) * cw - sq),
            (a + 1.0) - (a - 1.0) * cw + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * cw),
            (a + 1.0) - (a - 1.0) * cw - sq,
        ),
        _ => return 0.0,
    };
    let w = 2.0 * PI * f / FS;
    let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
    let num = ((b0 + b1 * c1 + b2 * c2).powi(2) + (b1 * s1 + b2 * s2).powi(2)).sqrt();
    let den = ((a0 + a1 * c1 + a2 * c2).powi(2) + (a1 * s1 + a2 * s2).powi(2)).sqrt();
    20.0 * (num / den).log10()
}

impl Settings {
    /// The EQ as played: with no enabled band the EQ is Off, and Off bypasses the preamp on every path.
    pub fn effective(&self) -> Settings {
        if self.bands.iter().any(|b| b.enabled) {
            self.clone()
        } else {
            Settings::default()
        }
    }

    /// `FFmpegChain`: the `-af` fragment for these settings, or "" when there are no bands.
    pub fn ffmpeg_chain(&self) -> String {
        if self.bands.is_empty() {
            return String::new();
        }
        let mut parts: Vec<String> = Vec::with_capacity(self.bands.len() + 1);
        if self.preamp != 0.0 {
            parts.push(format!("volume={:.2}dB", self.preamp));
        }
        for b in &self.bands {
            if !b.enabled {
                continue;
            }
            // A zero or negative frequency or Q (an imported file can say so) makes ffmpeg reject the whole chain, and
            // with it the stream; the band is skipped instead.
            if b.freq.is_nan() || b.q.is_nan() || b.freq <= 0.0 || b.q <= 0.0 {
                continue;
            }
            let filter = match b.kind.to_uppercase().as_str() {
                "PK" => "equalizer",
                "LSC" => "lowshelf",
                "HSC" => "highshelf",
                _ => continue,
            };
            parts.push(format!("{filter}=f={:.0}:t=q:w={:.4}:g={:.2}", b.freq, b.q, b.gain));
        }
        parts.join(",")
    }
}

/// A source/form/rig combination compatible with a target curve.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TargetCompat {
    pub source: String,
    pub form: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rig: String,
}

/// One target curve available from autoeq.app.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TargetEntry {
    pub label: String,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    pub compatible: Vec<TargetCompat>,
}

#[derive(Deserialize)]
struct TargetRaw {
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    label: String,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    compatible: Vec<CompatRaw>,
}

#[derive(Deserialize)]
struct CompatRaw {
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    source: String,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    form: String,
    #[serde(default)]
    rig: Option<String>,
}

#[derive(Deserialize)]
struct IndexVariant {
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    form: String,
    #[serde(default)]
    rig: Option<String>,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    source: String,
}

/// A single frequency-response point.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrPoint {
    pub freq: f64,
    pub gain: f64,
}

/// The original (smoothed) and corrected (equalized_smoothed) response curves.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrData {
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    pub original: Vec<FrPoint>,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    pub corrected: Vec<FrPoint>,
}

#[derive(Serialize)]
struct EqualizeRequest {
    name: String,
    source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    rig: String,
    target: String,
    sound_signature: Option<()>,
    sound_signature_smoothing_window_size: f64,
    bass_boost_gain: f64,
    bass_boost_fc: f64,
    bass_boost_q: f64,
    treble_boost_gain: f64,
    treble_boost_fc: f64,
    treble_boost_q: f64,
    tilt: f64,
    fs: i64,
    bit_depth: i64,
    phase: String,
    f_res: i64,
    preamp: f64,
    max_gain: f64,
    max_slope: f64,
    window_size: f64,
    treble_window_size: f64,
    treble_f_lower: f64,
    treble_f_upper: f64,
    treble_gain_k: f64,
    graphic_eq: bool,
    parametric_eq: bool,
    fixed_band_eq: bool,
    convolution_eq: bool,
    response: EqualizeResponse,
}

#[derive(Serialize)]
struct EqualizeResponse {
    fr_f_step: f64,
    fr_fields: Vec<String>,
    base64fp16: bool,
}

impl EqualizeRequest {
    fn new(name: &str, source: &str, rig: &str, target: &str, parametric: bool, response: EqualizeResponse) -> Self {
        EqualizeRequest {
            name: name.into(),
            source: source.into(),
            rig: rig.into(),
            target: target.into(),
            sound_signature: None,
            sound_signature_smoothing_window_size: 1.0,
            bass_boost_gain: 0.0,
            bass_boost_fc: 105.0,
            bass_boost_q: 0.7,
            treble_boost_gain: 0.0,
            treble_boost_fc: 10000.0,
            treble_boost_q: 0.7,
            tilt: 0.0,
            fs: 48000,
            bit_depth: 16,
            phase: "minimum".into(),
            f_res: 16,
            preamp: 0.0,
            max_gain: 12.0,
            max_slope: 18.0,
            window_size: 0.08,
            treble_window_size: 2.0,
            treble_f_lower: 6000.0,
            treble_f_upper: 8000.0,
            treble_gain_k: 1.0,
            graphic_eq: false,
            parametric_eq: parametric,
            fixed_band_eq: false,
            convolution_eq: false,
            response,
        }
    }
}

#[derive(Deserialize)]
struct EqualizeResult {
    #[serde(default)]
    fr: serde_json::Value,
    #[serde(default)]
    parametric_eq: Option<PeqResult>,
}

#[derive(Deserialize)]
struct PeqResult {
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    filters: Vec<PeqFilter>,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    preamp: f64,
}

#[derive(Deserialize)]
struct PeqFilter {
    #[serde(rename = "type", default, deserialize_with = "bad_apple_core::gojson::null_default")]
    kind: String,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    fc: f64,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    q: f64,
    #[serde(default, deserialize_with = "bad_apple_core::gojson::null_default")]
    gain: f64,
}

/// The AutoEQ client and its stores. [`AutoEq::new`] is the one the engine uses (`~/.config/adam`, `~/.cache/adam/autoeq`).
pub struct AutoEq {
    http: Arc<dyn HttpClient>,
    config_dir: PathBuf,
    cache_dir: PathBuf,
    devices: crate::devices::Controller,
    /// The model list as last parsed, with the file's time: it has thousands of entries and every search asks for it.
    index: std::sync::Mutex<Option<(std::time::SystemTime, Vec<Model>)>>,
}

/// The most one autoeq.app answer may be.
const MAX_RESPONSE_BYTES: u64 = 64 << 20;

/// How long the kept model list and target curves go before the site is asked whether they have changed. It gives no
/// version or date to ask with, so asking means reading the list again.
const CHECK_EVERY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

impl Default for AutoEq {
    fn default() -> AutoEq {
        AutoEq::new()
    }
}

impl AutoEq {
    /// The engine's client: a 15 s HTTP client and Bad Apple's own directories.
    pub fn new() -> AutoEq {
        AutoEq::with(
            Arc::new(Client::new(Duration::from_secs(15))),
            bad_apple_appdir::config(),
            bad_apple_appdir::cache().join("autoeq"),
        )
    }

    /// A client over `http` that keeps its files in the given directories.
    pub fn with(http: Arc<dyn HttpClient>, config_dir: PathBuf, cache_dir: PathBuf) -> AutoEq {
        AutoEq {
            http,
            devices: crate::devices::Controller::new(config_dir.clone()),
            config_dir,
            cache_dir,
            index: Default::default(),
        }
    }

    /// The per-output presets and the active-EQ derivation.
    pub fn devices(&self) -> &crate::devices::Controller {
        &self.devices
    }

    /// What plays now: the manual EQ, the current output's preset or flat. An unreadable manual EQ counts as none.
    pub fn active_now(&self) -> Settings {
        let manual = self.load_settings().unwrap_or_default();
        self.devices.active(&manual).settings
    }

    fn config_dir(&self) -> std::io::Result<&Path> {
        create_private_dir(&self.config_dir)?;
        Ok(&self.config_dir)
    }

    fn cache_dir(&self) -> std::io::Result<&Path> {
        create_private_dir(&self.cache_dir)?;
        Ok(&self.cache_dir)
    }

    /// `LoadSettings`: the saved EQ. A missing file (or a config directory that cannot be made) is empty settings, not an
    /// error; a file that does not parse is.
    pub fn load_settings(&self) -> Result<Settings> {
        let Ok(dir) = self.config_dir() else {
            return Ok(Settings::default());
        };
        match fs::read(dir.join("eq.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => bail!("autoeq: read eq.json: {e}"),
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| anyhow!("autoeq: parse eq.json: {e}")),
        }
    }

    /// `SaveSettings`: writes `eq.json` (mode 0600, two-space indent).
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        let dir = self.config_dir().map_err(|e| anyhow!("autoeq: config dir: {e}"))?;
        if !s.preamp.is_finite()
            || s.bands
                .iter()
                .any(|b| ![b.freq, b.gain, b.q].iter().all(|v| v.is_finite()))
        {
            bail!("json: unsupported value: NaN or Inf");
        }
        let raw = serde_json::to_vec_pretty(s)?;
        write_private(&dir.join("eq.json"), &raw)?;
        Ok(())
    }

    /// `FetchTargets`: the target curves, kept on disk; [`AutoEq::refresh`] brings them up to date.
    pub fn fetch_targets(&self, ctx: &Context) -> Result<Vec<TargetEntry>> {
        match read_kept::<TargetEntry>(&self.cache_dir()?.join("targets.json")) {
            Some(kept) => Ok(kept),
            None => self.download_targets(ctx),
        }
    }

    fn download_targets(&self, ctx: &Context) -> Result<Vec<TargetEntry>> {
        let cache = self.cache_dir()?.join("targets.json");
        let raw: Vec<TargetRaw> = self.get_json(ctx, "https://autoeq.app/targets", "targets")?;
        let targets: Vec<TargetEntry> = raw
            .into_iter()
            .map(|t| TargetEntry {
                label: t.label,
                compatible: t
                    .compatible
                    .into_iter()
                    .map(|c| TargetCompat {
                        source: c.source,
                        form: c.form,
                        rig: c.rig.unwrap_or_default(),
                    })
                    .collect(),
            })
            .collect();
        if let Ok(out) = bad_apple_core::gojson::marshal(&targets) {
            let _ = write_private(&cache, &out);
        }
        Ok(targets)
    }

    /// `FetchIndex`: the headphone model list, kept on disk; [`AutoEq::refresh`] brings it up to date.
    pub fn fetch_index(&self, ctx: &Context) -> Result<Vec<Model>> {
        let path = self.cache_dir()?.join("index.json");
        let written = fs::metadata(&path).and_then(|m| m.modified()).ok();
        let mut kept = self.index.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, models)) = kept.as_ref()
            && Some(*at) == written
        {
            return Ok(models.clone());
        }
        match read_kept::<Model>(&path) {
            Some(models) => {
                *kept = written.map(|at| (at, models.clone()));
                Ok(models)
            }
            None => {
                drop(kept);
                self.download_index(ctx)
            }
        }
    }

    /// Reads the model list and the target curves again once they are a week old. A failure keeps what there is. New
    /// models are then downloaded by [`AutoEq::warm`]; profiles already on disk are never asked for again.
    pub fn refresh(&self, ctx: &Context) {
        let Ok(dir) = self.cache_dir().map(Path::to_path_buf) else {
            return;
        };
        let due = |name: &str| {
            fs::metadata(dir.join(name))
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= CHECK_EVERY))
        };
        if due("index.json")
            && let Err(e) = self.download_index(ctx)
        {
            eprintln!("[autoeq] model list not updated: {e}");
        }
        if due("targets.json")
            && let Err(e) = self.download_targets(ctx)
        {
            eprintln!("[autoeq] target curves not updated: {e}");
        }
    }

    fn download_index(&self, ctx: &Context) -> Result<Vec<Model>> {
        let cache = self.cache_dir()?.join("index.json");
        // {"headphone name": [{form, rig, source}, ...], ...}
        let raw: BTreeMap<String, Option<Vec<Option<IndexVariant>>>> =
            self.get_json(ctx, "https://autoeq.app/entries", "index")?;
        let mut models = Vec::with_capacity(raw.len() * 2);
        for (name, variants) in raw {
            for v in variants.unwrap_or_default() {
                let v = v.unwrap_or(IndexVariant {
                    form: String::new(),
                    rig: None,
                    source: String::new(),
                });
                models.push(Model {
                    name: name.clone(),
                    source: v.source,
                    rig: v.rig.unwrap_or_default(),
                    form: v.form,
                });
            }
        }
        if let Ok(out) = bad_apple_core::gojson::marshal(&models) {
            let _ = write_private(&cache, &out);
        }
        eprintln!("[autoeq] fetched index: {} models", models.len());
        Ok(models)
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, ctx: &Context, url: &str, what: &str) -> Result<T> {
        let resp = self
            .http
            .get(ctx, url, &[])
            .map_err(|e| anyhow!("autoeq: fetch {what}: {e}"))?;
        if resp.status != 200 {
            bail!("autoeq: {what} HTTP {}", resp.status);
        }
        // bounded: a misbehaving server must not fill memory (the index is a few MB)
        serde_json::from_reader(resp.body.take(MAX_RESPONSE_BYTES)).map_err(|e| anyhow!("autoeq: parse {what}: {e}"))
    }

    /// `FetchBands`: optimised parametric bands for a model, from the `/equalize` API, cached per model and target. An empty
    /// or incompatible `target` falls back to [`default_target`].
    pub fn fetch_bands(
        &self,
        ctx: &Context,
        source: &str,
        form: &str,
        name: &str,
        rig: &str,
        target: &str,
    ) -> Result<Settings> {
        let dir = self.cache_dir()?.to_path_buf();
        let target = if target.is_empty() {
            default_target(form)
        } else {
            target.to_owned()
        };
        let try_cache = |t: &str| -> Option<Settings> {
            let slug = cache_file("bands", source, form, name, rig, t);
            let raw = fs::read(dir.join(slug)).ok()?;
            serde_json::from_slice::<Settings>(&raw)
                .ok()
                .filter(|s| !s.bands.is_empty())
        };
        if let Some(s) = try_cache(&target) {
            return Ok(s);
        }
        let req = EqualizeRequest::new(
            name,
            source,
            rig,
            &target,
            true,
            EqualizeResponse {
                fr_f_step: 1.02,
                fr_fields: vec![],
                base64fp16: false,
            },
        );
        let (result, used) = self.post_equalize(ctx, req, form)?;
        if used != target
            && let Some(s) = try_cache(&used)
        {
            return Ok(s);
        }
        let Some(peq) = result.parametric_eq.filter(|p| !p.filters.is_empty()) else {
            bail!("autoeq: no parametric EQ in response for {name}");
        };
        let s = Settings {
            preamp: peq.preamp,
            bands: peq
                .filters
                .into_iter()
                .map(|f| Band {
                    kind: match f.kind.as_str() {
                        "LOW_SHELF" => "LSC",
                        "HIGH_SHELF" => "HSC",
                        _ => "PK",
                    }
                    .into(),
                    freq: f.fc,
                    gain: f.gain,
                    q: f.q,
                    enabled: true,
                })
                .collect(),
        };
        if let Ok(out) = bad_apple_core::gojson::marshal(&s) {
            // Also under the target that was asked for: when AutoEQ answers with another target, the next lookup of the asked
            // one (and the background warm-up) finds it on disk instead of asking again.
            for t in [used.as_str(), target.as_str()] {
                let _ = write_private(&dir.join(cache_file("bands", source, form, name, rig, t)), &out);
            }
        }
        Ok(s)
    }

    /// `postEqualize`: POSTs to `/equalize`; on a failure with a target other than the default, retries once with
    /// [`default_target`]. Returns the result and the target that worked.
    fn post_equalize(&self, ctx: &Context, mut req: EqualizeRequest, form: &str) -> Result<(EqualizeResult, String)> {
        let post = |r: &EqualizeRequest| -> Result<EqualizeResult> {
            let body = bad_apple_core::gojson::marshal(r)?;
            let resp = self
                .http
                .post(
                    ctx,
                    "https://autoeq.app/equalize",
                    &[("Content-Type", "application/json"), ("Origin", "https://autoeq.app")],
                    &body,
                )
                .map_err(|e| anyhow!("equalize request: {e}"))?;
            if resp.status != 200 {
                bail!("HTTP {}", resp.status);
            }
            let mut buf = Vec::new();
            resp.body
                .take(64 << 20)
                .read_to_end(&mut buf)
                .map_err(|e| anyhow!("decode: {e}"))?;
            serde_json::from_slice(&buf).map_err(|e| anyhow!("decode: {e}"))
        };
        match post(&req) {
            Ok(r) => Ok((r, req.target)),
            Err(e) => {
                let def = default_target(form);
                if req.target == def {
                    return Err(anyhow!("autoeq: equalize {}: {e}", req.name));
                }
                eprintln!(
                    "[autoeq] target {:?} failed for {}, retrying with {def:?}: {e}",
                    req.target, req.name
                );
                req.target.clone_from(&def);
                match post(&req) {
                    Ok(r) => Ok((r, def)),
                    Err(e2) => Err(anyhow!("autoeq: equalize {} (default target): {e2}", req.name)),
                }
            }
        }
    }

    /// `FetchFR`: the raw and equalised frequency responses for a model, cached per model and target.
    pub fn fetch_fr(
        &self,
        ctx: &Context,
        source: &str,
        form: &str,
        name: &str,
        rig: &str,
        target: &str,
    ) -> Result<FrData> {
        let dir = self.cache_dir()?.to_path_buf();
        let target = if target.is_empty() {
            default_target(form)
        } else {
            target.to_owned()
        };
        if let Some(d) = fr_from_cache(&dir, source, form, name, rig, &target) {
            return Ok(d);
        }
        let req = EqualizeRequest::new(
            name,
            source,
            rig,
            &target,
            false,
            EqualizeResponse {
                fr_f_step: 1.02,
                fr_fields: vec!["frequency".into(), "smoothed".into(), "equalized_smoothed".into()],
                base64fp16: true,
            },
        );
        let (result, used) = self.post_equalize(ctx, req, form)?;
        if used != target
            && let Some(d) = fr_from_cache(&dir, source, form, name, rig, &used)
        {
            return Ok(d);
        }
        let fr: HashMap<String, Option<String>> =
            serde_json::from_value(result.fr).map_err(|e| anyhow!("autoeq: decode fr map: {e}"))?;
        let (Some(freq_b64), Some(smooth_b64)) = (fr.get("frequency"), fr.get("smoothed")) else {
            bail!("autoeq: response missing frequency/smoothed for {name}");
        };
        let eq_b64 = fr.get("equalized_smoothed").cloned().flatten().unwrap_or_default();
        let freq =
            decode_base64(freq_b64.as_deref().unwrap_or("")).map_err(|e| anyhow!("autoeq: decode frequency: {e}"))?;
        let smooth =
            decode_base64(smooth_b64.as_deref().unwrap_or("")).map_err(|e| anyhow!("autoeq: decode smoothed: {e}"))?;
        let original = decode_fr_curve(&freq, &smooth).map_err(|e| anyhow!("autoeq: original: {e}"))?;
        if original.is_empty() {
            bail!("autoeq: no valid FR points for {name}");
        }
        let mut corrected = Vec::new();
        if !eq_b64.is_empty()
            && let Ok(eq) = decode_base64(&eq_b64)
        {
            corrected = decode_fr_curve(&freq, &eq).unwrap_or_default();
        }
        let d = FrData { original, corrected };
        let slug = cache_file("fr", source, form, name, rig, &used);
        if let Ok(out) = bad_apple_core::gojson::marshal(&d) {
            let _ = write_private(&dir.join(slug), &out);
        }
        Ok(d)
    }
}

/// `DefaultTarget`: the default Harman target for a headphone form factor.
pub fn default_target(form: &str) -> String {
    if form.eq_ignore_ascii_case("in-ear") {
        "Harman in-ear 2019".into()
    } else {
        "Harman over-ear 2018".into()
    }
}

/// The cache file for one model. The readable part is `slugify`'s, which maps "HD 58X" and "HD-58X" to the same text, and
/// leaves out the rig and the form, so the exact inputs are folded into a hash that goes with it.
fn cache_file(kind: &str, source: &str, form: &str, name: &str, rig: &str, target: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a
    for b in [source, form, name, rig, target]
        .iter()
        .flat_map(|s| s.bytes().chain(std::iter::once(0)))
    {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}-{h:016x}_{kind}.json", slugify(&format!("{source}_{name}_{target}")))
}

fn fr_from_cache(dir: &Path, source: &str, form: &str, name: &str, rig: &str, target: &str) -> Option<FrData> {
    let slug = cache_file("fr", source, form, name, rig, target);
    let raw = fs::read(dir.join(slug)).ok()?;
    serde_json::from_slice::<FrData>(&raw)
        .ok()
        .filter(|d| !d.original.is_empty())
}

/// A kept list that parses and is not empty.
fn read_kept<T: serde::de::DeserializeOwned>(path: &Path) -> Option<Vec<T>> {
    serde_json::from_slice::<Vec<T>>(&fs::read(path).ok()?)
        .ok()
        .filter(|v| !v.is_empty())
}

/// `os.MkdirAll(p, 0o700)`.
fn create_private_dir(p: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

/// `os.WriteFile(path, data, 0o600)`.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = fs::OpenOptions::new();
    o.create(true).write(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(path)?.write_all(data)
}

/// `parseAPO`: EqualizerAPO parametric EQ text. A line is a preamp or a filter, anything else is ignored; no filters at all
/// is an error, not an empty EQ.
pub fn parse_apo(text: &str) -> Result<Settings> {
    let mut s = Settings::default();
    for line in text.lines() {
        if let Some(m) = preamp_re().captures(line) {
            s.preamp = m[1].parse().unwrap_or(0.0);
        } else if let Some(m) = filter_re().captures(line) {
            s.bands.push(Band {
                kind: m[1].to_uppercase(),
                freq: m[2].parse().unwrap_or(0.0),
                gain: m[3].parse().unwrap_or(0.0),
                q: m[4].parse().unwrap_or(0.0),
                enabled: true,
            });
        }
    }
    if s.bands.is_empty() {
        bail!("autoeq: no filter bands found in response");
    }
    Ok(s)
}

/// `ExportAPO`: the settings in EqualizerAPO text format.
pub fn export_apo(s: &Settings) -> String {
    let mut out = format!("Preamp: {:.1} dB\n", s.preamp);
    for (i, b) in s.bands.iter().enumerate() {
        let on = if b.enabled { "ON" } else { "OFF" };
        let lbl = match b.kind.to_uppercase().as_str() {
            "LSC" => "LSC",
            "HSC" => "HSC",
            _ => "PK",
        };
        out += &format!(
            "Filter {}: {on} {lbl} Fc {:.0} Hz Gain {:.1} dB Q {:.2}\n",
            i + 1,
            b.freq,
            b.gain,
            b.q
        );
    }
    out
}

/// `decodeFRCurve`: points from paired float16 frequency and gain byte slices, keeping 20 Hz to 20 kHz.
pub fn decode_fr_curve(freq: &[u8], gain: &[u8]) -> Result<Vec<FrPoint>> {
    let n = freq.len() / 2;
    if n == 0 || gain.len() / 2 != n {
        bail!("mismatched lengths freq={} gain={}", freq.len(), gain.len());
    }
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let f = f64::from(f16_to_f32(u16::from(freq[i * 2]) | u16::from(freq[i * 2 + 1]) << 8));
        let g = f64::from(f16_to_f32(u16::from(gain[i * 2]) | u16::from(gain[i * 2 + 1]) << 8));
        if (20.0..=20000.0).contains(&f) {
            pts.push(FrPoint { freq: f, gain: g });
        }
    }
    Ok(pts)
}

/// `f16ToF32`: an IEEE 754 half-precision float.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let mut exp = u32::from(h & 0x7C00) >> 10;
    let mut mant = u32::from(h & 0x03FF);
    let bits = match exp {
        0 => {
            if mant == 0 {
                sign
            } else {
                exp = 1;
                while mant & 0x0400 == 0 {
                    mant <<= 1;
                    exp = exp.wrapping_sub(1);
                }
                mant &= 0x03FF;
                sign | (exp.wrapping_add(127 - 15)) << 23 | mant << 13
            }
        }
        31 => sign | 0x7F80_0000 | mant << 13,
        _ => sign | (exp + 127 - 15) << 23 | mant << 13,
    };
    f32::from_bits(bits)
}

/// Standard base64 as Go's decoder reads it: line breaks are skipped, and unused trailing bits are not an error.
fn decode_base64(s: &str) -> std::result::Result<Vec<u8>, base64::DecodeError> {
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    let cfg = base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true);
    base64::engine::GeneralPurpose::new(&base64::alphabet::STANDARD, cfg).decode(clean)
}

/// `slugify`: lower case, anything but a-z and 0-9 becomes `_`, per character.
pub fn slugify(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod cache_key_tests {
    use super::cache_file;

    #[test]
    fn models_that_slugify_alike_get_their_own_cache_files() {
        let a = cache_file("fr", "oratory1990", "over-ear", "HD 58X", "GRAS 43AG", "Harman");
        assert_ne!(
            a,
            cache_file("fr", "oratory1990", "over-ear", "HD-58X", "GRAS 43AG", "Harman")
        );
        assert_ne!(
            a,
            cache_file("fr", "oratory1990", "over-ear", "HD 58X", "711", "Harman")
        );
        assert_ne!(
            a,
            cache_file("fr", "oratory1990", "in-ear", "HD 58X", "GRAS 43AG", "Harman")
        );
        assert_eq!(
            a,
            cache_file("fr", "oratory1990", "over-ear", "HD 58X", "GRAS 43AG", "Harman")
        );
        assert!(
            a.starts_with("oratory1990_hd_58x_harman-") && a.ends_with("_fr.json"),
            "{a}"
        );
    }
}

/// Progress of the background download of every model's default-target profile into this machine's cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct WarmStatus {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
}

static WARM: std::sync::Mutex<WarmStatus> = std::sync::Mutex::new(WarmStatus {
    running: false,
    done: 0,
    total: 0,
    failed: 0,
});

fn warm_state() -> std::sync::MutexGuard<'static, WarmStatus> {
    WARM.lock().unwrap_or_else(|e| e.into_inner())
}

/// The current progress (zero values before the first run).
pub fn warming() -> WarmStatus {
    *warm_state()
}

impl AutoEq {
    fn cached_bands(&self, m: &Model) -> bool {
        self.cache_dir().is_ok_and(|d| {
            d.join(cache_file(
                "bands",
                &m.source,
                &m.form,
                &m.name,
                &m.rig,
                &default_target(&m.form),
            ))
            .exists()
        })
    }

    fn keep_none(&self, m: &Model) {
        let none = Settings {
            preamp: 0.0,
            bands: Vec::new(),
        };
        if let (Ok(dir), Ok(out)) = (self.cache_dir(), bad_apple_core::gojson::marshal(&none)) {
            let file = cache_file("bands", &m.source, &m.form, &m.name, &m.rig, &default_target(&m.form));
            let _ = write_private(&dir.join(file), &out);
        }
    }

    /// Downloads the model list and then each model's default-target profile into the cache, one request at a time with a
    /// `pause` between them (about 8,850 small requests). Resumable: a profile already cached is skipped, so each later start
    /// fetches only what is missing. Nothing is shipped or redistributed; each user's engine fetches the data for that user.
    /// Pauses after five failures in a row (offline, or the site is down) and runs one at a time.
    pub fn warm(&self, ctx: &Context, pause: Duration) {
        {
            let mut w = warm_state();
            if w.running {
                return;
            }
            w.running = true;
        }
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                warm_state().running = false;
            }
        }
        let _done = Done;
        self.refresh(ctx);
        let Ok(models) = self.fetch_index(ctx) else { return };
        if models.is_empty() {
            return;
        }
        *warm_state() = WarmStatus {
            running: true,
            done: 0,
            total: models.len(),
            failed: 0,
        };
        let (mut fails, mut fetched) = (0, 0);
        for m in &models {
            if ctx.err().is_some() {
                return;
            }
            if self.cached_bands(m) {
                warm_state().done += 1;
                continue;
            }
            match self.fetch_bands(ctx, &m.source, &m.form, &m.name, &m.rig, "") {
                Ok(_) => {
                    fails = 0;
                    fetched += 1;
                    warm_state().done += 1;
                }
                Err(err) => {
                    warm_state().failed += 1;
                    // The site's own "there is none" is kept as an empty profile, so later starts do not ask again;
                    // choosing the model still does.
                    let why = err.to_string();
                    if why.ends_with("HTTP 422") || why.contains("no parametric EQ") {
                        self.keep_none(m);
                    }
                    // A 422 is the site answering that it cannot equalise this one model (it lists a few without a
                    // measurement), so it does not count towards "offline or down": those stay uncached and would
                    // otherwise add up to a pause at the same place on every start.
                    if !err.to_string().ends_with("HTTP 422") {
                        fails += 1;
                    }
                    if fails >= 5 {
                        eprintln!("[autoeq] warm-up paused after repeated failures: {err}");
                        return;
                    }
                }
            }
            std::thread::sleep(pause);
        }
        eprintln!(
            "[autoeq] preset cache: {} profiles on disk, {fetched} downloaded this run",
            warm_state().done
        );
    }
}

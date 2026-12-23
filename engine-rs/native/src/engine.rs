//! The playback side. The engine runs inside this process (`bad-apple-server`, the Rust engine): ALAC and AAC are decoded by
//! the Rust players and written to the sound card through ALSA, with no Go engine and no libvlc. This module drives it
//! through the engine's own request pipeline (`ApiServer::call`), the same routes and bodies Electron uses over the loopback.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use bad_apple_server::assemble::{ApiServer, ServerConfig};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// The port of the engine's loopback listener (the session lock and the page guard want one); `ADAM_NATIVE_PORT`
/// changes it. It is not 20025, which Electron's engine keeps.
const DEFAULT_PORT: u16 = 20027;

static SERVER: OnceLock<std::result::Result<Arc<ApiServer>, String>> = OnceLock::new();

/// One request to the engine, answered in this process.
pub(crate) fn call(method: &str, path: &str, body: Option<&Value>) -> Result<String> {
    // Tests must never reach a real engine (they would change the volume and position of whatever is playing).
    if cfg!(test) {
        bail!("no engine in tests: {method} {path}");
    }
    let srv = server()?;
    let bytes = body.map(|b| b.to_string().into_bytes());
    let (code, out) = srv.call(method, path, bytes.as_deref());
    let text = String::from_utf8_lossy(&out).into_owned();
    if !(200..300).contains(&code) {
        bail!("engine {path}: HTTP {code} {}", text.trim());
    }
    Ok(text)
}

/// The directory that holds `libdrm_client.so` (and the `hybris-linker` next to it): `$ADAM_DRM_DIR`, the binary's own
/// directory, then a checkout's `electron/dist/resources` and `drm`.
fn drm_dir() -> Option<PathBuf> {
    let lib = if cfg!(windows) { "libdrm_client.dll" } else { "libdrm_client.so" };
    let mut dirs = vec![std::env::var_os("ADAM_DRM_DIR").map(PathBuf::from)];
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    for s in starts.into_iter().flatten() {
        dirs.push(s.parent().map(PathBuf::from));
        for a in s.ancestors() {
            dirs.push(Some(a.join("electron/dist/resources")));
            dirs.push(Some(a.join("drm")));
        }
    }
    dirs.into_iter().flatten().find(|d| d.join(lib).is_file())
}

/// The engine of this process, started on first use. `ADAM_NATIVE_NO_DRM=1` starts it without the DRM layer (AAC and
/// music videos only, and it never takes the Apple session's lock, so it can run beside another engine).
fn server() -> Result<&'static Arc<ApiServer>> {
    SERVER
        .get_or_init(|| start_server().map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| anyhow!("{e}"))
}

fn start_server() -> Result<Arc<ApiServer>> {
    let cfg = bad_apple_server::assemble::load_config(&bad_apple_appdir::config().join("engine-data"))
        .unwrap_or_else(|_| bad_apple_core::config::ConfigSet::defaults());
    let no_drm = std::env::var("ADAM_NATIVE_NO_DRM").as_deref() == Ok("1");
    let drm_base_dir = std::env::var("ADAM_DRM_FILES")
        .ok()
        .filter(|d| !d.is_empty())
        .or_else(|| Some(cfg.drm_base_dir.clone()).filter(|d| !d.is_empty()))
        .unwrap_or_else(|| bad_apple_appdir::config().join("drm/files").to_string_lossy().into_owned());
    let drm_binary_path = if no_drm {
        // Nothing to load from here: the engine reports "DRM backend unavailable" and runs without it.
        std::env::temp_dir().join("adam-native-no-drm").to_string_lossy().into_owned()
    } else {
        drm_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
    };
    bad_apple_streams::aacstream::cache::warm_cache();
    let port = std::env::var("ADAM_NATIVE_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let srv = ApiServer::new(
        port,
        &ServerConfig {
            drm_binary_path,
            drm_base_dir,
            export_floor_kbps: cfg.export_throttle_floor_kbps,
            alac_max: cfg.alac_max,
            get_m3u8_from_device: cfg.get_m3u8_from_device,
            get_m3u8_all: cfg.get_m3u8_mode == "all",
        },
    );
    srv.start().map_err(|e| anyhow!("the engine did not start: {e}"))?;
    // The direct player decodes ALAC and AAC and writes them to the device: libvlc is never used.
    if !srv.engine.direct.supported() {
        bail!("this platform has no audio output layer");
    }
    srv.engine.direct.set_enabled(true);
    // Lossless takes the sound card exclusively; a card PipeWire holds is asked to let go for this session and is given back
    // on exit. `ADAM_NATIVE_PIPEWIRE=0` leaves PipeWire alone (a busy card then cannot play lossless).
    srv.engine
        .direct
        .set_pipewire(std::env::var("ADAM_NATIVE_PIPEWIRE").as_deref() != Ok("0"));
    apply_audio_to(&srv.engine);
    Ok(Arc::new(srv))
}

/// Gives the engine the audio choices saved in the prefs: the equalizer (and whether it is on), loudness normalisation, and
/// the output device and mode. Takes effect on the next track (the equalizer and normalisation within a moment).
fn apply_audio_to(e: &bad_apple_server::engine::Engine) {
    let d = &e.direct;
    d.set_eq_enabled(crate::prefs::get_bool("eq", false));
    d.set_normalise(crate::prefs::get_bool("soundcheck", false));
    // `direct` off sends lossless through the system mixer instead of taking the card exclusively.
    d.set_output(crate::prefs::get_str("output_device"), crate::prefs::get_bool("direct", true));
    if let Some(eq) = &e.autoeq {
        d.set_eq(&eq.active_now());
    }
}

/// Re-reads the audio prefs into the running engine (a setting changed).
pub fn apply_audio() {
    if cfg!(test) {
        return;
    }
    if let Ok(srv) = server() {
        apply_audio_to(&srv.engine);
    }
}

/// The output devices to choose from: (id, name). Empty where the platform lists none.
pub fn output_devices() -> Vec<(String, String)> {
    if cfg!(test) {
        return Vec::new();
    }
    server().map(|s| s.engine.direct.output_devices()).unwrap_or_default()
}

/// Headphone models from AutoEQ matching `query`: (name, source, rig, form).
pub fn eq_models(query: &str) -> Vec<(String, String, String, String)> {
    let q: String = query
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .collect();
    let Ok(body) = call("GET", &format!("/api/v1/eq/models?limit=40&q={}", q.replace(' ', "%20")), None) else {
        return Vec::new();
    };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    v["models"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    let f = |k: &str| m[k].as_str().unwrap_or_default().to_owned();
                    (f("name"), f("source"), f("rig"), f("form"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Fetches the correction for a headphone from AutoEQ and makes it the equalizer.
pub fn eq_apply(name: &str, source: &str, rig: &str, form: &str) -> Result<()> {
    call(
        "POST",
        "/api/v1/eq/apply",
        Some(&json!({ "name": name, "source": source, "rig": rig, "form": form })),
    )?;
    Ok(())
}

/// Removes the equalizer settings (no headphone correction).
pub fn eq_clear() {
    let _ = call("DELETE", "/api/v1/eq", None);
}

/// Loads the track behind the one playing so it follows without a gap (a crossfade of `crossfade_ms` when it is not 0).
/// Returns the session the engine opened for it. Fails when the engine cannot queue it (the track plays on another output, or
/// nothing plays): the caller then starts it the ordinary way when the current one ends.
pub fn preload(
    asset_id: &str,
    storefront: &str,
    token: &str,
    user_token: &str,
    crossfade_ms: u32,
) -> Result<String> {
    ensure()?;
    let body = start_body(asset_id, storefront, token, user_token, crate::prefs::get_bool("atmos", false), crate::prefs::get_bool("lossless", true));
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("no session id"))?
        .to_owned();
    call(
        "POST",
        "/api/v1/vlc/load",
        Some(&json!({ "sessionId": id, "assetId": asset_id, "startMs": 0, "queueNext": true, "crossfadeMs": crossfade_ms })),
    )?;
    if let Ok(mut q) = QUEUED.lock() {
        q.clone_from(&id);
    }
    Ok(id)
}

/// The session queued behind the one playing, until it starts.
static QUEUED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Starts the engine when it is not running yet (the first sign-in or play does it anyway).
pub fn ensure() -> Result<()> {
    if cfg!(test) {
        bail!("no engine in tests");
    }
    server().map(|_| ())
}

/// Stops playback and the engine (the sound card is released, the Apple session's lock is let go). Called on exit.
pub fn shutdown() {
    if let Some(Ok(srv)) = SERVER.get() {
        srv.stop();
    }
}

/// The body of `POST /api/v1/playback`: Atmos is asked for only when the setting is on (the engine then renders it to
/// binaural stereo for headphones), and lossless only when Lossless Audio is on (off: the engine opens AAC).
fn start_body(asset_id: &str, storefront: &str, token: &str, user_token: &str, atmos: bool, lossless: bool) -> Value {
    json!({
        "assetId": asset_id,
        "storefront": storefront,
        "token": token,
        "mediaUserToken": user_token,
        "capabilities": { "lossless": lossless, "hiRes": false, "video": false, "atmos": atmos },
    })
}

/// Opens `asset_id` (a catalog song id) and starts it: lossless when the account and the track allow it, else AAC.
pub fn start(asset_id: &str, storefront: &str, token: &str, user_token: &str) -> Result<()> {
    ensure()?;
    mv_stop();
    // Silence the old track while the new one opens, so the two never overlap or click at the switch.
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let body = start_body(
        asset_id,
        storefront,
        token,
        user_token,
        crate::prefs::get_bool("atmos", false),
        crate::prefs::get_bool("lossless", true),
    );
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("no session id"))?
        .to_owned();
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&id);
    }
    if let Ok(mut q) = QUEUED.lock() {
        q.clear();
    }
    call(
        "POST",
        "/api/v1/vlc/load",
        Some(&json!({ "sessionId": id, "assetId": asset_id, "startMs": 0 })),
    )?;
    // The player keeps the last level it was given: back up to full once the new track is loaded.
    let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": 100 })));
    Ok(())
}

/// Starts a live station (Apple Music 1 and the other live stations; `station_hash` is the id the station page carries,
/// empty for a station without one). The audio is the station's Widevine AAC stream, decoded in this process.
#[allow(dead_code)] // the radio page calls it once the UI starts stations from here
pub fn radio(station_id: &str, station_hash: &str, token: &str, user_token: &str) -> Result<()> {
    ensure()?;
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    if let Ok(mut cur) = SESSION.lock() {
        *cur = format!("radio:{station_id}");
    }
    call(
        "POST",
        "/api/v1/radio/play",
        Some(&json!({
            "stationId": station_id,
            "stationHash": station_hash,
            "token": token,
            "mediaUserToken": user_token,
        })),
    )?;
    let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": 100 })));
    Ok(())
}

// ── music videos ──

pub use bad_apple_server::mvplay::{MvFrame, MvInfo};

static MV: std::sync::Mutex<Option<bad_apple_server::mvplay::Mv>> = std::sync::Mutex::new(None);

/// Starts a music video: the sound plays like a song (clock, pause, resume, seek and volume work as for one) and the picture is
/// decoded in software (FFmpeg, found as `$ADAM_FFMPEG` or `ffmpeg`) into frames that [`mv_frame`] hands out. `max_height` is
/// the tallest picture decoded (0: 720).
pub fn mv_start(asset_id: &str, storefront: &str, token: &str, user_token: &str, max_height: i32) -> Result<MvInfo> {
    ensure()?;
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let srv = server()?;
    let mv = bad_apple_server::mvplay::Mv::start(
        &srv.engine,
        &bad_apple_server::mvplay::MvRequest {
            asset_id: asset_id.to_owned(),
            storefront: storefront.to_owned(),
            token: token.to_owned(),
            media_user_token: user_token.to_owned(),
            max_height,
        },
    )
    .map_err(|e| anyhow!("{e}"))?;
    let info = mv.info().clone();
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&info.session_id);
    }
    *MV.lock().map_err(|_| anyhow!("video state"))? = Some(mv);
    let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": 100 })));
    Ok(info)
}

/// The picture to show now, for the position the sound is at: poll it as often as the screen is drawn. `None` before the first
/// frame is ready or when no video is playing.
#[allow(dead_code)]
pub fn mv_frame() -> Option<MvFrame> {
    let pos = clock()?.pos_ms;
    MV.lock().ok()?.as_ref()?.frame_at(pos)
}

/// Why the picture stopped, when it failed (the sound goes on).
#[allow(dead_code)]
pub fn mv_error() -> Option<String> {
    MV.lock().ok()?.as_ref()?.error()
}

/// Stops the video (sound, picture, session).
pub fn mv_stop() {
    if let Some(mv) = MV.lock().ok().and_then(|mut m| m.take()) {
        mv.stop();
    }
}

pub fn set_volume(v: i64) {
    let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": v })));
}

pub fn pause() {
    let _ = call("POST", "/api/v1/vlc/pause", None);
}

pub fn resume() {
    let _ = call("POST", "/api/v1/vlc/resume", None);
}

pub fn stop() {
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/stop", None);
}

/// The playback session the player was last started for. The engine only lets a seek through when it names it.
static SESSION: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// True when the engine accepted the seek.
pub fn seek(pos_ms: i64) -> bool {
    if let Some(mv) = MV.lock().ok().as_ref().and_then(|m| m.as_ref()) {
        mv.seek(pos_ms);
    }
    let id = SESSION.lock().map(|s| s.clone()).unwrap_or_default();
    call(
        "POST",
        "/api/v1/vlc/seek",
        Some(&json!({ "posMs": pos_ms, "sessionId": id })),
    )
    .is_ok()
}

/// How the track now playing reaches the speakers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quality {
    /// ALAC, bit-perfect to the device (not AAC, a radio station or a video's sound).
    pub lossless: bool,
    pub rate: u32,
    pub bits: u32,
    pub channels: u32,
    /// Opened exclusively (no mixer or resampler between the player and the card).
    pub exclusive: bool,
    pub device: String,
}

pub fn quality() -> Option<Quality> {
    parse_quality(&call("GET", "/api/v1/audio/output", None).ok()?)
}

/// The engine's `GET /audio/output` answer as a [`Quality`]; `None` while nothing plays.
fn parse_quality(body: &str) -> Option<Quality> {
    let v: Value = serde_json::from_str(body).ok()?;
    if !v["active"].as_bool().unwrap_or(false) {
        return None;
    }
    let n = &v["negotiated"];
    Some(Quality {
        lossless: v["lossless"].as_bool().unwrap_or(false),
        rate: n["rate"].as_u64().unwrap_or(0) as u32,
        bits: n["bits"].as_u64().unwrap_or(0) as u32,
        channels: n["channels"].as_u64().unwrap_or(0) as u32,
        exclusive: n["exclusive"].as_bool().unwrap_or(false),
        device: n["device"].as_str().unwrap_or_default().to_owned(),
    })
}

/// Where the player is: position and length in ms, and whether it is playing.
pub struct Clock {
    pub pos_ms: i64,
    pub len_ms: i64,
    pub playing: bool,
    pub ended: bool,
    /// The queued track (see [`preload`]) began: it is the one playing now.
    pub adopted: bool,
}

pub fn clock() -> Option<Clock> {
    parse_clock(&call("GET", "/api/v1/vlc/time", None).ok()?)
}

fn parse_clock(body: &str) -> Option<Clock> {
    let v: Value = serde_json::from_str(body).ok()?;
    let state = v["state"].as_str().unwrap_or("");
    // The player moved on to the track queued behind the last one: seeks name its session from here.
    let mut adopted = false;
    if let Some(sid) = v["sessionId"].as_str().filter(|s| !s.is_empty()) {
        let queued = QUEUED.lock().map(|q| q.clone()).unwrap_or_default();
        if sid == queued {
            if let Ok(mut cur) = SESSION.lock() {
                sid.clone_into(&mut cur);
            }
            if let Ok(mut q) = QUEUED.lock() {
                q.clear();
            }
            adopted = true;
        }
    }
    Some(Clock {
        adopted,
        pos_ms: v["posMs"].as_i64().unwrap_or(0),
        len_ms: v["lengthMs"].as_i64().unwrap_or(0),
        playing: state == "playing" || state == "buffering" || state == "opening",
        ended: state == "ended" || state == "stopped",
    })
}

/// The prompt Apple is waiting on.
#[derive(Default, Clone, PartialEq)]
pub struct Challenge {
    pub id: Option<u64>,
    /// `credentials`, `two_factor`, `device_approval` or `dialog_choice`.
    pub kind: String,
    pub title: String,
    pub description: String,
    /// For a `dialog_choice`: the buttons Apple's dialog offers, in order.
    pub buttons: Vec<String>,
}

/// Where the engine's sign-in stands.
#[derive(Default, Clone)]
pub struct Auth {
    /// `signed_out`, `signing_in`, `challenging`, `signed_in` or `failed`.
    pub state: String,
    /// FairPlay is up, or the engine reports lossless decryption: the sign-in is complete.
    pub ready: bool,
    pub challenge: Option<Challenge>,
    /// Why the last sign-in failed, as Apple or the engine worded it, and where it can be fixed.
    pub failure: Option<(String, Option<String>)>,
}

pub fn auth() -> Option<Auth> {
    parse_auth(&call("GET", "/api/v1/drm/status", None).ok()?)
}

fn parse_auth(body: &str) -> Option<Auth> {
    let v: Value = serde_json::from_str(body).ok()?;
    let text = |x: &Value| x.as_str().unwrap_or("").to_owned();
    Some(Auth {
        state: text(&v["state"]["authentication"]),
        ready: text(&v["state"]["fairplay"]) == "ready" || v["capabilities"]["cbcs"].as_bool() == Some(true),
        challenge: v.get("challenge").filter(|c| c.is_object()).map(|c| Challenge {
            id: c["id"].as_u64(),
            kind: text(&c["type"]),
            title: text(&c["title"]),
            description: text(&c["description"]),
            buttons: text(&c["metadata"]["buttons"])
                .split('\n')
                .filter(|b| !b.is_empty())
                .map(str::to_owned)
                .collect(),
        }),
        failure: v.get("failure").filter(|f| f.is_object()).map(|f| {
            (
                text(&f["message"]),
                f["url"].as_str().filter(|u| !u.is_empty()).map(str::to_owned),
            )
        }),
    })
}

/// Starts the sign-in; its progress is read with [`auth`].
pub fn sign_in(email: &str, password: &str) -> Result<()> {
    ensure()?;
    call(
        "POST",
        "/api/v1/drm/authenticate",
        Some(&json!({ "email": email, "password": password })),
    )?;
    Ok(())
}

/// Answers the prompt Apple is waiting on (the six-digit code).
pub fn answer(reply: &str) -> Result<()> {
    call("POST", "/api/v1/drm/challenge", Some(&json!({ "reply": reply })))?;
    Ok(())
}

pub fn cancel_sign_in() {
    let _ = call("POST", "/api/v1/drm/authenticate/cancel", None);
}

pub fn sign_out() {
    let _ = call("POST", "/api/v1/drm/logout", None);
}

/// The song cache as the engine reports it.
#[derive(Clone, Default, PartialEq)]
pub struct CacheInfo {
    pub size: i64,
    pub limit: i64,
    pub count: i64,
    pub ttl_days: i64,
}

/// What the engine's library store holds: songs, albums, playlists, when it last synced, and whether it wants a sync.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryStatus {
    pub songs: i64,
    pub albums: i64,
    pub playlists: i64,
    pub synced_at: String,
    pub needs_sync: bool,
}

pub fn library_status() -> Option<LibraryStatus> {
    let v: Value = serde_json::from_str(&call("GET", "/api/v1/library/status", None).ok()?).ok()?;
    Some(LibraryStatus {
        songs: v["songs"].as_i64()?,
        albums: v["albums"].as_i64()?,
        playlists: v["playlists"].as_i64()?,
        synced_at: v["syncedAt"].as_str().unwrap_or_default().to_owned(),
        needs_sync: v["needsSync"].as_bool().unwrap_or(true),
    })
}

/// Hands the engine the signed-in tokens (its library fetches use them), then the synced library.
pub fn library_ingest(dev: &str, user: &str, payload: &Value) -> Result<()> {
    ensure()?;
    call("POST", "/api/v1/library/token", Some(&json!({ "musicUserToken": user, "developerToken": dev })))?;
    call("POST", "/api/v1/library/ingest", Some(payload))?;
    Ok(())
}

pub fn cache_info() -> Option<CacheInfo> {
    let v: Value = serde_json::from_str(&call("GET", "/api/v1/cache/stats", None).ok()?).ok()?;
    let p = &v["persistent"];
    p["available"].as_bool()?.then(|| CacheInfo {
        size: p["sizeBytes"].as_i64().unwrap_or(0),
        limit: p["limitBytes"].as_i64().unwrap_or(0),
        count: p["count"].as_i64().unwrap_or(0),
        ttl_days: p["ttlDays"].as_i64().unwrap_or(0),
    })
}

/// Empties a cache: `persistent` (the songs) or `prewarm`.
pub fn clear_cache(what: &str) -> bool {
    call("DELETE", &format!("/api/v1/cache/playback?what={what}"), None).is_ok()
}

/// Sets the song cache's size limit (MB, 0 = default) and expiry (days, 0 = never).
pub fn set_cache(limit_mb: i64, ttl_days: i64) -> bool {
    let body = json!({ "persistLimitMB": limit_mb, "persistTTLDays": ttl_days });
    call("PUT", "/api/v1/cache/config", Some(&body)).is_ok()
}

/// The music-video cache: on or off, its capacity and what it holds (bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MvCache {
    pub enabled: bool,
    pub max_bytes: i64,
    pub used: i64,
}

fn parse_mv_cache(text: &str) -> Option<MvCache> {
    let v: Value = serde_json::from_str(text).ok()?;
    Some(MvCache {
        enabled: v["enabled"].as_bool()?,
        max_bytes: v["maxBytes"].as_i64().unwrap_or(0),
        used: v["sizeBytes"].as_i64().unwrap_or(0),
    })
}

pub fn mv_cache() -> Option<MvCache> {
    parse_mv_cache(&call("GET", "/api/v1/cache/mv", None).ok()?)
}

/// Turns the music-video cache on or off and/or sets its capacity (bytes).
pub fn set_mv_cache(enabled: Option<bool>, max_bytes: Option<i64>) -> bool {
    let mut body = json!({});
    if let Some(e) = enabled {
        body["enabled"] = json!(e);
    }
    if let Some(m) = max_bytes {
        body["maxBytes"] = json!(m);
    }
    call("PUT", "/api/v1/cache/mv", Some(&body)).is_ok()
}

/// What the engine says about itself, for the Settings overview: (label, value) pairs.
pub fn status_lines() -> Vec<(&'static str, String)> {
    let Some(v) = call("GET", "/api/v1/drm/status", None)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return vec![("Engine", "not running".to_owned())];
    };
    let text = |x: &Value| {
        let s = x.as_str().unwrap_or("").to_owned();
        if s.is_empty() { "unknown".to_owned() } else { s }
    };
    vec![
        ("Engine", "running".to_owned()),
        ("FairPlay", text(&v["state"]["fairplay"])),
        ("Session", text(&v["state"]["authentication"])),
        (
            "Lossless",
            if v["capabilities"]["cbcs"].as_bool() == Some(true) {
                "available"
            } else {
                "unavailable"
            }
            .to_owned(),
        ),
    ]
}

#[cfg(test)]
mod quality_tests {
    use super::*;

    #[test]
    fn an_active_exclusive_alac_track_is_lossless_with_its_format() {
        let q = parse_quality(
            r#"{"active":true,"lossless":true,"negotiated":{"rate":96000,"bits":24,"channels":2,"exclusive":true,"device":"hw:1,0"}}"#,
        )
        .unwrap();
        assert_eq!(
            q,
            Quality {
                lossless: true,
                rate: 96_000,
                bits: 24,
                channels: 2,
                exclusive: true,
                device: "hw:1,0".into()
            }
        );
    }

    #[test]
    fn lossy_audio_on_an_exclusive_device_is_not_lossless() {
        let q = parse_quality(r#"{"active":true,"lossless":false,"negotiated":{"rate":48000,"bits":16,"exclusive":true}}"#).unwrap();
        assert!(!q.lossless && q.exclusive);
    }

    #[test]
    fn nothing_playing_or_a_bad_answer_is_none() {
        assert!(parse_quality(r#"{"active":false,"lossless":true}"#).is_none());
        assert!(parse_quality("not json").is_none());
        assert!(parse_quality("{}").is_none());
    }

    #[test]
    fn atmos_is_asked_for_only_when_the_setting_is_on() {
        let off = start_body("1", "us", "d", "u", false, true);
        assert_eq!(off["capabilities"]["atmos"], json!(false));
        assert_eq!(off["capabilities"]["lossless"], json!(true));
        let on = start_body("1", "us", "d", "u", true, true);
        assert_eq!(on["capabilities"]["atmos"], json!(true));
        assert_eq!((on["assetId"].as_str(), on["storefront"].as_str()), (Some("1"), Some("us")));
    }

    #[test]
    fn lossless_is_asked_for_only_when_the_setting_is_on() {
        assert_eq!(start_body("1", "us", "d", "u", false, false)["capabilities"]["lossless"], json!(false));
        assert_eq!(start_body("1", "us", "d", "u", false, true)["capabilities"]["lossless"], json!(true));
    }

    #[test]
    fn the_video_cache_answer_is_read() {
        let m = parse_mv_cache(r#"{"enabled":true,"maxBytes":2147483648,"sizeBytes":1048576,"quality":"1080p"}"#).unwrap();
        assert_eq!(m, MvCache { enabled: true, max_bytes: 2 << 30, used: 1 << 20 });
        assert!(parse_mv_cache("nope").is_none());
    }
}

#[cfg(test)]
mod answer_tests {
    use super::*;

    #[test]
    fn the_clock_reads_position_length_and_state() {
        let c = parse_clock(r#"{"state":"playing","posMs":1500,"lengthMs":200000,"sessionId":"s1"}"#).unwrap();
        assert_eq!((c.pos_ms, c.len_ms, c.playing, c.ended, c.adopted), (1500, 200_000, true, false, false));
        for st in ["buffering", "opening"] {
            assert!(parse_clock(&format!(r#"{{"state":"{st}"}}"#)).unwrap().playing);
        }
        for st in ["ended", "stopped"] {
            let c = parse_clock(&format!(r#"{{"state":"{st}"}}"#)).unwrap();
            assert!(c.ended && !c.playing);
        }
        let c = parse_clock(r#"{"state":"paused"}"#).unwrap();
        assert!(!c.playing && !c.ended);
        assert!(parse_clock("garbage").is_none());
    }

    #[test]
    fn the_queued_track_is_adopted_when_the_player_reaches_it() {
        // Tests share these two cells with nothing else that runs in this process.
        *QUEUED.lock().unwrap() = "next-session".into();
        let c = parse_clock(r#"{"state":"playing","sessionId":"other"}"#).unwrap();
        assert!(!c.adopted);
        let c = parse_clock(r#"{"state":"playing","sessionId":"next-session"}"#).unwrap();
        assert!(c.adopted);
        assert_eq!(*SESSION.lock().unwrap(), "next-session", "seeks now name the adopted session");
        assert!(QUEUED.lock().unwrap().is_empty());
        SESSION.lock().unwrap().clear();
    }

    #[test]
    fn a_sign_in_challenge_and_a_failure_are_read() {
        let a = parse_auth(
            r#"{"state":{"authentication":"challenging","fairplay":"starting"},
                "challenge":{"id":7,"type":"dialog_choice","title":"T","description":"D","metadata":{"buttons":"Retry\n\nCancel"}}}"#,
        )
        .unwrap();
        assert_eq!(a.state, "challenging");
        assert!(!a.ready);
        let c = a.challenge.unwrap();
        assert_eq!((c.id, c.kind.as_str(), c.title.as_str()), (Some(7), "dialog_choice", "T"));
        assert_eq!(c.buttons, ["Retry", "Cancel"], "empty lines are dropped");
        let f = parse_auth(r#"{"state":{"authentication":"failed"},"failure":{"message":"bad","url":"https://x"}}"#).unwrap();
        assert_eq!(f.failure, Some(("bad".into(), Some("https://x".into()))));
        let f = parse_auth(r#"{"state":{},"failure":{"message":"bad","url":""}}"#).unwrap();
        assert_eq!(f.failure, Some(("bad".into(), None)));
    }

    #[test]
    fn fairplay_ready_or_cbcs_means_the_sign_in_is_complete() {
        assert!(parse_auth(r#"{"state":{"fairplay":"ready"}}"#).unwrap().ready);
        assert!(parse_auth(r#"{"capabilities":{"cbcs":true}}"#).unwrap().ready);
        assert!(!parse_auth(r#"{"state":{"fairplay":"idle"}}"#).unwrap().ready);
        assert!(parse_auth("x").is_none());
    }

    /// With no engine behind it (tests never reach one) every request fails the way a stopped engine does.
    #[test]
    fn a_missing_engine_answers_with_failures_not_panics() {
        assert!(call("GET", "/api/v1/x", None).is_err());
        assert!(!seek(1000));
        assert!(clock().is_none() && quality().is_none() && auth().is_none());
        assert!(library_status().is_none() && cache_info().is_none() && mv_cache().is_none());
        assert!(!clear_cache("prewarm") && !set_cache(100, 7) && !set_mv_cache(Some(true), Some(1)));
        assert_eq!(status_lines(), vec![("Engine", "not running".to_owned())]);
        // Controls that return nothing must simply do nothing.
        pause();
        resume();
        stop();
        set_volume(50);
        mv_stop();
        assert!(mv_frame().is_none());
    }
}

//! The playback side. The engine runs inside this process (`bad-apple-server`, the Rust engine): ALAC and AAC are decoded by
//! the Rust players and written to the sound card through ALSA, with no libvlc. This module drives it
//! through the engine's own request pipeline (`ApiServer::call`), the same routes and bodies the loopback API takes.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use bad_apple_server::assemble::{ApiServer, ServerConfig};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// The port of the engine's loopback listener (the session lock and the page guard want one); `ADAM_NATIVE_PORT`
/// changes it. It is not 20025, the loopback API's usual port.
const DEFAULT_PORT: u16 = 20027;

static SERVER: OnceLock<std::result::Result<Arc<ApiServer>, String>> = OnceLock::new();

/// One request to the engine, answered in this process.
pub(crate) fn call(method: &str, path: &str, body: Option<&Value>) -> Result<String> {
    // Tests must never reach a real engine (they would change the volume and position of whatever is playing).
    #[cfg(test)]
    {
        return fake::answer(method, path, body);
    }
    #[cfg(not(test))]
    let srv = server()?;
    #[cfg(not(test))]
    {
        let bytes = body.map(|b| b.to_string().into_bytes());
        let (code, out) = srv.call(method, path, bytes.as_deref());
        let text = String::from_utf8_lossy(&out).into_owned();
        if !(200..300).contains(&code) {
            bail!("engine {path}: HTTP {code} {}", text.trim());
        }
        Ok(text)
    }
}

/// The device identity Apple sign-in presents, and the presets it can be changed to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    pub profile: String,
    pub model: String,
    /// The Android version it reports.
    pub release: String,
    /// (profile, model)
    pub presets: Vec<(String, String)>,
    pub locked: bool,
    token: String,
}

fn parse_identity(text: &str) -> Option<Identity> {
    let v: Value = serde_json::from_str(text).ok()?;
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Some(Identity {
        profile: s(&v["active"]["profile"]),
        model: s(&v["active"]["model"]),
        release: s(&v["active"]["release"]),
        presets: v["presets"].as_array().into_iter().flatten().map(|p| (s(&p["profile"]), s(&p["model"]))).collect(),
        locked: v["locked"].as_bool().unwrap_or(false),
        token: s(&v["token"]),
    })
}

pub fn identity() -> Option<Identity> {
    ensure().ok()?;
    parse_identity(&call("GET", "/api/v1/drm/identity", None).ok()?)
}

/// Changes the device identity to the preset `profile`.
pub fn identity_apply(profile: &str, of: &Identity) -> Result<()> {
    let body = json!({ "kind": "preset", "value": profile });
    #[cfg(test)]
    {
        let _ = &of.token;
        call("POST", "/api/v1/drm/identity/apply", Some(&body))?;
    }
    #[cfg(not(test))]
    {
        let bytes = body.to_string().into_bytes();
        let (code, out) = server()?.call_with(
            "POST",
            "/api/v1/drm/identity/apply",
            Some(("x-adam-identity-token", &of.token)),
            Some(&bytes),
        );
        if !(200..300).contains(&code) {
            let v: Value = serde_json::from_slice(&out).unwrap_or_default();
            bail!("{}", v["error"].as_str().unwrap_or("the device model was not changed"));
        }
    }
    Ok(())
}

/// A stand-in engine for tests: a handler answers each request (`None`: the engine is not there). Tests that set one hold
/// [`fake::lock`], so they take turns and never see each other's answers.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    pub type Handler = Box<dyn Fn(&str, &str, Option<&Value>) -> Option<(u16, String)> + Send>;
    static H: Mutex<Option<Handler>> = Mutex::new(None);
    static TURN: Mutex<()> = Mutex::new(());
    /// Every request the handler saw: method, path and body.
    pub static SEEN: Mutex<Vec<(String, String, Option<Value>)>> = Mutex::new(Vec::new());

    /// The thread of the test that installed the handler: other tests running at the same time get no engine.
    static OWNER: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);

    pub struct Guard(#[allow(dead_code)] MutexGuard<'static, ()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            *H.lock().unwrap_or_else(|e| e.into_inner()) = None;
            *OWNER.lock().unwrap_or_else(|e| e.into_inner()) = None;
            SEEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
    }

    /// Takes a turn and installs `h` until the guard is dropped.
    pub fn install(h: impl Fn(&str, &str, Option<&Value>) -> Option<(u16, String)> + Send + 'static) -> Guard {
        let g = Guard(TURN.lock().unwrap_or_else(|e| e.into_inner()));
        *H.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(h));
        *OWNER.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::thread::current().id());
        g
    }

    /// Takes a turn with no engine at all.
    pub fn none() -> Guard {
        let g = Guard(TURN.lock().unwrap_or_else(|e| e.into_inner()));
        *H.lock().unwrap_or_else(|e| e.into_inner()) = None;
        g
    }

    fn mine() -> bool {
        *OWNER.lock().unwrap_or_else(|e| e.into_inner()) == Some(std::thread::current().id())
    }

    pub fn present() -> bool {
        mine() && H.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub(super) fn answer(method: &str, path: &str, body: Option<&Value>) -> Result<String> {
        if !mine() {
            bail!("no engine in tests: {method} {path}");
        }
        SEEN.lock().unwrap_or_else(|e| e.into_inner()).push((method.into(), path.into(), body.cloned()));
        let r = H.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|h| h(method, path, body));
        match r {
            Some((code, text)) if (200..300).contains(&code) => Ok(text),
            Some((code, text)) => bail!("engine {path}: HTTP {code} {}", text.trim()),
            None => bail!("no engine in tests: {method} {path}"),
        }
    }
}

/// The directory that holds `libdrm_client.so` (and the `hybris-linker` next to it): `$ADAM_DRM_DIR`, the binary's own
/// directory, then a checkout's `drm`.
fn drm_dir() -> Option<PathBuf> {
    let lib = if cfg!(windows) { "libdrm_client.dll" } else { "libdrm_client.so" };
    let mut dirs = vec![std::env::var_os("ADAM_DRM_DIR").map(PathBuf::from)];
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    for s in starts.into_iter().flatten() {
        dirs.push(s.parent().map(PathBuf::from));
        for a in s.ancestors() {
            dirs.push(Some(a.join("drm")).filter(|d| crate::load::ours(d)));
        }
    }
    dirs.into_iter().flatten().find(|d| d.join(lib).is_file())
}

/// Asks the FairPlay session for a new account token, which it writes to `MUSIC_TOKEN`. `false` when it cannot.
pub fn renew_token() -> bool {
    server().ok().and_then(|s| s.engine.dm.as_ref().map(|dm| dm.refresh_tokens())).unwrap_or(false)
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
    // The engine is this process: it must not end it under the window. A sign-out that needs a fresh process is answered
    // with a failure, and the view records it and restarts the app.
    let _ = bad_apple_server::handlers::drm::ON_RESTART.set(|| {});
    let cfg = bad_apple_server::assemble::load_config(&bad_apple_appdir::config().join("engine-data"))
        .unwrap_or_else(|_| bad_apple_core::config::ConfigSet::defaults());
    let no_drm = std::env::var("ADAM_NATIVE_NO_DRM").as_deref() == Ok("1");
    let drm_base_dir = drm_base_dir();
    if !no_drm && !cfg!(test) {
        crate::bundled::fetch_fairplay(std::path::Path::new(&drm_base_dir));
    }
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
    let mut srv = ApiServer::new(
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
    // The window calls the engine in-process, so no other program needs the port it listens on.
    srv.require_token();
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
    restore_cache(&srv.engine);
    Ok(Arc::new(srv))
}

/// Gives the engine the audio choices saved in the prefs: the equalizer (and whether it is on), loudness normalisation, and
/// the output device and mode. Takes effect on the next track (the equalizer and normalisation within a moment).
fn apply_audio_to(e: &bad_apple_server::engine::Engine) {
    let d = &e.direct;
    d.set_eq_enabled(crate::prefs::get_bool("eq", false));
    d.set_normalise(crate::prefs::get_bool("soundcheck", false));
    // `direct` off sends lossless through the system mixer instead of taking the card exclusively.
    let device = crate::prefs::get_str("output_device").map(|saved| {
        let id = bad_apple_server::direct::current_device_id(saved.clone());
        if id != saved {
            crate::prefs::set("output_device", id.clone().into());
        }
        id
    });
    d.set_output(device, crate::prefs::get_bool("direct", true));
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
pub fn eq_apply(name: &str, source: &str, rig: &str, form: &str, target: &str) -> Result<()> {
    call(
        "POST",
        "/api/v1/eq/apply",
        Some(&json!({ "name": name, "source": source, "rig": rig, "form": form, "target": target })),
    )?;
    Ok(())
}

/// Removes the equalizer settings (no headphone correction).
pub fn eq_clear() {
    let _ = call("DELETE", "/api/v1/eq", None);
}

/// A band of the stored equalizer.
#[derive(Clone, Debug, serde::Deserialize, Default)]
#[serde(default)]
pub struct EqBand {
    #[serde(rename = "type")]
    pub kind: String,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
    pub enabled: bool,
}

#[derive(Clone, Debug, serde::Deserialize, Default)]
#[serde(default)]
pub struct EqState {
    pub preamp: f64,
    pub bands: Vec<EqBand>,
}

pub fn eq_state() -> Option<EqState> {
    serde_json::from_str(&call("GET", "/api/v1/eq", None).ok()?).ok()
}

/// The target curves AutoEQ offers, by name.
pub fn eq_targets() -> Vec<String> {
    let Ok(body) = call("GET", "/api/v1/eq/targets", None) else { return Vec::new() };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    let list = v.as_array().or_else(|| v["targets"].as_array()).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|t| t.as_str().or_else(|| t["name"].as_str()).or_else(|| t["label"].as_str()))
        .map(str::to_owned)
        .collect()
}

/// The stored equalizer as an EqualizerAPO text file.
pub fn eq_export() -> Result<String> {
    call("GET", "/api/v1/eq/export", None)
}

/// Makes an EqualizerAPO text file the equalizer.
pub fn eq_import(text: Vec<u8>) -> Result<()> {
    #[cfg(test)]
    {
        fake::answer("POST", "/api/v1/eq/import", Some(&Value::String(String::from_utf8_lossy(&text).into_owned())))?;
        return Ok(());
    }
    #[cfg(not(test))]
    {
        let (code, out) = server()?.call("POST", "/api/v1/eq/import", Some(&text));
        if !(200..300).contains(&code) {
            bail!("{}", String::from_utf8_lossy(&out).trim());
        }
        Ok(())
    }
}

/// How long Apple's audio analysis says `asset_id` takes to fade out, in ms; `None` when it has none for it.
pub fn analysis_fade_ms(asset_id: &str, storefront: &str) -> Option<u32> {
    let text = call("GET", &format!("/api/v1/audioanalysis/{asset_id}?sf={storefront}"), None).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let len = v["fadeOut"]["endMs"].as_i64()? - v["fadeOut"]["startMs"].as_i64()?;
    (len > 0).then(|| len.clamp(1000, 12_000) as u32)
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
    adaptive: bool,
    turn: u64,
) -> Result<String> {
    ensure()?;
    let body = start_body(asset_id, storefront, token, user_token, crate::prefs::get_bool("atmos", false), quality_prefs());
    let _claim = claim();
    eprintln!("[intent] preload asset={asset_id}");
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("no session id"))?
        .to_owned();
    // Something else may have been asked for since the song was chosen: it must not be queued behind that.
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if overtaken(turn) {
        return Err(anyhow!("something else was played"));
    }
    taken(&id);
    call(
        "POST",
        "/api/v1/vlc/load",
        Some(&json!({ "sessionId": id, "assetId": asset_id, "startMs": 0, "queueNext": true, "crossfadeMs": crossfade_ms, "crossfadeAdaptive": adaptive })),
    )?;
    if let Ok(mut q) = QUEUED.lock() {
        q.clone_from(&id);
    }
    set_spatial(&QUEUED_SPATIAL, session["spatialAudio"].as_str().unwrap_or_default());
    Ok(id)
}

/// Where the requests to play or stop stand: what [`preload`] is told, read when the next song is chosen.
pub fn play_turn() -> u64 {
    PLAY_GEN.load(std::sync::atomic::Ordering::SeqCst)
}

/// Takes back the preloaded track (the queue changed under it). True when the engine let it go.
pub fn unqueue() -> bool {
    let Ok(text) = call("POST", "/api/v1/vlc/unqueue", None) else { return false };
    serde_json::from_str::<Value>(&text).is_ok_and(|v| v["removed"].as_bool() == Some(true))
}

/// Songs opened ahead because the pointer rested on them: the request and the session it got, oldest first.
static HOVERED: std::sync::Mutex<Vec<(Value, String)>> = std::sync::Mutex::new(Vec::new());
const MAX_HOVERED: usize = 4;

/// Held for reading while a play or preload has a session from the engine and has not yet taken it: the engine may hand
/// out a hovered one, which must not be released under it.
static CLAIMING: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn claim() -> std::sync::RwLockReadGuard<'static, ()> {
    CLAIMING.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Opens the session of a song without playing it, so that a click finds the lookup and the key done (the engine hands
/// the same session to the same request). Four are kept; the oldest is released.
pub fn prepare(asset_id: &str, storefront: &str, token: &str, user_token: &str) -> Result<()> {
    ensure()?;
    let body = start_body(asset_id, storefront, token, user_token, crate::prefs::get_bool("atmos", false), quality_prefs());
    if HOVERED.lock().is_ok_and(|h| h.iter().any(|(b, _)| *b == body)) {
        return Ok(());
    }
    eprintln!("[intent] hover asset={asset_id}");
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"].as_str().ok_or_else(|| anyhow!("no session id"))?.to_owned();
    let old = {
        let mut h = HOVERED.lock().map_err(|_| anyhow!("hover state"))?;
        h.push((body, id));
        (h.len() > MAX_HOVERED).then(|| h.remove(0).1)
    };
    // One that is playing, or waiting to, is not released just because it was also pointed at.
    let in_use = |id: &str| [&SESSION, &QUEUED].iter().any(|s| s.lock().is_ok_and(|s| *s == id));
    if let Some(old) = old.filter(|o| !in_use(o) && o.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
        // While something is claiming, the released one is left to expire instead.
        if let Ok(_alone) = CLAIMING.try_write() {
            let _ = call("DELETE", &format!("/api/v1/playback/{old}"), None);
        }
    }
    Ok(())
}

/// The player took this session over: it is no longer the hover list's to release.
fn taken(id: &str) {
    if let Ok(mut h) = HOVERED.lock() {
        h.retain(|(_, s)| s != id);
    }
}

/// The session queued behind the one playing, until it starts.
static QUEUED: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Starts the engine when it is not running yet (the first sign-in or play does it anyway).
pub fn ensure() -> Result<()> {
    #[cfg(test)]
    {
        if fake::present() {
            return Ok(());
        }
        bail!("no engine in tests");
    }
    #[cfg(not(test))]
    server().map(|_| ())
}

/// Stops playback and the engine (the sound card is released, the Apple session's lock is let go). Called on exit.
pub fn shutdown() {
    // Once: a second caller waits for the first to finish instead of racing it.
    static STOPPED: std::sync::Once = std::sync::Once::new();
    STOPPED.call_once(|| {
        if let Some(Ok(srv)) = SERVER.get() {
            srv.stop();
        }
    });
}

/// The body of `POST /api/v1/playback`: Atmos is asked for only when the setting is on (the engine then renders it to
/// binaural stereo for headphones), and lossless only when Lossless Audio is on (off: the engine opens AAC).
fn start_body(asset_id: &str, storefront: &str, token: &str, user_token: &str, atmos: bool, (lossless, hi_res): (bool, bool)) -> Value {
    // With only the web player's sign-in there is nothing to decrypt lossless or Atmos with: asked for, the engine
    // would wait for a setup that never comes.
    let web = crate::load::web_only();
    let (atmos, lossless, hi_res) = (atmos && !web, lossless && !web, hi_res && !web);
    json!({
        "assetId": asset_id,
        "storefront": storefront,
        "token": token,
        "mediaUserToken": user_token,
        "capabilities": { "lossless": lossless, "hiRes": hi_res, "video": false, "atmos": atmos },
    })
}

/// What Settings asks to stream, as (lossless, hi-res): Lossless Audio off, or the High Quality choice, is AAC.
pub(crate) fn quality_prefs() -> (bool, bool) {
    let choice = crate::prefs::get_str("streaming_quality").unwrap_or_else(|| "lossless".into());
    let lossless = crate::prefs::get_bool("lossless", true) && choice != "high-quality";
    (lossless, lossless && choice == "hi-res-lossless")
}

/// Counts the requests to play or stop something. A slow one that a later request has overtaken must not load: the
/// lock makes "still the latest" and the load one step.
static PLAY_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PLAY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn new_play() -> u64 {
    PLAY_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

fn overtaken(mine: u64) -> bool {
    PLAY_GEN.load(std::sync::atomic::Ordering::SeqCst) != mine
}

/// Opens a video, which takes the player over as it opens, and keeps it (`keep` puts it in [`MV`]). It does so with the
/// load lock held, so that nothing newer loads meanwhile; one already overtaken is not opened, and one overtaken while
/// it opened is stopped before the newer request loads.
fn video_turn<T, R>(
    mine: u64,
    open: impl FnOnce() -> Result<T>,
    stop: impl FnOnce(T),
    keep: impl FnOnce(T) -> Result<R>,
) -> Result<R> {
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let late = || anyhow!("something else was played");
    if overtaken(mine) {
        return Err(late());
    }
    let video = open()?;
    if overtaken(mine) {
        stop(video);
        return Err(late());
    }
    let kept = keep(video)?;
    // A newer request looks for a video to stop without waiting for this lock: it may have looked before this one was kept.
    if overtaken(mine) {
        mv_stop();
        return Err(late());
    }
    Ok(kept)
}

/// Makes `mv` the video playing.
#[cfg(not(test))]
fn keep_video(mv: bad_apple_server::mvplay::Mv) -> Result<MvInfo> {
    mv.set_speed(local_speed());
    let info = mv.info().clone();
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&info.session_id);
    }
    *MV.lock().map_err(|_| anyhow!("video state"))? = Some(mv);
    apply_volume();
    Ok(info)
}

/// Opens `asset_id` (a catalog song id) and starts it: lossless when the account and the track allow it, else AAC.
pub fn start(asset_id: &str, storefront: &str, token: &str, user_token: &str) -> Result<()> {
    // Before the engine is waited for: two requests made while it starts must keep their order.
    let mine = new_play();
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
        quality_prefs(),
    );
    let _claim = claim();
    eprintln!("[intent] play asset={asset_id}");
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("no session id"))?
        .to_owned();
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if overtaken(mine) {
        // Something newer was asked for while this one opened. Its session is left to expire: the engine may
        // have handed the same one to that newer request.
        return Ok(());
    }
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&id);
    }
    set_spatial(&SPATIAL, session["spatialAudio"].as_str().unwrap_or_default());
    if let Ok(mut q) = QUEUED.lock() {
        q.clear();
    }
    taken(&id);
    call(
        "POST",
        "/api/v1/vlc/load",
        Some(&json!({ "sessionId": id, "assetId": asset_id, "startMs": 0 })),
    )?;
    apply_volume();
    Ok(())
}

/// The file from disk that is playing: what it takes to open it again at another speed or with another track.
#[derive(Clone)]
struct Local {
    session: String,
    path: std::path::PathBuf,
    /// The sound track chosen, by its index in the file; `None` takes the default one.
    audio: Option<u32>,
    /// The subtitles drawn into the video.
    burn: Option<bad_apple_localmedia::Burn>,
    /// The sound goes through this: its speed and its track change as it plays.
    tape: std::sync::Arc<bad_apple_player::TapeControl>,
    /// The rate and channels of the sound that started.
    shape: Option<(u32, u16)>,
}

static LOCAL: std::sync::Mutex<Option<Local>> = std::sync::Mutex::new(None);
static LOCAL_SPEED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
/// The tallest picture of a video file that is decoded.
const FILE_VIDEO_HEIGHT: u32 = 1080;

/// The local file playing, if the player's session is still its own.
fn local() -> Option<Local> {
    let l = LOCAL.lock().ok()?.clone()?;
    SESSION.lock().ok().filter(|s| **s == l.session).map(|_| l)
}

/// How fast the playing position runs against the clock on the wall, percent.
pub fn playback_rate() -> i64 {
    let video = MV.try_lock().ok().and_then(|m| m.as_ref().map(|mv| mv.tape().speed()));
    i64::from(video.or_else(|| local().map(|l| l.tape.speed())).unwrap_or(100))
}

/// The speed files from disk and videos play at, percent.
pub fn local_speed() -> u32 {
    LOCAL_SPEED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Plays a file from disk: lossless on the exclusive output, as streamed lossless is, anything else on the shared one.
pub fn start_file(path: &std::path::Path) -> Result<()> {
    open_song(path)
}

/// A song from `at_ms` of it, at the speed set.
fn open_song(path: &std::path::Path) -> Result<()> {
    let engine = &server()?.engine;
    let mine = new_play();
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let speed = local_speed();
    let open = || bad_apple_localmedia::open_audio(path, bad_apple_localmedia::Open::default()).map_err(|e| anyhow!(e));
    let file = open()?;
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if overtaken(mine) {
        return Ok(());
    }
    let id = format!("local-{mine}");
    // Anything still opening in the engine is older than this.
    engine.vlc_loads.begin();
    let direct = &engine.direct;
    let (length, lossless) = (file.length_ms, file.lossless);
    let format = file.track.source.format();
    let shape = Some((format.rate, format.channels));
    let (track, mut tape) = bad_apple_player::tape(file.track, speed);
    // Stretched sound is not the file's samples: no reason to take the device over.
    let played = if lossless && speed == 100 {
        direct.begin(&id, track, 0, length)
    } else {
        direct.begin_shared(&id, track, 0, length)
    };
    if let Err(e) = played {
        if !lossless {
            return Err(anyhow!("the audio device could not play it: {e}"));
        }
        // The device does not take this rate or depth by itself: through the mixer.
        let (track, again) = bad_apple_player::tape(open()?.track, speed);
        tape = again;
        direct
            .begin_shared(&id, track, 0, length)
            .map_err(|e| anyhow!("the audio device could not play it: {e}"))?;
    }
    remember_local(Local {
        session: id,
        path: path.to_owned(),
        audio: None,
        burn: None,
        tape,
        shape,
    });
    Ok(())
}

fn remember_local(l: Local) {
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&l.session);
    }
    if let Ok(mut cur) = LOCAL.lock() {
        *cur = Some(l);
    }
    set_spatial(&SPATIAL, "");
    if let Ok(mut q) = QUEUED.lock() {
        q.clear();
    }
    apply_volume();
}

/// Plays a video file from disk in the video player: its sound like a song, its picture decoded by FFmpeg.
pub fn video_file_start(path: &std::path::Path) -> Result<MvInfo> {
    let engine = &server()?.engine;
    let mine = new_play();
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let info = bad_apple_localmedia::probe::probe(path).map_err(|e| anyhow!(e))?;
    let track = bad_apple_localmedia::video_sound(path, &info, bad_apple_localmedia::Open::default()).map_err(|e| anyhow!(e))?;
    let length = info.duration_us / 1000;
    let format = track.source.format();
    let shape = Some((format.rate, format.channels));
    let picture = picture_for(path, &info, None);
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if overtaken(mine) {
        return Err(anyhow!("something else was played"));
    }
    let id = format!("local-{mine}");
    engine.vlc_loads.begin();
    let mv = bad_apple_server::mvplay::Mv::start_file(engine, id.clone(), track, length, picture, local_speed())
        .map_err(|e| anyhow!("{e}"))?;
    remember_local(Local {
        session: id.clone(),
        path: path.to_owned(),
        audio: None,
        burn: None,
        tape: mv.tape(),
        shape,
    });
    if let Some((remux, base_ms)) = bad_apple_localmedia::captions_command(path, &info) {
        mv.read_captions(remux, base_ms);
    }
    *MV.lock().map_err(|_| anyhow!("video state"))? = Some(mv);
    if overtaken(mine) {
        mv_stop();
        return Err(anyhow!("something else was played"));
    }
    Ok(MvInfo {
        session_id: id,
        duration_ms: length,
        heights: Vec::new(),
    })
}

/// How the picture of a video file is decoded, with subtitles `burn` drawn in.
fn picture_for(
    path: &std::path::Path,
    info: &bad_apple_localmedia::MediaInfo,
    burn: Option<bad_apple_localmedia::Burn>,
) -> bad_apple_server::mvplay::PictureCommand {
    let (path, info) = (path.to_owned(), info.clone());
    std::sync::Arc::new(move |start_ms: i64, hardware: bool| {
        let va = hardware
            .then(bad_apple_server::vaapi::device)
            .flatten()
            .map(|d| bad_apple_localmedia::Hardware {
                input: bad_apple_server::vaapi::input_args(d).to_vec(),
                upload: bad_apple_server::vaapi::TO_CHIP.to_owned(),
            });
        bad_apple_localmedia::picture_command(
            &path,
            &info,
            &bad_apple_localmedia::Picture {
                at_us: start_ms * 1000,
                max_height: FILE_VIDEO_HEIGHT,
                hardware: va.as_ref(),
                burn: burn.as_ref(),
            },
        )
    })
}

/// Plays files from disk and videos at `percent` of their speed (50 to 200), the playing one without stopping it.
pub fn set_local_speed(percent: u32) {
    let percent = percent.clamp(50, 200);
    LOCAL_SPEED.store(percent, std::sync::atomic::Ordering::SeqCst);
    if let Some(mv) = MV.lock().ok().as_ref().and_then(|m| m.as_ref()) {
        mv.set_speed(percent);
    } else if let Some(l) = local() {
        l.tape.set_speed(percent);
    }
}

/// Plays another sound track of the playing file, from where it is. Opens the file: not for the UI thread.
pub fn set_local_audio(index: u32) -> Result<()> {
    let l = local().ok_or_else(|| anyhow!("no file is playing"))?;
    let info = bad_apple_localmedia::probe::probe(&l.path).map_err(|e| anyhow!(e))?;
    let now = info.audio(None).ok_or_else(|| anyhow!("the file has no sound"))?;
    // The same shape as what is playing, whatever the other track is.
    let options = bad_apple_localmedia::Open {
        start_us: 0,
        stream: Some(index),
        like: Some(l.shape.unwrap_or((now.rate, now.channels))),
    };
    let video = MV.lock().map(|m| m.is_some()).unwrap_or(false);
    let track = if video {
        bad_apple_localmedia::video_sound(&l.path, &info, options).map_err(|e| anyhow!(e))?
    } else {
        bad_apple_localmedia::open_audio(&l.path, options)
            .map_err(|e| anyhow!(e))?
            .track
    };
    l.tape.set_source(track);
    if let Some(cur) = LOCAL.lock().ok().as_mut().and_then(|c| c.as_mut()) {
        cur.audio = Some(index);
    }
    Ok(())
}

/// Draws subtitles into the playing video, or none. Reads the file: not for the UI thread.
pub fn set_local_burn(burn: Option<bad_apple_localmedia::Burn>) -> Result<()> {
    let Some(l) = local().filter(|l| l.burn != burn) else {
        return Ok(());
    };
    let info = bad_apple_localmedia::probe::probe(&l.path).map_err(|e| anyhow!(e))?;
    let now = clock().map_or(0, |c| c.pos_ms);
    if let Some(mv) = MV.lock().ok().as_ref().and_then(|m| m.as_ref()) {
        mv.set_picture(picture_for(&l.path, &info, burn.clone()), now);
    }
    if let Some(cur) = LOCAL.lock().ok().as_mut().and_then(|c| c.as_mut()) {
        cur.burn = burn;
    }
    Ok(())
}

/// Subtitles the playing video can show.
#[derive(Clone, Debug)]
pub struct Subtitle {
    pub label: String,
    pub source: bad_apple_localmedia::subtitles::Source,
    /// Pictures, not text: drawn into the video, as they are.
    pub picture: bool,
    /// Text with an authored style (ASS), drawn into the video unless the user's own style is wanted.
    pub styled: bool,
}

/// The files beside the playing video, then the streams inside it; and the one to show without being asked. Reads the
/// file: not for the UI thread.
pub fn local_subtitles() -> (Vec<Subtitle>, Option<usize>) {
    use bad_apple_localmedia::subtitles::{Source, embedded, is_picture, sidecars};
    let Some(l) = local() else { return (Vec::new(), None) };
    let Ok(info) = bad_apple_localmedia::probe::probe(&l.path) else {
        return (Vec::new(), None);
    };
    let mut list: Vec<Subtitle> = sidecars(&l.path, crate::load::lang())
        .into_iter()
        .map(|p| Subtitle {
            styled: p
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ass") || e.eq_ignore_ascii_case("ssa")),
            label: p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            source: Source::File(p),
            picture: false,
        })
        .collect();
    let beside = !list.is_empty();
    let mut marked = None;
    for (n, s) in embedded(&info).enumerate() {
        if s.default {
            marked.get_or_insert(list.len());
        }
        list.push(Subtitle {
            label: track_label(n, s),
            source: Source::Stream(s.index),
            picture: is_picture(s),
            styled: matches!(s.codec.as_str(), "ass" | "ssa"),
        });
    }
    (list, if beside { Some(0) } else { marked })
}

/// The lines of text subtitles of the playing video. Runs FFmpeg: not for the UI thread.
pub fn local_cues(source: &bad_apple_localmedia::subtitles::Source) -> Result<Vec<bad_apple_localmedia::subtitles::Cue>> {
    let l = local().ok_or_else(|| anyhow!("no file is playing"))?;
    let info = bad_apple_localmedia::probe::probe(&l.path).map_err(|e| anyhow!(e))?;
    bad_apple_localmedia::subtitles::cues(&l.path, &info, source).map_err(|e| anyhow!(e))
}

/// The sound tracks of the playing file (index and label) and the one heard. Reads the file: not for the UI thread.
pub fn local_audio_tracks() -> (Vec<(u32, String)>, Option<u32>) {
    let Some(l) = local() else { return (Vec::new(), None) };
    let Ok(info) = bad_apple_localmedia::probe::probe(&l.path) else {
        return (Vec::new(), None);
    };
    let tracks = info
        .of(bad_apple_localmedia::Kind::Audio)
        .enumerate()
        .map(|(n, s)| (s.index, track_label(n, s)))
        .collect();
    (tracks, info.audio(l.audio).map(|s| s.index))
}

/// "Commentary (eng)", or "Track 2" for one that says nothing.
pub fn track_label(n: usize, s: &bad_apple_localmedia::Stream) -> String {
    let language = Some(s.language.as_str()).filter(|l| !l.is_empty() && *l != "und");
    match (s.title.as_str(), language) {
        ("", None) => format!("{} {}", crate::i18n::tr("Track"), n + 1),
        ("", Some(l)) => l.to_owned(),
        (t, None) => t.to_owned(),
        (t, Some(l)) => format!("{t} ({l})"),
    }
}

/// Starts a streamed station: live radio, a radio episode, or (with `drm` false) an outside broadcaster's. `station_hash`
/// is the id the station's page carries.
pub fn radio(station_id: &str, station_hash: &str, drm: bool, token: &str, user_token: &str) -> Result<()> {
    // Before the engine is waited for: two requests made while it starts must keep their order.
    let mine = new_play();
    ensure()?;
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let _order = PLAY_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if overtaken(mine) {
        return Ok(());
    }
    if let Ok(mut cur) = SESSION.lock() {
        *cur = format!("radio:{station_id}");
    }
    set_spatial(&SPATIAL, "");
    call(
        "POST",
        "/api/v1/radio/play",
        Some(&json!({
            "stationId": station_id,
            "stationHash": station_hash,
            "drm": drm,
            "token": token,
            "mediaUserToken": user_token,
        })),
    )?;
    apply_volume();
    Ok(())
}

// ── music videos ──

pub use bad_apple_server::mvplay::{MvFrame, MvInfo};

static MV: std::sync::Mutex<Option<bad_apple_server::mvplay::Mv>> = std::sync::Mutex::new(None);

/// Starts a music video: the sound plays like a song (clock, pause, resume, seek and volume work as for one) and the picture is
/// decoded in software (FFmpeg, found as `$ADAM_FFMPEG` or `ffmpeg`) into frames that [`mv_frame`] hands out. `max_height` is
/// the tallest picture decoded (0: 720).
pub fn mv_start(asset_id: &str, storefront: &str, token: &str, user_token: &str, max_height: i32) -> Result<MvInfo> {
    let mine = new_play(); // a song still opening must not start under the video
    ensure()?;
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    // The picture decoder is the real engine's: tests have no stand-in for it.
    #[cfg(test)]
    {
        let _ = (asset_id, storefront, token, user_token, max_height, mine);
        bail!("no video engine in tests");
    }
    #[cfg(not(test))]
    {
        let srv = server()?;
        let request = bad_apple_server::mvplay::MvRequest {
            asset_id: asset_id.to_owned(),
            storefront: storefront.to_owned(),
            token: token.to_owned(),
            media_user_token: user_token.to_owned(),
            max_height,
        };
        video_turn(
            mine,
            || bad_apple_server::mvplay::Mv::start(&srv.engine, &request).map_err(|e| anyhow!("{e}")),
            |mv| mv.stop(),
            keep_video,
        )
    }
}

/// Starts an uploaded video from its file address (see [`mv_start`] for the rest): `duration_ms` is the length the page knows.
pub fn uv_start(url: &str, duration_ms: i64, max_height: i32) -> Result<MvInfo> {
    let mine = new_play();
    ensure()?;
    mv_stop();
    let _ = call("POST", "/api/v1/vlc/pause", None);
    #[cfg(test)]
    {
        let _ = (url, duration_ms, max_height, mine);
        bail!("no video engine in tests");
    }
    #[cfg(not(test))]
    {
        let srv = server()?;
        video_turn(
            mine,
            || bad_apple_server::mvplay::Mv::start_url(&srv.engine, url, duration_ms, max_height).map_err(|e| anyhow!("{e}")),
            |mv| mv.stop(),
            keep_video,
        )
    }
}

/// The picture to show now, for the position the sound is at: poll it as often as the screen is drawn. `None` before the first
/// frame is ready or when no video is playing.
#[allow(dead_code)]
pub fn mv_frame(pos: i64) -> Option<MvFrame> {
    MV.lock().ok()?.as_ref()?.frame_at(pos)
}

/// The closed caption of `channel` that the video carries for `pos`.
pub fn mv_caption(channel: u8, pos: i64) -> Option<bad_apple_server::captions::Caption> {
    MV.lock().ok()?.as_ref()?.caption(channel, pos)
}

/// The closed caption channels the video has shown so far.
pub fn mv_caption_channels() -> Vec<u8> {
    MV.lock()
        .ok()
        .and_then(|m| m.as_ref().map(bad_apple_server::mvplay::Mv::caption_channels))
        .unwrap_or_default()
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

/// The level last asked for (percent, 0 when muted).
static VOLUME: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(100);

/// The level the next track starts at, without asking the player anything: for the level saved by the last session.
pub fn remember_volume(v: i64) {
    VOLUME.store(v, std::sync::atomic::Ordering::SeqCst);
}

pub fn set_volume(v: i64) {
    remember_volume(v);
    apply_volume();
}

/// Sends the level to the player: after a new track is loaded, so that it plays as loud as the one before it.
fn apply_volume() {
    let v = VOLUME.load(std::sync::atomic::Ordering::SeqCst);
    let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": v })));
}

/// True while a video holds its sound for the picture.
pub fn mv_waiting() -> bool {
    MV.lock().ok().and_then(|m| m.as_ref().map(bad_apple_server::mvplay::Mv::waiting)).unwrap_or(false)
}

/// The viewer's pause or play of a video; false when no video is up.
fn mv_paused(paused: bool) -> bool {
    MV.lock().ok().and_then(|m| m.as_ref().map(|mv| mv.set_paused(paused))).is_some()
}

pub fn pause() {
    if mv_paused(true) {
        return;
    }
    let _ = call("POST", "/api/v1/vlc/pause", None);
}

pub fn resume() {
    if mv_paused(false) {
        return;
    }
    let _ = call("POST", "/api/v1/vlc/resume", None);
}

pub fn stop() {
    new_play();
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
    /// The engine's `spatialAudio` for the session ("binaural-player", "binaural", "binaural-lossless", "speakers-…"); empty for stereo.
    pub spatial: String,
}

/// `spatialAudio` of the session playing, and of the one queued behind it.
static SPATIAL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static QUEUED_SPATIAL: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn set_spatial(slot: &std::sync::Mutex<String>, value: &str) {
    if let Ok(mut s) = slot.lock() {
        value.clone_into(&mut s);
    }
}

pub fn quality() -> Option<Quality> {
    let mut q = parse_quality(&call("GET", "/api/v1/audio/output", None).ok()?)?;
    q.spatial = SPATIAL.lock().map(|s| s.clone()).unwrap_or_default();
    Some(q)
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
        spatial: String::new(),
    })
}

/// Where the player is: position and length in ms, and whether it is playing.
pub struct Clock {
    pub pos_ms: i64,
    pub len_ms: i64,
    pub playing: bool,
    pub ended: bool,
    /// The stream broke: it is over, but not because it finished.
    pub failed: bool,
    /// The queued track (see [`preload`]) began: it is the one playing now.
    pub adopted: bool,
}

pub fn clock() -> Option<Clock> {
    let mut c = parse_clock(&call("GET", "/api/v1/vlc/time", None).ok()?)?;
    // The player counts what it has been given; at another speed that is not the file's time.
    let video = MV.lock().ok().and_then(|m| m.as_ref().map(|mv| mv.media_ms(c.pos_ms)));
    if let Some(at) = video.or_else(|| local().map(|l| l.tape.media_ms(c.pos_ms))) {
        c.pos_ms = at;
    }
    Some(c)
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
            let next = QUEUED_SPATIAL.lock().map(|s| s.clone()).unwrap_or_default();
            set_spatial(&SPATIAL, &next);
        }
    }
    Some(Clock {
        adopted,
        pos_ms: v["posMs"].as_i64().unwrap_or(0),
        len_ms: v["lengthMs"].as_i64().unwrap_or(0),
        playing: state == "playing" || state == "buffering" || state == "opening",
        ended: state == "ended" || state == "stopped" || state == "error",
        failed: state == "error",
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
    /// The engine's log line about the last change, shown when a failure carries no words of its own.
    pub message: String,
    /// Why the last sign-in failed, as Apple or the engine worded it, and where it can be fixed.
    pub failure: Option<(String, Option<String>)>,
}

pub fn auth() -> Option<Auth> {
    parse_auth(&call("GET", "/api/v1/drm/status", None).ok()?)
}

pub(crate) fn parse_auth(body: &str) -> Option<Auth> {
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
        message: text(&v["message"]),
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

/// The sign-in status as the engine words it, for what [`auth`] leaves out.
pub fn drm_status() -> Option<Value> {
    ensure().ok()?;
    serde_json::from_str(&call("GET", "/api/v1/drm/status", None).ok()?).ok()
}

/// A sign-in nobody started: the engine ends it without a prompt if Apple wants a code.
pub fn sign_in_unattended(email: &str, password: &str) -> Result<()> {
    ensure()?;
    let body = json!({ "email": email, "password": password, "unattended": true });
    call("POST", "/api/v1/drm/authenticate", Some(&body))?;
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

/// Whether the engine signed out.
pub fn sign_out() -> bool {
    call("POST", "/api/v1/drm/logout", None).is_ok()
}

/// A sign-out the engine could not take is left on disk (`logout-pending.backstop-<32 hex>`), where the engine
/// completes it at its next start. The rename is what makes it visible.
pub fn write_sign_out_backstop(device: bool) -> std::io::Result<()> {
    use std::hash::{BuildHasher, Hasher};
    use std::io::Write;
    let random = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    let dir = PathBuf::from(drm_base_dir());
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(format!("logout-pending.backstop-{:016x}{:016x}", random(), random()));
    let tmp = target.with_extension(format!(
        "{}.tmp",
        target.extension().unwrap_or_default().to_string_lossy()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&tmp).and_then(|mut f| {
        f.write_all(if device { b"device" } else { b"account" })?;
        f.sync_all()
    });
    written.and_then(|()| std::fs::rename(&tmp, &target)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

static RESTART: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks `main` to start the app again once the window is gone. The engine lives in this process and Apple's libraries
/// cannot be unloaded, so this is what restarting the engine takes.
pub fn request_restart() {
    RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
}

pub fn restart_requested() -> bool {
    RESTART.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(test)]
pub(crate) fn clear_restart_request() {
    RESTART.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// Whether a sign-out is waiting on disk for an engine start.
pub fn sign_out_pending() -> bool {
    std::fs::read_dir(drm_base_dir())
        .is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("logout-pending")))
}

/// Whether the session folder `config.yaml` names is one to use. The Electron app writes `<config>/adam/drm/files` there
/// in full, so a copied profile still names the folder it was copied from, and using that would write to the original.
/// A folder chosen by hand, of any other shape, is kept.
#[cfg_attr(test, allow(dead_code))]
fn own_session_dir(named: &str, config: &std::path::Path) -> bool {
    let named = std::path::Path::new(named);
    !named.ends_with("adam/drm/files") || named.starts_with(config)
}

/// Where the engine keeps the Apple session.
pub(crate) fn drm_base_dir() -> String {
    #[cfg(test)]
    {
        return std::env::temp_dir()
            .join(format!("adam-native-test-drm-{}", std::process::id()))
            .to_string_lossy()
            .into_owned();
    }
    #[cfg(not(test))]
    {
        let cfg = bad_apple_server::assemble::load_config(&bad_apple_appdir::config().join("engine-data"))
            .unwrap_or_else(|_| bad_apple_core::config::ConfigSet::defaults());
        std::env::var("ADAM_DRM_FILES")
            .ok()
            .filter(|d| !d.is_empty())
            .or_else(|| Some(cfg.drm_base_dir.clone()).filter(|d| !d.is_empty() && own_session_dir(d, &bad_apple_appdir::config())))
            .unwrap_or_else(|| bad_apple_appdir::config().join("drm/files").to_string_lossy().into_owned())
    }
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
/// Ids of the songs in the cached library that match `term`; empty when there is no cache or no engine.
pub fn library_search(term: &str) -> Vec<String> {
    let q: String = term
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect();
    let Ok(body) = call("GET", &format!("/api/v1/library/search?term={q}"), None) else { return Vec::new() };
    let v: Value = serde_json::from_str(&body).unwrap_or_default();
    v["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(str::to_owned)).collect()
}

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
    let ok = call("PUT", "/api/v1/cache/config", Some(&body)).is_ok();
    // The engine holds these in memory only: they are kept here and handed back at each start.
    if ok {
        crate::prefs::set("cache_limit_mb", limit_mb.into());
        crate::prefs::set("cache_ttl_days", ttl_days.into());
    }
    ok
}

/// The song cache's saved limit and expiry, given to a fresh engine.
fn restore_cache(e: &bad_apple_server::engine::Engine) {
    let (mb, days) = (crate::prefs::get_i64("cache_limit_mb", 0), crate::prefs::get_i64("cache_ttl_days", 0));
    if mb == 0 && days == 0 {
        return;
    }
    if let Some(s) = &e.scheduler
        && let Ok(cfg) = serde_json::from_value(json!({ "persistLimitMB": mb, "persistTTLDays": days }))
    {
        s.set_cache_config(cfg);
    }
    if let Some(dc) = &e.disk_cache {
        dc.set_config(mb, days);
    }
}

/// Signs out and forgets this device: the next sign-in comes from a new one and asks for a code.
pub fn forget_device() -> bool {
    ensure().is_ok() && call("POST", "/api/v1/drm/forget-device", None).is_ok()
}

/// The music-video cache: on or off, its capacity and what it holds (bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MvCache {
    pub enabled: bool,
    pub max_bytes: i64,
    pub used: i64,
    pub ttl_days: i64,
}

fn parse_mv_cache(text: &str) -> Option<MvCache> {
    let v: Value = serde_json::from_str(text).ok()?;
    Some(MvCache {
        enabled: v["enabled"].as_bool()?,
        max_bytes: v["maxBytes"].as_i64().unwrap_or(0),
        used: v["sizeBytes"].as_i64().unwrap_or(0),
        ttl_days: v["ttlDays"].as_i64().unwrap_or(0),
    })
}

pub fn mv_cache() -> Option<MvCache> {
    parse_mv_cache(&call("GET", "/api/v1/cache/mv", None).ok()?)
}

/// Sets how many days a cached video is kept without being replayed (0 = never drop it).
pub fn set_mv_cache_ttl(days: i64) -> bool {
    call("PUT", "/api/v1/cache/mv", Some(&json!({ "ttlDays": days }))).is_ok()
}

/// Empties the music-video cache.
pub fn clear_mv_cache() -> bool {
    call("DELETE", "/api/v1/cache/mv", None).is_ok()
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
        if s.is_empty() { "unknown".to_owned() } else { s.replace('_', " ") }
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
                device: "hw:1,0".into(),
                spatial: String::new(),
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
        let off = start_body("1", "us", "d", "u", false, (true, false));
        assert_eq!(off["capabilities"]["atmos"], json!(false));
        assert_eq!(off["capabilities"]["lossless"], json!(true));
        let on = start_body("1", "us", "d", "u", true, (true, false));
        assert_eq!(on["capabilities"]["atmos"], json!(true));
        assert_eq!((on["assetId"].as_str(), on["storefront"].as_str()), (Some("1"), Some("us")));
    }

    #[test]
    fn lossless_is_asked_for_only_when_the_setting_is_on() {
        assert_eq!(start_body("1", "us", "d", "u", false, (false, false))["capabilities"]["lossless"], json!(false));
        assert_eq!(start_body("1", "us", "d", "u", false, (true, false))["capabilities"]["lossless"], json!(true));
    }

    #[test]
    fn the_video_cache_answer_is_read() {
        let m = parse_mv_cache(r#"{"enabled":true,"maxBytes":2147483648,"sizeBytes":1048576,"quality":"1080p"}"#).unwrap();
        assert_eq!(m, MvCache { enabled: true, max_bytes: 2 << 30, used: 1 << 20, ttl_days: 0 });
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
        // These two cells are shared with the tests that use the stand-in engine: take a turn.
        let _t = fake::none();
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
        let _e = fake::none();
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
        assert!(mv_frame(0).is_none());
    }
}

#[cfg(test)]
mod fake_engine_tests {
    use super::*;

    #[test]
    fn pointing_at_songs_opens_each_once_and_keeps_four() {
        let n = std::sync::atomic::AtomicUsize::new(0);
        let _e = fake::install(move |_, _, _| {
            let n = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some((200, format!(r#"{{"sessionId":"hover-{n}"}}"#)))
        });
        for song in ["1", "1", "2", "3", "4", "5"] {
            prepare(song, "us", "d", "u").unwrap();
        }
        let seen = fake::SEEN.lock().unwrap();
        assert_eq!(seen.iter().filter(|(m, ..)| m == "POST").count(), 5, "the same song is opened once");
        let released: Vec<&str> = seen.iter().filter(|(m, ..)| m == "DELETE").map(|(_, p, _)| p.as_str()).collect();
        assert_eq!(released, ["/api/v1/playback/hover-0"]);
    }

    /// A stand-in engine that answers the routes the app uses the way the real one does.
    fn engine() -> fake::Guard {
        fake::install(|m, p, body| {
            let ok = |t: &str| Some((200, t.to_owned()));
            match (m, p.split('?').next().unwrap_or(p)) {
                ("POST", "/api/v1/playback") => ok(r#"{"sessionId":"sess-1","codec":"aac"}"#),
                ("POST", "/api/v1/vlc/load") => ok("{}"),
                ("POST", "/api/v1/vlc/pause" | "/api/v1/vlc/resume" | "/api/v1/vlc/stop" | "/api/v1/vlc/volume") => ok("{}"),
                ("POST", "/api/v1/vlc/seek") => {
                    let sid = body.and_then(|b| b["sessionId"].as_str()).unwrap_or("");
                    if sid == "sess-1" { ok("{}") } else { Some((409, "wrong session".into())) }
                }
                ("GET", "/api/v1/vlc/time") => ok(r#"{"state":"playing","posMs":4000,"lengthMs":90000,"sessionId":"sess-1"}"#),
                ("GET", "/api/v1/audio/output") => ok(r#"{"active":true,"lossless":false,"negotiated":{"rate":44100,"bits":16,"channels":2}}"#),
                ("POST", "/api/v1/radio/play") => ok("{}"),
                ("GET", "/api/v1/drm/status") => ok(r#"{"state":{"authentication":"signed_in","fairplay":"ready"},"capabilities":{"cbcs":true}}"#),
                ("POST", "/api/v1/drm/authenticate" | "/api/v1/drm/challenge" | "/api/v1/drm/authenticate/cancel" | "/api/v1/drm/logout") => ok("{}"),
                ("GET", "/api/v1/library/status") => ok(r#"{"songs":10,"albums":3,"playlists":2,"syncedAt":"now","needsSync":false}"#),
                ("POST", "/api/v1/library/token" | "/api/v1/library/ingest") => ok("{}"),
                ("GET", "/api/v1/cache/stats") => ok(r#"{"persistent":{"available":true,"sizeBytes":5,"limitBytes":10,"count":2,"ttlDays":7}}"#),
                ("DELETE", "/api/v1/cache/playback") | ("PUT", "/api/v1/cache/config" | "/api/v1/cache/mv") => ok("{}"),
                ("GET", "/api/v1/cache/mv") => ok(r#"{"enabled":true,"maxBytes":100,"sizeBytes":1}"#),
                ("GET", "/api/v1/eq/models") => ok(r#"{"models":[{"name":"HD 650","source":"oratory1990","rig":"GRAS","form":"over-ear"}]}"#),
                ("POST", "/api/v1/eq/apply") | ("DELETE", "/api/v1/eq") => ok("{}"),
                _ => None,
            }
        })
    }

    fn sent(path: &str) -> usize {
        fake::SEEN.lock().unwrap().iter().filter(|(_, p, _)| p.starts_with(path)).count()
    }

    #[test]
    fn a_new_track_keeps_the_level_that_was_set() {
        let _e = engine();
        set_volume(30);
        start("123", "us", "dev", "user").unwrap();
        radio("ra.1", "hash", true, "dev", "user").unwrap();
        set_volume(0);
        start("123", "us", "dev", "user").unwrap();
        let sent: Vec<i64> = fake::SEEN
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p, _)| p == "/api/v1/vlc/volume")
            .filter_map(|(_, _, b)| b.as_ref()?["volume"].as_i64())
            .collect();
        set_volume(100);
        assert_eq!(sent, [30, 30, 30, 0, 0], "muted stays muted");
    }

    #[test]
    fn a_song_is_opened_loaded_and_the_session_remembered() {
        let _e = engine();
        start("123", "us", "dev", "user").unwrap();
        assert_eq!(sent("/api/v1/playback"), 1);
        assert_eq!(sent("/api/v1/vlc/load"), 1);
        assert_eq!(*SESSION.lock().unwrap(), "sess-1");
        let body = fake::SEEN.lock().unwrap().iter().find(|(_, p, _)| p == "/api/v1/playback").and_then(|x| x.2.clone()).unwrap();
        assert_eq!(body["assetId"], "123");
        assert_eq!(body["mediaUserToken"], "user");
        // A seek now names the session, the engine takes it.
        assert!(seek(1000));
        let c = clock().unwrap();
        assert_eq!((c.pos_ms, c.len_ms, c.playing), (4000, 90_000, true));
        assert!(quality().is_some());
        pause();
        resume();
        set_volume(40);
        stop();
        assert!(sent("/api/v1/vlc/pause") >= 2 && sent("/api/v1/vlc/stop") == 1);
    }

    #[test]
    fn a_seek_for_another_session_is_refused() {
        let _e = engine();
        *SESSION.lock().unwrap() = "old".into();
        assert!(!seek(5));
        *SESSION.lock().unwrap() = String::new();
    }

    #[test]
    fn the_next_song_is_queued_behind_the_one_playing() {
        let _e = engine();
        let id = preload("456", "us", "dev", "user", 6000, false, play_turn()).unwrap();
        assert_eq!(id, "sess-1");
        assert_eq!(*QUEUED.lock().unwrap(), "sess-1");
        let load = fake::SEEN.lock().unwrap().iter().rev().find(|(_, p, _)| p == "/api/v1/vlc/load").and_then(|x| x.2.clone()).unwrap();
        assert_eq!((load["queueNext"].clone(), load["crossfadeMs"].clone()), (json!(true), json!(6000)));
        QUEUED.lock().unwrap().clear();
    }

    #[test]
    fn a_next_song_chosen_before_something_else_was_played_is_not_queued() {
        let _e = engine();
        let turn = play_turn();
        stop();
        let loads = sent("/api/v1/vlc/load");
        assert!(preload("456", "us", "dev", "user", 0, false, turn).is_err());
        assert_eq!(sent("/api/v1/vlc/load"), loads);
    }

    #[test]
    fn a_live_station_is_started_by_id_and_hash() {
        let _e = engine();
        radio("ra.1", "hash", true, "dev", "user").unwrap();
        assert_eq!(*SESSION.lock().unwrap(), "radio:ra.1");
        let b = fake::SEEN.lock().unwrap().iter().find(|(_, p, _)| p == "/api/v1/radio/play").and_then(|x| x.2.clone()).unwrap();
        assert_eq!((b["stationId"].as_str(), b["stationHash"].as_str()), (Some("ra.1"), Some("hash")));
        SESSION.lock().unwrap().clear();
    }

    #[test]
    fn a_video_cannot_start_without_the_real_engine() {
        let _e = engine();
        assert!(mv_start("1", "us", "d", "u", 720).is_err());
        assert!(mv_frame(0).is_none() && mv_error().is_none());
        mv_stop();
    }

    #[test]
    fn the_sign_in_and_library_and_cache_routes_answer() {
        let _e = engine();
        assert!(sign_in("a@example.test", "pw").is_ok());
        assert!(answer("123456").is_ok());
        cancel_sign_in();
        sign_out();
        let a = auth().unwrap();
        assert!(a.ready && a.state == "signed_in");
        assert_eq!(library_status().unwrap().songs, 10);
        assert!(library_ingest("d", "u", &json!({"songs": []})).is_ok());
        let c = cache_info().unwrap();
        assert_eq!((c.size, c.limit, c.count, c.ttl_days), (5, 10, 2, 7));
        assert!(clear_cache("prewarm") && set_cache(100, 7));
        assert_eq!(mv_cache().unwrap().max_bytes, 100);
        assert!(set_mv_cache(Some(false), Some(5)));
        let lines = status_lines();
        assert!(lines.contains(&("Lossless", "available".to_owned())) && lines.contains(&("FairPlay", "ready".to_owned())));
    }

    #[test]
    fn headphones_are_searched_applied_and_cleared() {
        let _e = engine();
        let found = eq_models("hd  650 & more");
        assert_eq!(found, vec![("HD 650".into(), "oratory1990".into(), "GRAS".into(), "over-ear".into())]);
        let path = fake::SEEN.lock().unwrap().iter().find(|(_, p, _)| p.starts_with("/api/v1/eq/models")).map(|x| x.1.clone()).unwrap();
        assert!(path.contains("q=hd%20%20650%20%20more"), "only letters, digits, spaces and dashes are sent: {path}");
        assert!(eq_apply("HD 650", "oratory1990", "GRAS", "over-ear", "").is_ok());
        eq_clear();
        assert_eq!(sent("/api/v1/eq"), 3);
    }

    #[test]
    fn an_engine_that_refuses_is_reported() {
        let _e = fake::install(|_, _, _| Some((500, "boom".into())));
        assert!(start("1", "us", "d", "u").is_err());
        assert!(radio("ra.1", "", true, "d", "u").is_err());
        assert!(preload("1", "us", "d", "u", 0, false, play_turn()).is_err());
        assert!(auth().is_none() && clock().is_none());
        assert!(!seek(1));
    }

    #[test]
    fn an_answer_without_a_session_id_is_an_error() {
        let _e = fake::install(|_, p, _| (p == "/api/v1/playback").then(|| (200, "{}".to_owned())).or(Some((200, "{}".into()))));
        assert!(start("1", "us", "d", "u").is_err());
        assert!(preload("1", "us", "d", "u", 0, false, play_turn()).is_err());
    }
}

/// A song or station that a later request overtook while it was opening must not load over it.
#[cfg(test)]
mod overtaken_tests {
    #[test]
    fn a_copied_profile_does_not_use_the_folder_it_was_copied_from() {
        let config = std::path::Path::new("/home/u/test/.config/adam");
        let own = |named| super::own_session_dir(named, config);
        assert!(!own("/home/u/.config/adam/drm/files"), "the original's");
        assert!(own("/home/u/test/.config/adam/drm/files"), "its own");
        assert!(own("/mnt/secure/apple-session"), "chosen by hand");
        assert!(own("/home/u/src/adam-repo/drm/files"), "a development checkout");
    }

    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn an_overtaken_start_loads_nothing() {
        let _l = crate::prefs::test_lock();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let _e = fake::install(move |_, path, _| {
            s.lock().unwrap().push(path.to_owned());
            // Something newer is asked for while the session opens, or while the old song pauses.
            if path == "/api/v1/playback" || path == "/api/v1/vlc/pause" {
                new_play();
            }
            Some((200, r#"{"sessionId":"s1"}"#.into()))
        });
        start("1", "us", "dev", "user").expect("an overtaken start is not an error");
        radio("ra.1", "hash", true, "dev", "user").expect("nor is an overtaken station");
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|p| p == "/api/v1/playback"), "{seen:?}");
        assert!(!seen.iter().any(|p| p == "/api/v1/vlc/load" || p == "/api/v1/radio/play"), "{seen:?}");
    }

    #[test]
    fn an_overtaken_video_never_keeps_the_player() {
        let _l = crate::prefs::test_lock();
        let (mut opened, mut stopped) = (0, 0);
        // Overtaken before its turn: not opened at all.
        let mine = new_play();
        new_play();
        assert!(video_turn(mine, || { opened += 1; Ok(()) }, |()| stopped += 1, Ok).is_err());
        assert_eq!((opened, stopped), (0, 0));
        // Overtaken while it opened: stopped again.
        let mine = new_play();
        assert!(video_turn(mine, || { new_play(); opened += 1; Ok(()) }, |()| stopped += 1, Ok).is_err());
        assert_eq!((opened, stopped), (1, 1));
        let mine = new_play();
        assert!(video_turn(mine, || Ok(()), |()| stopped += 1, Ok).is_ok());
        assert_eq!(stopped, 1);
        // Overtaken while it was being kept: not reported as playing.
        let mine = new_play();
        assert!(video_turn(mine, || Ok(()), |()| stopped += 1, |()| { new_play(); Ok(()) }).is_err());
    }
}

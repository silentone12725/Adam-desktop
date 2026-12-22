//! The playback side: the Go engine plays the track (ALAC through its own libvlc) and this client drives it over
//! the loopback API, exactly as the Electron player does (`POST /playback`, then `POST /vlc/load`).

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

const BASE: &str = "https://127.0.0.1:20025";

/// One request to the engine; the certificate is self-signed for the loopback, so it is not checked.
fn call(method: &str, path: &str, body: Option<&Value>) -> Result<String> {
    // Tests must never reach a real engine (they would change the volume and position of whatever is playing).
    if cfg!(test) {
        bail!("no engine in tests: {method} {path}");
    }
    let mut c = Command::new("curl");
    c.args(["-sk", "-m", "30", "-X", method, "-w", "\n%{http_code}"]);
    if let Some(b) = body {
        c.args(["-H", "Content-Type: application/json", "--data", &b.to_string()]);
    }
    c.arg(format!("{BASE}{path}"));
    let out = c.stderr(Stdio::null()).output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
    if !code.starts_with('2') {
        bail!("engine {path}: HTTP {code} {}", body.trim());
    }
    Ok(body.to_owned())
}

fn up() -> bool {
    call("GET", "/api/v1/status", None).is_ok()
}

/// The engine binary of a checkout (`electron/dist/resources/engine`), or `$ADAM_ENGINE`.
fn binary() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ADAM_ENGINE") {
        return Some(PathBuf::from(p));
    }
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    starts
        .into_iter()
        .flatten()
        .flat_map(|s| {
            s.ancestors()
                .map(|a| a.join("electron/dist/resources/engine"))
                .collect::<Vec<_>>()
        })
        .find(|p| p.is_file())
}

/// Makes sure an engine answers on the loopback port, starting the checkout's one when none does.
pub fn ensure() -> Result<()> {
    if up() {
        return Ok(());
    }
    let bin = binary().ok_or_else(|| anyhow!("no engine is running and none was found (set ADAM_ENGINE)"))?;
    let child = Command::new(&bin)
        .args(["--api", "20025"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("ADAM_EXIT_ON_STDIN_EOF", "1")
        .spawn()?;
    // The engine stops itself when its stdin closes, i.e. when this client exits.
    std::mem::forget(child);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(90) {
        if up() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("the engine did not start")
}

/// Opens `asset_id` (a catalog song id) for lossless playback and starts it.
pub fn start(asset_id: &str, storefront: &str, token: &str, user_token: &str) -> Result<()> {
    ensure()?;
    // Silence the old track while the new one opens, so the two never overlap or click at the switch.
    let _ = call("POST", "/api/v1/vlc/pause", None);
    let body = json!({
        "assetId": asset_id,
        "storefront": storefront,
        "token": token,
        "mediaUserToken": user_token,
        "capabilities": { "lossless": true, "hiRes": false, "video": false, "atmos": false },
    });
    let session: Value = serde_json::from_str(&call("POST", "/api/v1/playback", Some(&body))?)?;
    let id = session["sessionId"]
        .as_str()
        .ok_or_else(|| anyhow!("no session id"))?
        .to_owned();
    if let Ok(mut cur) = SESSION.lock() {
        cur.clone_from(&id);
    }
    call(
        "POST",
        "/api/v1/vlc/load",
        Some(&json!({ "sessionId": id, "assetId": asset_id, "startMs": 0 })),
    )?;
    // Back up to full volume once the new track is loaded (the player keeps the last level it was given).
    // The engine applies the level it last held once the media is up, so it is set again a moment later.
    for wait in [0, 800] {
        std::thread::sleep(Duration::from_millis(wait));
        let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": 100 })));
    }
    Ok(())
}

/// Plays a live broadcast station (Apple Music 1 and the like) through the engine's Widevine radio route.
pub fn radio(station_id: &str, station_hash: &str, token: &str, user_token: &str) -> Result<()> {
    ensure()?;
    let _ = call("POST", "/api/v1/vlc/pause", None);
    if let Ok(mut cur) = SESSION.lock() {
        cur.clear();
    }
    let body = json!({
        "stationId": station_id,
        "stationHash": station_hash,
        "token": token,
        "mediaUserToken": user_token,
    });
    call("POST", "/api/v1/radio/play", Some(&body))?;
    for wait in [0, 800] {
        std::thread::sleep(Duration::from_millis(wait));
        let _ = call("POST", "/api/v1/vlc/volume", Some(&json!({ "volume": 100 })));
    }
    Ok(())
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
    let _ = call("POST", "/api/v1/vlc/stop", None);
}

/// The playback session the player was last started for. The engine only lets a seek through when it names it.
static SESSION: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// True when the engine accepted the seek.
pub fn seek(pos_ms: i64) -> bool {
    let id = SESSION.lock().map(|s| s.clone()).unwrap_or_default();
    call(
        "POST",
        "/api/v1/vlc/seek",
        Some(&json!({ "posMs": pos_ms, "sessionId": id })),
    )
    .is_ok()
}

/// Where the player is: position and length in ms, and whether it is playing.
pub struct Clock {
    pub pos_ms: i64,
    pub len_ms: i64,
    pub playing: bool,
    pub ended: bool,
}

pub fn clock() -> Option<Clock> {
    let v: Value = serde_json::from_str(&call("GET", "/api/v1/vlc/time", None).ok()?).ok()?;
    let state = v["state"].as_str().unwrap_or("");
    Some(Clock {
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
    let v: Value = serde_json::from_str(&call("GET", "/api/v1/drm/status", None).ok()?).ok()?;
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

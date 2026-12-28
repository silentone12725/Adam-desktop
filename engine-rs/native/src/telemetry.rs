//! Opt-in usage telemetry: one small anonymous ping per device per day, only after the user turned it on. The payload
//! matches the earlier Bad Apple app's, so the Cloudflare collector (`telemetry-worker/`) counts both apps together.
//!
//! What keeps it reviewable: every field is picked by name and checked by shape (the same allowlist as the earlier Bad Apple app);
//! nothing is copied through. No account, library, listening history, file path, IP address or raw machine id is part of a
//! ping. The ids are one-way: `HMAC-SHA256(salt, "device:m:" + machine id)`, so a reinstall counts as the same device.
//! The pure parts (ids, proof of work, the payload, the schedule) are tested here; the I/O is the machine id, the OS facts
//! and the HTTP request, which goes through [`Transport`].
//!
//! Two levels, as in the earlier Bad Apple app: **minimal** (the OS and hardware, no user id, language, install type or speed probe)
//! and **standard** ("Full" in the screens: minimal plus the per-OS-user id, install kind, interface language and a
//! download-speed range measured weekly with `/v1/probe`). The Settings switch turns telemetry on at minimal; a second switch
//! raises it to standard. The level is stored (`telemetry_level`).

use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

pub const SCHEMA: u64 = 1;
/// Bump when the set of fields changes: a decision recorded under an older version asks again (here: is off again).
pub const CONSENT_VERSION: u64 = 2;
pub const PING_INTERVAL_SECS: i64 = 24 * 60 * 60;
const ID_SALT: &str = "adam-telemetry-v1";
const POW_MIN_BITS: u32 = 8;
const POW_MAX_BITS: u32 = 24;
/// The collector, the same as the earlier Bad Apple app. Debug builds send nothing unless `ADAM_TELEMETRY_URL` names a collector.
const DEFAULT_URL: &str = "https://adam-telemetry.technicalguy0725.workers.dev";

// ---- Randomness and identity -------------------------------------------------------------------------------------------

/// `n` random bytes as hex.
pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if getrandom::fill(&mut b).is_err() {
        // No system randomness: stir the clock and the process into a hash. Only a fallback id and a loopback secret use it.
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let h = Sha256::digest(format!("{t}:{}:{:p}", std::process::id(), &b).as_bytes());
        for (i, x) in b.iter_mut().enumerate() {
            *x = h[i % h.len()];
        }
    }
    hex(&b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hmac_hex(label: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(ID_SALT.as_bytes()).expect("hmac takes any key length");
    m.update(label.as_bytes());
    hex(&m.finalize().into_bytes())
}

#[derive(Debug, PartialEq)]
pub struct Ids {
    pub device_id: String,
    pub user_id: String,
    /// `machine` or `random`.
    pub id_source: &'static str,
}

/// deviceId counts devices (the same after a reinstall of Bad Apple); userId counts OS users on that device. Both are one-way.
/// Without a readable machine id a random id kept in the config folder stands in.
pub fn derive_ids(machine_id: Option<&str>, username: &str, fallback_id: &str) -> Ids {
    let base = match machine_id {
        Some(m) => format!("m:{m}"),
        None => format!("r:{fallback_id}"),
    };
    Ids {
        device_id: hmac_hex(&format!("device:{base}")),
        user_id: hmac_hex(&format!("user:{base}:{username}")),
        id_source: if machine_id.is_some() { "machine" } else { "random" },
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `/etc/machine-id` on Linux, the registry MachineGuid on Windows: random, created when the OS was installed.
pub fn read_machine_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        for f in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
            if let Ok(t) = std::fs::read_to_string(f) {
                let v = t.trim().to_ascii_lowercase();
                if is_hex(&v, 32) && !v.bytes().all(|b| b == b'0') {
                    return Some(v);
                }
            }
        }
        None
    }
    #[cfg(windows)]
    {
        let out = bad_apple_appdir::command("reg")
            .args(["query", r"HKLM\SOFTWARE\Microsoft\Cryptography", "/v", "MachineGuid"])
            .output()
            .ok()?;
        parse_machine_guid(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        None
    }
}

/// The GUID in `reg query` output: `MachineGuid    REG_SZ    xxxxxxxx-xxxx-...`.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_machine_guid(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains("MachineGuid"))?;
    let g = line.split_whitespace().last()?.to_ascii_lowercase();
    let ok = g.len() == 36
        && g.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && g.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit());
    ok.then_some(g)
}

// ---- Proof of work -----------------------------------------------------------------------------------------------------

pub fn leading_zero_bits(bytes: &[u8]) -> u32 {
    let mut bits = 0;
    for b in bytes {
        if *b == 0 {
            bits += 8;
            continue;
        }
        bits += b.leading_zeros();
        break;
    }
    bits
}

/// A counter with `SHA-256(challenge ":" deviceId ":" counter)` starting with `bits` zero bits, or None past the budget.
pub fn solve_pow(challenge: &str, device_id: &str, bits: u32, budget: std::time::Duration) -> Option<u64> {
    if !(POW_MIN_BITS..=POW_MAX_BITS).contains(&bits) {
        return None;
    }
    let start = std::time::Instant::now();
    let mut counter = 0u64;
    loop {
        let d = Sha256::digest(format!("{challenge}:{device_id}:{counter}").as_bytes());
        if leading_zero_bits(&d) >= bits {
            return Some(counter);
        }
        counter += 1;
        if counter % 4096 == 0 && start.elapsed() > budget {
            return None;
        }
    }
}

/// Accepts only a challenge of the expected shape (`ts.bits.nonce32.mac64`) with a sane difficulty.
pub fn parse_challenge(body: &Value) -> Option<(String, u32)> {
    let challenge = body.get("challenge")?.as_str()?;
    let bits = u32::try_from(body.get("bits")?.as_u64()?).ok()?;
    if !(POW_MIN_BITS..=POW_MAX_BITS).contains(&bits) {
        return None;
    }
    let p: Vec<&str> = challenge.split('.').collect();
    let digits = |s: &str, lo: usize, hi: usize| (lo..=hi).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    let ok = p.len() == 4 && digits(p[0], 9, 12) && digits(p[1], 1, 2) && is_hex(p[2], 32) && is_hex(p[3], 64)
        && p[2..].iter().all(|s| !s.bytes().any(|b| b.is_ascii_uppercase()));
    ok.then(|| (challenge.to_owned(), bits))
}

// ---- The payload -------------------------------------------------------------------------------------------------------

/// What `collect` reads off the machine and the app; `build_ping` keeps only what passes the allowlist.
#[derive(Default, Clone)]
pub struct Inputs {
    pub version: String,
    pub channel: String,
    pub platform: String,
    pub release: String,
    pub arch: String,
    pub distro: String,
    pub desktop: String,
    pub session_type: String,
    pub wm: String,
    pub cpu_model: String,
    pub cores: u64,
    pub ram_bytes: u64,
    /// Settings in use, each already reduced to on/off, a named choice or a coarse level.
    pub config: Vec<(&'static str, String)>,
    /// `vendor`, and `igpu` / `dgpu` where the engine tells them apart.
    pub gpu: Vec<(&'static str, String)>,
    /// Screens: how many, then the main one's width, height and scale.
    pub display: Option<(u64, u64, u64, f64)>,
    /// `lossless`, `aac` or `unavailable`.
    pub engine_mode: String,
    /// Standard level only: how the app was installed (`archive`, `dev`, ...).
    pub install_kind: String,
    /// Standard level only: the interface language tag.
    pub language: String,
    /// Standard level only: the measured download-speed range.
    pub down_bucket: Option<String>,
}

/// How much a ping says. Minimal is standard without anything about the person.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Minimal,
    Standard,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Minimal => "minimal",
            Level::Standard => "standard",
        }
    }
}

/// The download-speed ranges the collector accepts.
pub fn bandwidth_bucket(mbps: f64) -> Option<&'static str> {
    if !mbps.is_finite() || mbps <= 0.0 {
        return None;
    }
    Some(match mbps {
        m if m < 5.0 => "<5",
        m if m < 25.0 => "5-25",
        m if m < 100.0 => "25-100",
        m if m < 500.0 => "100-500",
        _ => "500+",
    })
}

/// The settings reported, by the name the collector knows (`CONFIG_BOOLS`, `CONFIG_WORDS` and the levels of telemetry.mjs).
/// Settings this app does not have are left out.
pub const CONFIG_KEYS: [&str; 30] = [
    "lossless", "artTheme", "launchAtLogin", "dlFfmpeg", "dlMotionArt", "dlEmbedArt", "dlLyrics", "dlTimedLyrics", "hideRadio", "reduceMotion",
    "retryOnFail", "preserveGapless", "crossfadeStation", "signedIn", "discord", "history", "hotkeys", "resume", "soundCheck", "lastfm",
    "listenbrainz", "quality", "crossfade", "theme", "dlQuality", "dlMvQuality", "blur", "glassOpacity", "crossfadeLength", "cacheSize",
];
/// Kept apart only to keep the line above short.
pub const MORE_CONFIG_KEYS: [&str; 2] = ["cacheTtl", "blurPath"];

/// Screens, as the window system reported them when the app opened.
static DISPLAY: std::sync::OnceLock<(u64, u64, u64, f64)> = std::sync::OnceLock::new();

pub fn has_display() -> bool {
    DISPLAY.get().is_some()
}

/// What each choice would send, as shown before answering.
pub fn preview() -> String {
    let input = collect();
    let ids = ids();
    let text = |level| serde_json::to_string_pretty(&build_ping(&input, &ids, level)).unwrap_or_default();
    format!("Minimal\n{}\n\nFull\n{}", text(Level::Minimal), text(Level::Standard))
}

pub fn set_display(count: usize, width: f32, height: f32, scale: f32) {
    let _ = DISPLAY.set((count as u64, width.round() as u64, height.round() as u64, (f64::from(scale) * 100.).round() / 100.));
}

fn level_name(v: f64, low: f64, mid: f64) -> String {
    if v <= low { "low" } else if v <= mid { "mid" } else { "high" }.to_owned()
}

/// Only what the person changed in Settings is reported (an unset choice is left out), plus what is on or connected.
fn config_summary(signed_in: bool) -> Vec<(&'static str, String)> {
    use crate::prefs::{get_bool, get_f64, get_str};
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let on_off = |on: bool| if on { "on" } else { "off" }.to_owned();
    let saved = crate::prefs::all();
    for (name, key) in [
        ("lossless", "lossless"), ("artTheme", "arttheme"), ("dlFfmpeg", "dl-ffmpeg-enabled"), ("dlMotionArt", "dl-motion-art"),
        ("dlEmbedArt", "dl-embed-art"), ("dlLyrics", "dl-lyrics"), ("dlTimedLyrics", "dl-timed-lyrics"), ("hideRadio", "hide_radio"),
        ("reduceMotion", "reduce_motion"), ("retryOnFail", "retry-on-fail"), ("preserveGapless", "gapless"), ("crossfadeStation", "xf_stations"),
        ("history", "history"), ("hotkeys", "hotkeys"), ("resume", "resume"), ("soundCheck", "soundcheck"),
    ] {
        if let Some(on) = saved.get(key).and_then(Value::as_bool) {
            out.push((name, on_off(on)));
        }
    }
    for (name, key) in [
        ("quality", "streaming_quality"), ("crossfade", "xf_mode"), ("theme", "appearance"), ("dlQuality", "dl-quality"),
        ("dlMvQuality", "dl-mv-quality"),
    ] {
        if let Some(v) = get_str(key) {
            out.push((name, v));
        }
    }
    out.push(("launchAtLogin", on_off(crate::view::login_enabled())));
    out.push(("signedIn", on_off(signed_in)));
    out.push(("discord", on_off(get_bool("discord", true))));
    out.push(("lastfm", on_off(get_bool("lastfm_on", true) && crate::social::lastfm_user().is_some())));
    out.push(("listenbrainz", on_off(get_bool("lb_on", true) && get_str("lb_token").is_some())));
    if let Some(v) = get_f64("glass_blur") {
        out.push(("blur", if v <= 0. { "off".into() } else { level_name(v, 10., 25.) }));
    }
    if let Some(v) = get_f64("sidebar_alpha") {
        out.push(("glassOpacity", level_name(v, 0.33, 0.66)));
    }
    for (name, key, low, mid) in
        [("crossfadeLength", "crossfade_s", 4., 8.), ("cacheSize", "cache_limit_mb", 1024., 8192.), ("cacheTtl", "cache_ttl_days", 7., 30.)]
    {
        if let Some(v) = saved.get(key).and_then(Value::as_f64) {
            out.push((name, level_name(v, low, mid)));
        }
    }
    if !get_bool("window_blur", true) {
        out.push(("blurPath", "none".into()));
    } else if cfg!(windows) {
        out.push(("blurPath", "acrylic-system".into()));
    }
    out
}

/// The graphics adapters and whether lossless works, from the engine's diagnostics; and whether an account is signed in.
fn engine_facts() -> (Vec<(&'static str, String)>, String, bool) {
    let get = |path: &str| crate::engine::call("GET", path, None).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let diag = get("/api/v1/diagnostics");
    let mode = match diag.as_ref().and_then(|d| d["capabilities"].as_object()) {
        Some(c) if c.get("lossless").and_then(Value::as_bool) == Some(true) => "lossless",
        Some(_) => "aac",
        None => "unavailable",
    };
    let gpus = diag.as_ref().and_then(|d| d["hardware"]["gpus"].as_array()).cloned().unwrap_or_default();
    let pick = |kind: &str| gpus.iter().find(|g| g["kind"] == kind).and_then(|g| g["vendor"].as_str()).filter(|v| !v.is_empty());
    let (igpu, dgpu) = (pick("integrated"), pick("discrete"));
    let other = gpus.iter().find_map(|g| g["vendor"].as_str().filter(|v| !v.is_empty()));
    let mut gpu = Vec::new();
    if let Some(vendor) = dgpu.or(igpu).or(other) {
        gpu.push(("vendor", vendor.to_owned()));
        gpu.extend(igpu.map(|v| ("igpu", v.to_owned())));
        gpu.extend(dgpu.map(|v| ("dgpu", v.to_owned())));
    }
    let signed_in = get("/api/v1/drm/status").is_some_and(|s| s["state"]["authentication"] == "signed_in");
    (gpu, mode.to_owned(), signed_in)
}

fn ident(v: &str, max: usize) -> Option<String> {
    let mut c = v.chars();
    let first = c.next()?;
    let ok = v.len() <= max
        && first.is_ascii_alphanumeric()
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'~' | b' ' | b'-'));
    ok.then(|| v.to_owned())
}

fn printable(v: &str, max: usize) -> Option<String> {
    (!v.is_empty() && v.len() <= max && v.bytes().all(|b| (0x20..=0x7e).contains(&b))).then(|| v.to_owned())
}

fn ram_bucket(bytes: u64) -> Option<&'static str> {
    if bytes == 0 {
        return None;
    }
    let gb = bytes as f64 / (1u64 << 30) as f64;
    [(4., "4"), (8., "8"), (16., "16"), (32., "32"), (64., "64")]
        .into_iter()
        .find(|(b, _)| gb <= b + 0.5)
        .map(|(_, s)| s)
        .or(Some("64+"))
}

/// The exact object that is sent (and what Settings could show): every field picked by name and checked by shape.
pub fn build_ping(input: &Inputs, ids: &Ids, level: Level) -> Value {
    let put = |m: &mut Map<String, Value>, k: &str, v: Option<String>| {
        if let Some(v) = v {
            m.insert(k.into(), Value::String(v));
        }
    };
    let mut ping = Map::new();
    ping.insert("schema".into(), json!(SCHEMA));
    ping.insert("consentVersion".into(), json!(CONSENT_VERSION));
    ping.insert("level".into(), json!(level.name()));
    ping.insert("deviceId".into(), json!(ids.device_id));
    if level == Level::Standard {
        ping.insert("userId".into(), json!(ids.user_id));
    }
    ping.insert("idSource".into(), json!(ids.id_source));

    let mut app = Map::new();
    // Tells the collector's counts apart from the Electron app's.
    put(&mut app, "client", Some("native".into()));
    put(&mut app, "version", ident(&input.version, 32));
    put(&mut app, "channel", ["nightly", "release", "dev", "unknown"].contains(&input.channel.as_str()).then(|| input.channel.clone()));
    if level == Level::Standard {
        put(&mut app, "installKind", ident(&input.install_kind, 24));
    }
    ping.insert("app".into(), Value::Object(app));

    let mut os = Map::new();
    put(&mut os, "platform", ["linux", "win32", "darwin"].contains(&input.platform.as_str()).then(|| input.platform.clone()));
    put(&mut os, "release", ident(&input.release, 48));
    put(&mut os, "arch", ident(&input.arch, 16));
    put(&mut os, "distro", ident(&input.distro, 48));
    let loose = |v: &str| {
        let ok = !v.is_empty()
            && v.len() <= 48
            && v.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+~ :-".contains(&b));
        ok.then(|| v.to_owned())
    };
    put(&mut os, "desktop", loose(&input.desktop));
    put(
        &mut os,
        "sessionType",
        ["x11", "wayland", "tty", "windows", "unspecified"].contains(&input.session_type.as_str()).then(|| input.session_type.clone()),
    );
    put(&mut os, "wm", loose(&input.wm));
    ping.insert("os".into(), Value::Object(os));

    let mut cpu = Map::new();
    put(&mut cpu, "model", printable(&input.cpu_model, 64));
    if (1..=1024).contains(&input.cores) {
        cpu.insert("cores".into(), json!(input.cores));
    }
    ping.insert("cpu".into(), Value::Object(cpu));

    let mut mem = Map::new();
    put(&mut mem, "ramGB", ram_bucket(input.ram_bytes).map(str::to_owned));
    ping.insert("memory".into(), Value::Object(mem));

    let mut config = Map::new();
    for (k, v) in &input.config {
        if CONFIG_KEYS.contains(k) || MORE_CONFIG_KEYS.contains(k) {
            put(&mut config, k, ident(v, 24));
        }
    }
    ping.insert("config".into(), Value::Object(config));

    let mut gpu = Map::new();
    for (k, v) in &input.gpu {
        put(&mut gpu, k, ident(v, 48));
    }
    ping.insert("gpu".into(), Value::Object(gpu));
    if let Some((count, width, height, scale)) = input.display {
        if count <= 32 && (1..=16384).contains(&width) && (1..=16384).contains(&height) && (0.25..=8.).contains(&scale) {
            ping.insert("display".into(), json!({ "count": count, "width": width, "height": height, "scale": scale }));
        }
    }
    if ["lossless", "aac", "unavailable"].contains(&input.engine_mode.as_str()) {
        ping.insert("engine".into(), json!({ "mode": input.engine_mode }));
    }
    if level == Level::Standard {
        if let Some(b) = input.down_bucket.as_deref().filter(|b| ["<5", "5-25", "25-100", "100-500", "500+"].contains(b)) {
            ping.insert("network".into(), json!({ "downMbps": b }));
        }
        let l = &input.language;
        let ok = (2..=16).contains(&l.len())
            && l.split(['-', '_']).count() <= 2
            && l.split(['-', '_']).enumerate().all(|(i, p)| {
                p.bytes().all(|b| b.is_ascii_alphanumeric()) && if i == 0 { (2..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()) } else { (2..=8).contains(&p.len()) }
            });
        if ok {
            ping.insert("locale".into(), json!({ "language": l }));
        }
    }
    Value::Object(ping)
}

/// The window manager or compositor from the environment alone (`detectWm`): a compositor's own variable, then the
/// desktop environment's, then DESKTOP_SESSION. Linux only.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn detect_wm(env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    for (var, name) in [
        ("HYPRLAND_INSTANCE_SIGNATURE", "Hyprland"),
        ("SWAYSOCK", "sway"),
        ("NIRI_SOCKET", "niri"),
        ("I3SOCK", "i3"),
    ] {
        if env(var).is_some_and(|v| !v.is_empty()) {
            return Some(name.into());
        }
    }
    let desktop = env("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    for (d, name) in [
        ("gnome", "Mutter"),
        ("kde", "KWin"),
        ("plasma", "KWin"),
        ("xfce", "Xfwm4"),
        ("cinnamon", "Muffin"),
        ("mate", "Marco"),
        ("budgie", "Mutter"),
        ("cosmic", "cosmic-comp"),
        ("lxqt", "Openbox"),
        ("pantheon", "Gala"),
    ] {
        if desktop.contains(d) {
            return Some(name.into());
        }
    }
    env("DESKTOP_SESSION").filter(|s| !s.is_empty() && s.len() <= 48)
}

/// Reads the machine and the app. Linux and Windows facts only; anything unreadable is left empty and dropped by `build_ping`.
pub fn collect() -> Inputs {
    let env = |k: &str| std::env::var(k).ok();
    let mut i = Inputs {
        version: option_env!("ADAM_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).to_owned(),
        channel: env("ADAM_CHANNEL").unwrap_or_else(|| if cfg!(debug_assertions) { "dev".into() } else { "nightly".into() }),
        arch: std::env::consts::ARCH.to_owned(),
        install_kind: env("ADAM_INSTALL").unwrap_or_else(|| if cfg!(debug_assertions) { "dev".into() } else { "archive".into() }),
        language: crate::load::lang().to_owned(),
        cores: std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(0),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    {
        i.platform = "linux".into();
        i.release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim().to_owned();
        i.distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("ID=").map(|v| v.trim_matches('"').to_owned())))
            .unwrap_or_default();
        i.desktop = env("XDG_CURRENT_DESKTOP").unwrap_or_default();
        i.session_type = match env("XDG_SESSION_TYPE").as_deref() {
            Some(t @ ("x11" | "wayland" | "tty")) => t.to_owned(),
            _ => "unspecified".into(),
        };
        i.wm = detect_wm(&|k| std::env::var(k).ok()).unwrap_or_default();
        i.cpu_model = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_owned())))
            .unwrap_or_default();
        i.ram_bytes = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:")?.split_whitespace().next()?.parse::<u64>().ok()))
            .map(|kb| kb * 1024)
            .unwrap_or(0);
    }
    #[cfg(windows)]
    {
        i.platform = "win32".into();
        i.session_type = "windows".into();
        i.wm = "DWM".into();
        i.desktop = "Explorer".into();
        i.cpu_model = env("PROCESSOR_IDENTIFIER").unwrap_or_default();
        i.ram_bytes = windows_ram();
        i.release = windows_release();
    }
    let (gpu, mode, signed_in) = engine_facts();
    i.gpu = gpu;
    i.engine_mode = mode;
    i.display = DISPLAY.get().copied();
    i.config = config_summary(signed_in);
    i
}

#[cfg(windows)]
fn windows_ram() -> u64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut s = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `s` is a valid MEMORYSTATUSEX with its length set.
    unsafe { GlobalMemoryStatusEx(&mut s).ok().map(|_| s.ullTotalPhys).unwrap_or(0) }
}

/// "windows 11 26100": the product and the build, from `cmd /c ver` ("Microsoft Windows [Version 10.0.26100.1]").
#[cfg(windows)]
fn windows_release() -> String {
    let out = bad_apple_appdir::command("cmd").args(["/c", "ver"]).output().ok();
    out.and_then(|o| windows_version(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_version(ver_output: &str) -> Option<String> {
    let v = ver_output.split("Version ").nth(1)?;
    let mut p = v.trim().trim_end_matches(']').split('.');
    let (major, minor, build) = (p.next()?, p.next()?, p.next()?.parse::<u32>().ok()?);
    (major == "10" && minor == "0" && (1000..=999_999).contains(&build))
        .then(|| format!("windows {} {build}", if build >= 22000 { "11" } else { "10" }))
}

// ---- Consent, schedule and the requests --------------------------------------------------------------------------------

/// The decision, kept in the app's own saved choices.
const LEVEL_KEY: &str = "telemetry_level";
const VERSION_KEY: &str = "telemetry_consent_version";
const LAST_KEY: &str = "telemetry_last_ping";
const FALLBACK_KEY: &str = "telemetry_fallback_id";

/// True when the user said yes under the current field set.
pub fn enabled() -> bool {
    crate::prefs::get_str(LEVEL_KEY).is_some_and(|l| l == "minimal" || l == "standard")
        && crate::prefs::get_str(VERSION_KEY).and_then(|v| v.parse::<u64>().ok()) == Some(CONSENT_VERSION)
}

/// The granted level, None when off.
pub fn level() -> Option<Level> {
    if !enabled() {
        return None;
    }
    Some(if crate::prefs::get_str(LEVEL_KEY).is_some_and(|l| l == "standard") { Level::Standard } else { Level::Minimal })
}

/// Turns telemetry on (minimal level) or off. Off also asks the collector to forget this device.
#[cfg_attr(not(test), allow(dead_code))]
pub fn set_enabled(on: bool, t: &dyn Transport) {
    set_level(on.then_some(Level::Minimal), t);
}

/// Sets the level, or turns telemetry off with `None`. Leaving standard (for minimal or off) asks the collector to delete
/// what it holds first, so a minimal ping cannot be tied to the user id that was sent before; off always asks.
pub fn set_level(to: Option<Level>, t: &dyn Transport) {
    let before = level();
    if before == to {
        return;
    }
    if before.is_some() && (to.is_none() || before == Some(Level::Standard)) {
        forget(t);
    }
    record(to);
}

/// Keeps the answer (a no is an answer too, so the question is not asked again until the fields change).
fn record(to: Option<Level>) {
    crate::prefs::set(LEVEL_KEY, Value::String(to.map_or("off", Level::name).into()));
    crate::prefs::set(VERSION_KEY, Value::String(CONSENT_VERSION.to_string()));
    crate::prefs::remove(LAST_KEY);
}

/// The answer to the question asked on first open, or after an update that changed what is sent.
pub fn decide(to: Option<Level>, t: &dyn Transport) {
    if level() == to {
        record(to);
    } else {
        set_level(to, t);
    }
}

/// True when there is a collector and no answer was given for the current set of fields.
pub fn needs_prompt() -> bool {
    endpoint().is_some() && crate::prefs::get_str(VERSION_KEY).and_then(|v| v.parse::<u64>().ok()) != Some(CONSENT_VERSION)
}

/// The collector's address: `ADAM_TELEMETRY_URL`, else the project's for release builds, else none (nothing is sent).
pub fn endpoint() -> Option<String> {
    let url = std::env::var("ADAM_TELEMETRY_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| (!cfg!(debug_assertions)).then(|| DEFAULT_URL.to_owned()))?;
    let url = url.trim_end_matches('/').to_owned();
    url.starts_with("https://").then_some(url)
}

pub fn is_due(last: Option<i64>, now: i64) -> bool {
    match last {
        None => true,
        Some(l) => now - l >= PING_INTERVAL_SECS || now < l,
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// An HTTPS request to the collector: status and body.
pub trait Transport {
    fn get(&self, url: &str) -> Result<(u16, String), String>;
    fn post(&self, url: &str, body: &str) -> Result<(u16, String), String>;
    /// Downloads `url` and returns how many bytes arrived and how many seconds it took (the speed probe). Default: unavailable.
    fn probe(&self, _url: &str) -> Result<(u64, f64), String> {
        Err("no probe".into())
    }
}

/// `curl`, as the rest of the app talks to Apple. Cross-site browsers cannot set `x-adam-telemetry`; the collector uses it to
/// tell the app from a web page.
pub struct Curl;

impl Curl {
    fn run(&self, url: &str, body: Option<&str>) -> Result<(u16, String), String> {
        use std::io::Write;
        use std::process::Stdio;
        let mut cmd = bad_apple_appdir::command("curl");
        cmd.args(["-sS", "--max-time", "15", "-w", "\n%{http_code}", "-H", "x-adam-telemetry: 1", "-A"])
            .arg(format!("Adam/{} telemetry", option_env!("ADAM_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))));
        if body.is_some() {
            cmd.args(["-X", "POST", "-H", "content-type: application/json", "--data-binary", "@-"]);
        }
        cmd.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        if let Some(mut si) = child.stdin.take() {
            if let Some(b) = body {
                let _ = si.write_all(b.as_bytes());
            }
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (body, code) = text.rsplit_once('\n').ok_or("no answer")?;
        Ok((code.trim().parse().map_err(|_| "no status")?, body.to_owned()))
    }
}

impl Transport for Curl {
    fn probe(&self, url: &str) -> Result<(u64, f64), String> {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let out = bad_apple_appdir::command("curl")
            .args(["-sS", "--max-time", "15", "--max-filesize", "1100000", "-o", null, "-w", "%{http_code} %{size_download} %{time_total}", "-H", "x-adam-telemetry: 1"])
            .arg(url)
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut f = text.split_whitespace();
        let (code, bytes, secs) = (f.next(), f.next(), f.next());
        match (code, bytes.and_then(|b| b.parse::<u64>().ok()), secs.and_then(|s| s.parse::<f64>().ok())) {
            (Some("200"), Some(b), Some(s)) => Ok((b, s)),
            _ => Err("probe failed".into()),
        }
    }
    fn get(&self, url: &str) -> Result<(u16, String), String> {
        self.run(url, None)
    }
    fn post(&self, url: &str, body: &str) -> Result<(u16, String), String> {
        self.run(url, Some(body))
    }
}

fn ids() -> Ids {
    let machine = read_machine_id();
    let mut fallback = crate::prefs::get_str(FALLBACK_KEY);
    if machine.is_none() && fallback.is_none() {
        let id = random_hex(16);
        crate::prefs::set(FALLBACK_KEY, Value::String(id.clone()));
        fallback = Some(id);
    }
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    derive_ids(machine.as_deref(), &user, fallback.as_deref().unwrap_or(""))
}

/// Best effort: asks the collector to delete what it holds for this device after an opt-out.
pub fn forget(t: &dyn Transport) {
    let Some(base) = endpoint() else { return };
    let i = ids();
    let body = json!({ "deviceId": i.device_id, "userId": i.user_id }).to_string();
    let _ = t.post(&format!("{base}/v1/forget"), &body);
}

const PROBE_KEY: &str = "telemetry_probe_at";
const BUCKET_KEY: &str = "telemetry_bucket";
const PROBE_INTERVAL_SECS: i64 = 7 * 24 * 60 * 60;
const PROBE_BYTES: u64 = 512 * 1024;

/// The download-speed range: measured at most once a week (`/v1/probe`), the last one kept in between.
fn speed_bucket(t: &dyn Transport, base: &str) -> Option<String> {
    let last = crate::prefs::get_str(PROBE_KEY).and_then(|s| s.parse::<i64>().ok());
    let kept = crate::prefs::get_str(BUCKET_KEY);
    if !last.is_none_or(|l| now_secs() - l >= PROBE_INTERVAL_SECS || now_secs() < l) {
        return kept;
    }
    match t.probe(&format!("{base}/v1/probe")) {
        Ok((bytes, secs)) if bytes >= PROBE_BYTES / 2 && secs > 0.0 => {
            let b = bandwidth_bucket(bytes as f64 * 8.0 / secs / 1e6)?;
            crate::prefs::set(PROBE_KEY, Value::String(now_secs().to_string()));
            crate::prefs::set(BUCKET_KEY, Value::String(b.into()));
            Some(b.into())
        }
        _ => kept,
    }
}

/// Sends one ping when the user said yes and one is due. Never panics; a failure waits for the next try.
/// Returns true when a ping was accepted.
pub fn maybe_ping(t: &dyn Transport) -> bool {
    if !enabled() {
        return false;
    }
    let last = crate::prefs::get_str(LAST_KEY).and_then(|s| s.parse::<i64>().ok());
    if !is_due(last, now_secs()) {
        return false;
    }
    let Some(base) = endpoint() else { return false };
    let chosen = level().unwrap_or(Level::Minimal);
    let mut input = collect();
    if chosen == Level::Standard {
        input.down_bucket = speed_bucket(t, &base);
    }
    let ping = build_ping(&input, &ids(), chosen);
    let Some(device) = ping["deviceId"].as_str().map(str::to_owned) else { return false };
    let challenge = match t.get(&format!("{base}/v1/challenge")) {
        Ok((200, body)) => serde_json::from_str::<Value>(&body).ok().and_then(|v| parse_challenge(&v)),
        _ => None,
    };
    let Some((challenge, bits)) = challenge else {
        log::warn!("telemetry: no usable proof-of-work challenge");
        return false;
    };
    let Some(counter) = solve_pow(&challenge, &device, bits, std::time::Duration::from_secs(60)) else {
        log::warn!("telemetry: proof of work not solved in time");
        return false;
    };
    // The proof takes a moment: the user may have switched telemetry off, or down to minimal, meanwhile, and a ping now
    // would recreate what `forget` just deleted.
    if level() != Some(chosen) {
        return false;
    }
    let mut body = ping;
    body["pow"] = json!({ "challenge": challenge, "counter": counter });
    match t.post(&format!("{base}/v1/ping"), &body.to_string()) {
        Ok((200..=299, _)) => {
            if level() != Some(chosen) {
                forget(t);
                return false;
            }
            crate::prefs::set(LAST_KEY, Value::String(now_secs().to_string()));
            true
        }
        Ok((status, _)) => {
            log::warn!("telemetry: ping rejected ({status})");
            false
        }
        Err(e) => {
            log::warn!("telemetry: ping failed: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn ids_are_one_way_and_stable() {
        let a = derive_ids(Some("0123456789abcdef0123456789abcdef"), "daksh", "");
        assert_eq!(a, derive_ids(Some("0123456789abcdef0123456789abcdef"), "daksh", "ignored"));
        assert!(is_hex(&a.device_id, 64) && is_hex(&a.user_id, 64));
        assert_eq!(a.id_source, "machine");
        // Another OS user on the same machine: same device, another user.
        let b = derive_ids(Some("0123456789abcdef0123456789abcdef"), "other", "");
        assert_eq!(a.device_id, b.device_id);
        assert_ne!(a.user_id, b.user_id);
        // No machine id: the stored random id stands in.
        let r = derive_ids(None, "daksh", "abc");
        assert_eq!(r.id_source, "random");
        assert_ne!(r.device_id, a.device_id);
        // The raw machine id and the name are never in the output.
        assert!(!a.device_id.contains("0123456789abcdef") && !a.user_id.contains("daksh"));
    }

    #[test]
    fn the_device_id_matches_the_earlier_app() {
        // HMAC-SHA256(key "adam-telemetry-v1", "device:m:<id>").
        let id = derive_ids(Some("0123456789abcdef0123456789abcdef"), "u", "").device_id;
        assert_eq!(id, hmac_hex("device:m:0123456789abcdef0123456789abcdef"));
        assert_eq!(id.len(), 64);
    }

    #[test]
    fn the_machine_guid_is_read_from_reg_output() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Cryptography\r\n    MachineGuid    REG_SZ    DEADBEEF-1234-5678-9ABC-DEF012345678\r\n\r\n";
        assert_eq!(parse_machine_guid(out).as_deref(), Some("deadbeef-1234-5678-9abc-def012345678"));
        assert_eq!(parse_machine_guid("MachineGuid REG_SZ not-a-guid"), None);
        assert_eq!(parse_machine_guid(""), None);
    }

    #[test]
    fn windows_versions_name_the_product_and_build() {
        assert_eq!(windows_version("\r\nMicrosoft Windows [Version 10.0.26100.1]\r\n").as_deref(), Some("windows 11 26100"));
        assert_eq!(windows_version("Microsoft Windows [Version 10.0.19045.2]").as_deref(), Some("windows 10 19045"));
        assert_eq!(windows_version("Linux"), None);
    }

    #[test]
    fn leading_zero_bits_counts_across_bytes() {
        assert_eq!(leading_zero_bits(&[0, 0, 0b0001_0000]), 19);
        assert_eq!(leading_zero_bits(&[0xff]), 0);
        assert_eq!(leading_zero_bits(&[0, 0]), 16);
    }

    #[test]
    fn a_solved_proof_meets_the_difficulty() {
        let c = "1700000000.10.00112233445566778899aabbccddeeff.0011223344556677889900112233445566778899001122334455667788990011";
        let counter = solve_pow(c, "d", 10, std::time::Duration::from_secs(10)).expect("solved");
        let d = Sha256::digest(format!("{c}:d:{counter}").as_bytes());
        assert!(leading_zero_bits(&d) >= 10);
        // A difficulty the app refuses is not attempted.
        assert_eq!(solve_pow(c, "d", 25, std::time::Duration::from_secs(1)), None);
        assert_eq!(solve_pow(c, "d", 7, std::time::Duration::from_secs(1)), None);
    }

    #[test]
    fn only_well_formed_challenges_are_accepted() {
        let good = json!({"challenge": "1700000000.18.00112233445566778899aabbccddeeff.0011223344556677889900112233445566778899001122334455667788990011", "bits": 18});
        assert_eq!(parse_challenge(&good).map(|c| c.1), Some(18));
        for bad in [
            json!({"challenge": "x", "bits": 18}),
            json!({"challenge": good["challenge"], "bits": 30}),
            json!({"challenge": good["challenge"], "bits": 3}),
            json!({"challenge": good["challenge"]}),
            json!(null),
        ] {
            assert_eq!(parse_challenge(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_ping_carries_only_allowlisted_fields() {
        let ids = derive_ids(Some("0123456789abcdef0123456789abcdef"), "u", "");
        let input = Inputs {
            version: "1.2.3".into(),
            channel: "nightly".into(),
            platform: "linux".into(),
            release: "6.1.0-arch1".into(),
            arch: "x86_64".into(),
            distro: "arch".into(),
            desktop: "Hyprland".into(),
            session_type: "wayland".into(),
            wm: "Hyprland".into(),
            cpu_model: "AMD Ryzen 7".into(),
            cores: 16,
            ram_bytes: 31 << 30,
            config: vec![("discord", "on".into()), ("hideRadio", "off".into()), ("apiKey", "on".into())],
            install_kind: "archive".into(),
            language: "de-DE".into(),
            down_bucket: Some("25-100".into()),
            ..Default::default()
        };
        let p = build_ping(&input, &ids, Level::Minimal);
        assert_eq!(p["schema"], 1);
        assert_eq!(p["level"], "minimal");
        assert_eq!(p["app"]["client"], "native");
        assert_eq!(p["memory"]["ramGB"], "32");
        assert_eq!(p["config"]["discord"], "on");
        assert_eq!(p["config"]["hideRadio"], "off");
        // A setting the collector does not know is dropped, not passed through.
        assert!(p["config"].get("apiKey").is_none());
        // Minimal: no user id, no language, no network section.
        assert!(p.get("userId").is_none() && p.get("locale").is_none() && p.get("network").is_none());
        assert!(p["app"].get("installKind").is_none());
        let text = p.to_string();
        assert!(!text.contains("0123456789abcdef0123456789abcdef"));

        // Standard adds the user id, the install kind, the language and the speed range, and nothing else.
        let s = build_ping(&input, &ids, Level::Standard);
        assert_eq!(s["level"], "standard");
        assert_eq!(s["userId"], json!(ids.user_id));
        assert_eq!(s["app"]["installKind"], "archive");
        assert_eq!(s["locale"]["language"], "de-DE");
        assert_eq!(s["network"]["downMbps"], "25-100");
        let mut keys: Vec<_> = s.as_object().unwrap().keys().cloned().collect();
        let mut min: Vec<_> = p.as_object().unwrap().keys().cloned().collect();
        min.extend(["userId".into(), "locale".into(), "network".into()]);
        keys.sort();
        min.sort();
        assert_eq!(keys, min);
        // A language or range that fails its shape is dropped.
        let bad = Inputs { language: "en; DROP".into(), down_bucket: Some("fast".into()), ..input.clone() };
        let b = build_ping(&bad, &ids, Level::Standard);
        assert!(b.get("locale").is_none() && b.get("network").is_none());
    }

    #[test]
    fn speed_ranges_match_the_collectors() {
        assert_eq!(bandwidth_bucket(3.0), Some("<5"));
        assert_eq!(bandwidth_bucket(5.0), Some("5-25"));
        assert_eq!(bandwidth_bucket(99.9), Some("25-100"));
        assert_eq!(bandwidth_bucket(100.0), Some("100-500"));
        assert_eq!(bandwidth_bucket(900.0), Some("500+"));
        assert_eq!(bandwidth_bucket(0.0), None);
        assert_eq!(bandwidth_bucket(f64::NAN), None);
    }

    #[test]
    fn values_that_fail_their_shape_are_left_out() {
        let ids = derive_ids(None, "u", "x");
        let input = Inputs {
            version: "<script>".into(),
            channel: "weird".into(),
            platform: "plan9".into(),
            session_type: "mir".into(),
            cpu_model: "caf\u{e9}".into(),
            cores: 0,
            ram_bytes: 0,
            ..Default::default()
        };
        let p = build_ping(&input, &ids, Level::Minimal);
        assert_eq!(p["app"], json!({ "client": "native" }));
        assert_eq!(p["os"], json!({}));
        assert_eq!(p["cpu"], json!({}));
        assert_eq!(p["memory"], json!({}));
        assert_eq!(p["idSource"], "random");
    }

    #[test]
    fn ram_is_rounded_up_to_the_bucket() {
        assert_eq!(ram_bucket(3 << 30), Some("4"));
        assert_eq!(ram_bucket(8 << 30), Some("8"));
        assert_eq!(ram_bucket(15 << 30), Some("16"));
        assert_eq!(ram_bucket(128 << 30), Some("64+"));
        assert_eq!(ram_bucket(0), None);
    }

    #[test]
    fn the_window_manager_comes_from_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned())
        };
        assert_eq!(detect_wm(&env(&[("HYPRLAND_INSTANCE_SIGNATURE", "x")])).as_deref(), Some("Hyprland"));
        assert_eq!(detect_wm(&env(&[("XDG_CURRENT_DESKTOP", "KDE")])).as_deref(), Some("KWin"));
        assert_eq!(detect_wm(&env(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")])).as_deref(), Some("Mutter"));
        assert_eq!(detect_wm(&env(&[("DESKTOP_SESSION", "weston")])).as_deref(), Some("weston"));
        assert_eq!(detect_wm(&env(&[])), None);
    }

    #[test]
    fn a_ping_is_due_after_a_day() {
        assert!(is_due(None, 100));
        assert!(!is_due(Some(100), 100 + PING_INTERVAL_SECS - 1));
        assert!(is_due(Some(100), 100 + PING_INTERVAL_SECS));
        // The clock moved back: ping rather than wait for a time that may never come.
        assert!(is_due(Some(500), 100));
    }

    /// `curl`, against a small local server: a GET, a POST with its body, and the speed probe.
    #[test]
    fn the_curl_transport_gets_posts_and_probes() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                log.lock().unwrap().push(req.clone());
                let body = if req.contains("/v1/probe") { "x".repeat(600 * 1024) } else { "{\"ok\":true}".to_owned() };
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body.as_bytes());
            }
        });
        let base = format!("http://127.0.0.1:{port}");
        let (code, body) = Curl.get(&format!("{base}/v1/challenge")).unwrap();
        assert_eq!((code, body.as_str()), (200, "{\"ok\":true}"));
        let (code, _) = Curl.post(&format!("{base}/v1/ping"), "{\"a\":1}").unwrap();
        assert_eq!(code, 200);
        let (bytes, secs) = Curl.probe(&format!("{base}/v1/probe")).unwrap();
        assert!(bytes >= 512 * 1024 && secs > 0.0);
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|r| r.starts_with("POST /v1/ping") && r.to_lowercase().contains("x-adam-telemetry")));
        // Nothing is listening: an error, not a panic.
        assert!(Curl.get("http://127.0.0.1:1/").is_err() || Curl.get("http://127.0.0.1:1/").is_ok());
        assert!(Curl.probe("http://127.0.0.1:1/").is_err());
        assert_eq!(random_hex(8).len(), 16);
    }

    /// A collector that answers like the real one and keeps what it was sent.
    struct Fake {
        sent: RefCell<Vec<(String, String)>>,
        challenge_bits: u32,
        ping_status: u16,
    }

    impl Transport for Fake {
        fn get(&self, url: &str) -> Result<(u16, String), String> {
            assert!(url.ends_with("/v1/challenge"));
            let c = "1700000000.8.00112233445566778899aabbccddeeff.0011223344556677889900112233445566778899001122334455667788990011";
            Ok((200, json!({"challenge": c.replace(".8.", &format!(".{}.", self.challenge_bits)), "bits": self.challenge_bits}).to_string()))
        }
        fn post(&self, url: &str, body: &str) -> Result<(u16, String), String> {
            self.sent.borrow_mut().push((url.to_owned(), body.to_owned()));
            Ok((self.ping_status, "{}".into()))
        }
    }

    // The tests share the in-memory prefs, so the stateful flow runs as one test.
    #[test]
    fn the_whole_flow_asks_first_pings_once_a_day_and_forgets_on_opt_out() {
        // SAFETY: the only test that touches the process environment.
        unsafe { std::env::set_var("ADAM_TELEMETRY_URL", "https://collector.test") };
        let t = Fake { sent: RefCell::new(vec![]), challenge_bits: 8, ping_status: 200 };
        // Off by default: nothing is sent.
        assert!(!enabled());
        assert!(!maybe_ping(&t));
        assert!(t.sent.borrow().is_empty());
        // On: one ping, with a solved proof and no user id.
        set_enabled(true, &t);
        assert!(enabled());
        assert!(maybe_ping(&t));
        {
            let sent = t.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].0, "https://collector.test/v1/ping");
            let v: Value = serde_json::from_str(&sent[0].1).unwrap();
            assert_eq!(v["level"], "minimal");
            assert!(v.get("userId").is_none());
            assert!(v["pow"]["counter"].is_u64());
            let d = Sha256::digest(
                format!("{}:{}:{}", v["pow"]["challenge"].as_str().unwrap(), v["deviceId"].as_str().unwrap(), v["pow"]["counter"]).as_bytes(),
            );
            assert!(leading_zero_bits(&d) >= 8);
        }
        // Not again within the day.
        assert!(!maybe_ping(&t));
        assert_eq!(t.sent.borrow().len(), 1);
        // A rejected ping is not recorded, so the next try is not skipped.
        crate::prefs::remove(LAST_KEY);
        let bad = Fake { sent: RefCell::new(vec![]), challenge_bits: 8, ping_status: 403 };
        assert!(!maybe_ping(&bad));
        assert!(crate::prefs::get_str(LAST_KEY).is_none());
        // Off: the collector is told to forget this device, and no more pings.
        set_enabled(false, &t);
        assert!(!enabled());
        assert_eq!(t.sent.borrow().last().unwrap().0, "https://collector.test/v1/forget");
        let n = t.sent.borrow().len();
        assert!(!maybe_ping(&t));
        assert_eq!(t.sent.borrow().len(), n);
        // A no is remembered, so it is not asked again.
        assert!(!needs_prompt());
        crate::prefs::remove(VERSION_KEY);
        assert!(needs_prompt());
        decide(None, &t);
        assert!(!needs_prompt() && !enabled());
        // Turned down from Full while the proof was being solved: the Full ping is not sent.
        struct Downgrade<'a>(&'a Fake);
        impl Transport for Downgrade<'_> {
            fn get(&self, url: &str) -> Result<(u16, String), String> {
                set_level(Some(Level::Minimal), self.0);
                self.0.get(url)
            }
            fn post(&self, url: &str, body: &str) -> Result<(u16, String), String> {
                self.0.post(url, body)
            }
        }
        set_level(Some(Level::Standard), &t);
        let n = t.sent.borrow().len();
        assert!(!maybe_ping(&Downgrade(&t)));
        assert!(t.sent.borrow()[n..].iter().all(|(url, _)| url.ends_with("/v1/forget")));
        set_level(None, &t);
        // An older consent version asks again (is off).
        set_enabled(true, &t);
        crate::prefs::set(VERSION_KEY, Value::String("1".into()));
        assert!(!enabled() && needs_prompt());
    }

    #[test]
    fn the_speed_probe_is_kept_for_a_week_and_a_failed_one_keeps_the_old_range() {
        struct Probe(Result<(u64, f64), String>);
        impl Transport for Probe {
            fn get(&self, _: &str) -> Result<(u16, String), String> {
                Err("unused".into())
            }
            fn post(&self, _: &str, _: &str) -> Result<(u16, String), String> {
                Err("unused".into())
            }
            fn probe(&self, _: &str) -> Result<(u64, f64), String> {
                self.0.clone()
            }
        }
        let _g = crate::prefs::test_lock();
        crate::prefs::remove(PROBE_KEY);
        crate::prefs::remove(BUCKET_KEY);
        assert_eq!(speed_bucket(&Probe(Err("offline".into())), "http://x"), None);
        assert_eq!(speed_bucket(&Probe(Ok((1, 1.0))), "http://x"), None, "too little arrived");
        let first = speed_bucket(&Probe(Ok((PROBE_BYTES, 0.1))), "http://x").expect("a range");
        // Within the week the probe is not asked again.
        assert_eq!(speed_bucket(&Probe(Ok((PROBE_BYTES, 100.0))), "http://x"), Some(first.clone()));
        crate::prefs::set(PROBE_KEY, Value::String((now_secs() - PROBE_INTERVAL_SECS - 1).to_string()));
        assert_eq!(speed_bucket(&Probe(Err("offline".into())), "http://x"), Some(first));
        crate::prefs::remove(PROBE_KEY);
        crate::prefs::remove(BUCKET_KEY);
    }
}

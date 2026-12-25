//! What the player tells the outside world: Discord Rich Presence (framed JSON over the `discord-ipc-N` socket) and
//! scrobbles to Last.fm (signed requests) and ListenBrainz (a user token), as the earlier Bad Apple app did. Nothing here
//! runs under test.
//!
//! The Last.fm application key and secret are the ones the earlier Bad Apple app embeds: a desktop client embeds both, and each
//! listener authorises separately, so the secret grants no access to anyone's account.

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream as Conn;
#[cfg(windows)]
use pipe::Conn;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

const DISCORD_CLIENT_ID: &str = "1545304879441121320";
const LASTFM_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
const LASTFM_KEY: &str = "de5f164dcf024dc00e0aab05ba464d17";
const LASTFM_SECRET: &str = "c03db782a5d29db42da06edcbf76d89a";
const LB_ROOT: &str = "https://api.listenbrainz.org";

/// Where Last.fm and ListenBrainz are asked (a test points both at its local server).
fn lastfm_root() -> String {
    #[cfg(test)]
    if let Some(b) = crate::load::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return format!("{b}/2.0/");
    }
    LASTFM_ROOT.to_owned()
}

fn lb_root() -> String {
    #[cfg(test)]
    if let Some(b) = crate::load::TEST_BASE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return format!("{b}/lb");
    }
    LB_ROOT.to_owned()
}

/// The song being played, as the services want it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub name: String,
    pub artist: String,
    pub album: String,
    pub duration_s: i64,
    pub art_url: Option<String>,
    pub url: Option<String>,
}

// ── Discord ─────────────────────────────────────────────────────────────────────────────────────────────────────

enum Cmd {
    Set(Value),
    Clear,
}

/// Discord's IPC on Windows is a named pipe, `\\.\pipe\discord-ipc-N`. A pipe has no read timeout, and a read waiting on
/// another thread would hold back every write on the same handle, so it is asked how much has arrived and only that is
/// read.
#[cfg(windows)]
mod pipe {
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::time::Duration;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Pipes::PeekNamedPipe;

    pub struct Conn(std::fs::File);

    impl Conn {
        pub fn connect(path: &str) -> std::io::Result<Conn> {
            Ok(Conn(std::fs::OpenOptions::new().read(true).write(true).open(path)?))
        }

        pub fn set_read_timeout(&mut self, _: Option<Duration>) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Read for Conn {
        /// `TimedOut` when nothing has arrived; `Ok(0)` when Discord has closed the pipe.
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut waiting = 0u32;
            // SAFETY: the handle is this file's, open for as long as `self`; `waiting` outlives the call.
            let peek = unsafe { PeekNamedPipe(HANDLE(self.0.as_raw_handle()), None, 0, None, Some(&mut waiting), None) };
            if peek.is_err() {
                return Ok(0);
            }
            if waiting == 0 {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            let n = buf.len().min(waiting as usize);
            self.0.read(&mut buf[..n])
        }
    }

    impl Write for Conn {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
}

fn dial(path: &str) -> std::io::Result<Conn> {
    Conn::connect(path)
}

#[cfg(windows)]
fn socket_paths() -> Vec<String> {
    (0..10).map(|i| format!(r"\\.\pipe\discord-ipc-{i}")).collect()
}

#[cfg(unix)]
fn socket_paths() -> Vec<String> {
    let mut bases: Vec<String> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .filter(|v| !v.is_empty())
        .collect();
    bases.push("/tmp".into());
    let mut out = Vec::new();
    for b in &bases {
        for sub in [
            "",
            "snap.discord/",
            "app/com.discordapp.Discord/",
            "app/com.discordapp.DiscordCanary/",
        ] {
            for i in 0..10 {
                out.push(format!("{}/{sub}discord-ipc-{i}", b.trim_end_matches('/')));
            }
        }
    }
    out
}

fn frame(op: i32, payload: &Value) -> Vec<u8> {
    let body = payload.to_string().into_bytes();
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(body.len() as i32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Reads whole frames off `buf`, returning each payload.
fn frames(buf: &mut Vec<u8>) -> Vec<Value> {
    let mut out = Vec::new();
    while buf.len() >= 8 {
        let len = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
        if !(0..=(1 << 24)).contains(&len) {
            buf.clear();
            break;
        }
        let len = len as usize;
        if buf.len() < 8 + len {
            break;
        }
        if let Ok(v) = serde_json::from_slice::<Value>(&buf[8..8 + len]) {
            out.push(v);
        }
        buf.drain(..8 + len);
    }
    out
}

fn connect() -> Option<Conn> {
    for p in socket_paths() {
        if let Ok(mut s) = dial(&p) {
            s.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
            s.write_all(&frame(0, &json!({ "v": 1, "client_id": DISCORD_CLIENT_ID })))
                .ok()?;
            return Some(s);
        }
    }
    None
}

fn activity_cmd(activity: Option<&Value>) -> Value {
    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())),
    })
}

/// The worker: keeps one connection to Discord, reconnecting every few seconds while something is waiting to be shown.
fn discord_worker(rx: std::sync::mpsc::Receiver<Cmd>) {
    let mut sock: Option<Conn> = None;
    let mut ready = false;
    let mut buf: Vec<u8> = Vec::new();
    let mut pending: Option<Value> = None;
    let mut last_try = std::time::Instant::now() - Duration::from_secs(10);
    loop {
        // Nothing to show and nobody connected: sleep until told something. Once the hello is done, the socket only needs
        // an occasional look.
        let next = if sock.is_none() && pending.is_none() {
            rx.recv().map_err(|_| std::sync::mpsc::RecvTimeoutError::Disconnected)
        } else {
            rx.recv_timeout(Duration::from_millis(if ready { 1000 } else { 200 }))
        };
        match next {
            Ok(Cmd::Set(a)) => {
                pending = Some(a.clone());
                if let (Some(s), true) = (sock.as_mut(), ready) {
                    if s.write_all(&frame(1, &activity_cmd(Some(&a)))).is_err() {
                        sock = None;
                        ready = false;
                    }
                }
            }
            Ok(Cmd::Clear) => {
                pending = None;
                if let (Some(s), true) = (sock.as_mut(), ready) {
                    let _ = s.write_all(&frame(1, &activity_cmd(None)));
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        if sock.is_none() && pending.is_some() && last_try.elapsed() > Duration::from_secs(5) {
            last_try = std::time::Instant::now();
            sock = connect();
            ready = false;
            buf.clear();
        }
        if let Some(s) = sock.as_mut() {
            let mut chunk = [0u8; 4096];
            match s.read(&mut chunk) {
                Ok(0) => {
                    sock = None;
                    ready = false;
                }
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    for m in frames(&mut buf) {
                        if m["evt"] == "READY" {
                            ready = true;
                            if let Some(a) = &pending {
                                let _ = s.write_all(&frame(1, &activity_cmd(Some(a))));
                            }
                        }
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(_) => {
                    sock = None;
                    ready = false;
                }
            }
        }
    }
}

fn discord_tx() -> Option<&'static Mutex<Sender<Cmd>>> {
    static TX: OnceLock<Option<Mutex<Sender<Cmd>>>> = OnceLock::new();
    TX.get_or_init(|| {
        if cfg!(test) {
            return None;
        }
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("discord".into())
            .spawn(move || discord_worker(rx))
            .ok()?;
        Some(Mutex::new(tx))
    })
    .as_ref()
}

/// The activity Discord shows for `t`: "Listening to …", with the cover, the time bar while playing, and a button.
pub fn activity(t: &Track, playing: bool, pos_ms: i64, now_unix: i64) -> Value {
    let cut = |s: &str| s.chars().take(128).collect::<String>();
    let mut a = json!({ "type": 2, "details": cut(&t.name) });
    if !t.artist.is_empty() {
        a["state"] = json!(cut(&t.artist));
    }
    if let Some(art) = &t.art_url {
        a["assets"] = json!({
            "large_image": art,
            "large_text": cut(&t.album),
            "small_image": if playing { "play" } else { "pause" },
            "small_text": if playing { "Playing" } else { "Paused" },
        });
    }
    if playing {
        let start = now_unix - pos_ms / 1000;
        a["timestamps"] = if t.duration_s > 0 {
            json!({ "start": start, "end": start + t.duration_s })
        } else {
            json!({ "start": start })
        };
    }
    if let Some(u) = t.url.as_deref().filter(|u| u.starts_with("https://music.apple.com/")) {
        a["buttons"] = json!([{ "label": "Open in Apple Music", "url": u }]);
    }
    a
}

pub fn discord_set(t: &Track, playing: bool, pos_ms: i64) {
    if let Some(tx) = discord_tx() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(Cmd::Set(activity(t, playing, pos_ms, now)));
        }
    }
}

pub fn discord_clear() {
    if let Some(tx) = discord_tx() {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(Cmd::Clear);
        }
    }
}

// ── MD5 (Last.fm signs its calls with it) ───────────────────────────────────────────────────────────────────────

pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14,
        20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6,
        10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u64) * 8).to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f2 = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f2.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    [a0, b0, c0, d0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ── Last.fm ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// `md5(sorted key+value pairs + secret)`, over the params without `format` and `callback`.
pub fn lastfm_sign(params: &[(&str, String)]) -> String {
    let mut p: Vec<&(&str, String)> = params
        .iter()
        .filter(|(k, _)| *k != "format" && *k != "callback")
        .collect();
    p.sort_by(|a, b| a.0.cmp(b.0));
    let mut s = String::new();
    for (k, v) in p {
        s += k;
        s += v;
    }
    s += LASTFM_SECRET;
    md5_hex(s.as_bytes())
}

fn lastfm_call(mut params: Vec<(&str, String)>, post: bool) -> Option<Value> {
    params.push(("api_key", LASTFM_KEY.to_owned()));
    let sig = lastfm_sign(&params);
    params.push(("api_sig", sig));
    params.push(("format", "json".to_owned()));
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-s", "-m", "15"]);
    if post {
        c.args(["-X", "POST"]);
    } else {
        c.arg("-G");
    }
    c.arg(lastfm_root());
    // The parameters carry the session key, so none of them go on the command line.
    let fields: Vec<(&str, String)> = params.iter().map(|(k, v)| ("data-urlencode", format!("{k}={v}"))).collect();
    let out = crate::load::curl_private(&mut c, &fields).ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

static PENDING_TOKEN: Mutex<Option<String>> = Mutex::new(None);

pub fn lastfm_user() -> Option<String> {
    crate::prefs::get_str("lastfm_user").filter(|_| crate::prefs::get_str("lastfm_sk").is_some())
}

/// Starts the authorisation: asks for a token and opens Last.fm's page for it in the browser.
pub fn lastfm_begin() -> Result<(), String> {
    let r = lastfm_call(vec![("method", "auth.getToken".into())], false).ok_or_else(|| crate::i18n::tr("Last.fm did not answer"))?;
    let token = r["token"]
        .as_str()
        .ok_or_else(|| r["message"].as_str().map_or_else(|| crate::i18n::tr("no token"), str::to_owned))?
        .to_owned();
    let url = format!("https://www.last.fm/api/auth/?api_key={LASTFM_KEY}&token={token}");
    *PENDING_TOKEN.lock().map_err(|e| e.to_string())? = Some(token);
    // (A test does not open a browser.)
    if cfg!(test) {
        return Ok(());
    }
    std::process::Command::new("xdg-open")
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn lastfm_pending() -> bool {
    PENDING_TOKEN.lock().is_ok_and(|t| t.is_some())
}

/// Completes it once the listener approved in the browser; returns the user name.
pub fn lastfm_finish() -> Result<String, String> {
    let token = PENDING_TOKEN
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or_else(|| crate::i18n::tr("start the connection first"))?;
    let r = lastfm_call(vec![("method", "auth.getSession".into()), ("token", token)], false)
        .ok_or_else(|| crate::i18n::tr("Last.fm did not answer"))?;
    let key = r["session"]["key"]
        .as_str()
        .ok_or_else(|| r["message"].as_str().map_or_else(|| crate::i18n::tr("not approved yet"), str::to_owned))?;
    let name = r["session"]["name"].as_str().unwrap_or("").to_owned();
    crate::prefs::set("lastfm_sk", Value::String(key.to_owned()));
    crate::prefs::set("lastfm_user", Value::String(name.clone()));
    *PENDING_TOKEN.lock().map_err(|e| e.to_string())? = None;
    Ok(name)
}

pub fn lastfm_disconnect() {
    crate::prefs::remove("lastfm_sk");
    crate::prefs::remove("lastfm_user");
}

fn lastfm_track_params(t: &Track, method: &str, sk: String) -> Vec<(&'static str, String)> {
    let mut p = vec![
        ("method", method.to_owned()),
        ("artist", t.artist.clone()),
        ("track", t.name.clone()),
        ("sk", sk),
    ];
    if !t.album.is_empty() {
        p.push(("album", t.album.clone()));
    }
    if t.duration_s > 0 {
        p.push(("duration", t.duration_s.to_string()));
    }
    p
}

// ── ListenBrainz ────────────────────────────────────────────────────────────────────────────────────────────────

fn lb_post(token: &str, body: &Value) {
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-s", "-m", "15", "-X", "POST", "-H", "Content-Type: application/json", "--data"])
        .arg(body.to_string())
        .arg(format!("{}/1/submit-listens", lb_root()));
    let _ = crate::load::curl_private(&mut c, &[("header", format!("Authorization: Token {token}"))]);
}

fn lb_meta(t: &Track) -> Value {
    let mut m = json!({ "artist_name": t.artist, "track_name": t.name });
    if !t.album.is_empty() {
        m["release_name"] = json!(t.album);
    }
    m
}

/// Checks a user token and keeps it; returns the user name.
pub fn lb_connect(token: &str) -> Result<String, String> {
    let token = token.trim();
    if token.is_empty() || token.len() > 256 || token.chars().any(char::is_whitespace) {
        return Err(crate::i18n::tr("that is not a token"));
    }
    let mut c = bad_apple_appdir::command("curl");
    c.args(["-s", "-m", "15"]).arg(format!("{}/1/validate-token", lb_root()));
    let out = crate::load::curl_private(&mut c, &[("header", format!("Authorization: Token {token}"))])
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| crate::i18n::tr("ListenBrainz did not answer"))?;
    if v["valid"].as_bool() != Some(true) {
        return Err(crate::i18n::tr("ListenBrainz does not know that token"));
    }
    let name = v["user_name"].as_str().unwrap_or("").to_owned();
    crate::prefs::set("lb_token", Value::String(token.to_owned()));
    crate::prefs::set("lb_user", Value::String(name.clone()));
    Ok(name)
}

pub fn lb_disconnect() {
    crate::prefs::remove("lb_token");
    crate::prefs::remove("lb_user");
}

pub fn lb_user() -> Option<String> {
    crate::prefs::get_str("lb_token").map(|_| crate::prefs::get_str("lb_user").unwrap_or_default())
}

// ── What the player reports ─────────────────────────────────────────────────────────────────────────────────────

fn background(f: impl FnOnce() + Send + 'static) {
    // A test runs the work at once, so it can look at what was sent.
    if cfg!(test) {
        f();
    } else {
        std::thread::spawn(f);
    }
}

/// A song started: tell the services that are connected and switched on.
pub fn now_playing(t: &Track) {
    let t = t.clone();
    background(move || {
        if crate::prefs::get_bool("lastfm_on", true) {
            if let Some(sk) = crate::prefs::get_str("lastfm_sk") {
                lastfm_call(lastfm_track_params(&t, "track.updateNowPlaying", sk), true);
            }
        }
        if crate::prefs::get_bool("lb_on", true) {
            if let Some(tok) = crate::prefs::get_str("lb_token") {
                lb_post(
                    &tok,
                    &json!({ "listen_type": "playing_now", "payload": [{ "track_metadata": lb_meta(&t) }] }),
                );
            }
        }
    });
}

/// A song was played far enough to count (`started_unix` is when it began).
pub fn scrobble(t: &Track, started_unix: i64) {
    let t = t.clone();
    background(move || {
        if crate::prefs::get_bool("lastfm_on", true) {
            if let Some(sk) = crate::prefs::get_str("lastfm_sk") {
                let mut p = lastfm_track_params(&t, "track.scrobble", sk);
                p.push(("timestamp", started_unix.to_string()));
                lastfm_call(p, true);
            }
        }
        if crate::prefs::get_bool("lb_on", true) {
            if let Some(tok) = crate::prefs::get_str("lb_token") {
                lb_post(
                    &tok,
                    &json!({ "listen_type": "single", "payload": [{ "listened_at": started_unix, "track_metadata": lb_meta(&t) }] }),
                );
            }
        }
    });
}

/// A track counts as played after half of it, or four minutes, and only if it is longer than 30 seconds.
pub fn counts_as_played(duration_s: i64, played_ms: i64) -> bool {
    duration_s >= 30 && played_ms >= (duration_s * 500).min(240_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known_answers() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"The quick brown fox jumps over the lazy dog"),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
    }

    #[test]
    fn lastfm_signature_sorts_and_skips_format() {
        let p = [
            ("method", "auth.getToken".to_owned()),
            ("api_key", "k".to_owned()),
            ("format", "json".to_owned()),
        ];
        let want = md5_hex(format!("api_keykmethodauth.getToken{LASTFM_SECRET}").as_bytes());
        assert_eq!(lastfm_sign(&p), want);
    }

    #[test]
    fn frames_round_trip_and_wait_for_the_rest() {
        let f = frame(1, &json!({ "evt": "READY" }));
        let mut buf = f[..f.len() - 3].to_vec();
        assert!(frames(&mut buf).is_empty());
        buf.extend_from_slice(&f[f.len() - 3..]);
        let got = frames(&mut buf);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["evt"], "READY");
        assert!(buf.is_empty());
    }

    #[test]
    fn a_frame_with_an_absurd_length_is_dropped_rather_than_waited_for() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&1i32.to_le_bytes());
        buf.extend_from_slice(&(1i32 << 30).to_le_bytes());
        buf.extend_from_slice(b"junk");
        assert!(frames(&mut buf).is_empty());
        assert!(buf.is_empty(), "the stream is resynchronised by clearing it");
        // a negative length too
        let mut neg = [0i32.to_le_bytes(), (-1i32).to_le_bytes()].concat();
        assert!(frames(&mut neg).is_empty() && neg.is_empty());
    }

    #[test]
    fn two_frames_in_one_read_come_out_in_order_and_a_bad_body_is_skipped() {
        let mut buf = frame(1, &json!({ "evt": "READY" }));
        let mut bad = Vec::new();
        bad.extend_from_slice(&1i32.to_le_bytes());
        bad.extend_from_slice(&3i32.to_le_bytes());
        bad.extend_from_slice(b"{{{");
        buf.extend(bad);
        buf.extend(frame(1, &json!({ "evt": "ERROR" })));
        let got = frames(&mut buf);
        assert_eq!(got.iter().map(|v| v["evt"].as_str().unwrap()).collect::<Vec<_>>(), ["READY", "ERROR"]);
    }

    #[test]
    fn every_candidate_endpoint_is_a_numbered_discord_ipc_name() {
        let p = socket_paths();
        assert!(p.iter().any(|x| x.ends_with("discord-ipc-0")));
        assert!(p.iter().all(|x| x.contains("discord-ipc-")));
        #[cfg(windows)]
        assert!(p.iter().all(|x| x.starts_with(r"\\.\pipe\")));
    }

    #[test]
    fn the_activity_lists_the_song_and_runs_a_clock_only_while_playing() {
        let t = Track {
            name: "Khat".into(),
            artist: "Navjot Ahuja".into(),
            duration_s: 200,
            url: Some("https://music.apple.com/in/album/x/1".into()),
            ..Track::default()
        };
        let a = activity(&t, true, 30_000, 1_000_000);
        assert_eq!(a["type"], 2);
        assert_eq!(a["details"], "Khat");
        assert_eq!(a["timestamps"]["start"], 999_970);
        assert_eq!(a["timestamps"]["end"], 1_000_170);
        assert_eq!(a["buttons"][0]["label"], "Open in Apple Music");
        assert!(activity(&t, false, 0, 1)["timestamps"].is_null());
    }

    #[test]
    fn a_song_counts_after_half_or_four_minutes() {
        assert!(!counts_as_played(200, 99_000));
        assert!(counts_as_played(200, 100_000));
        assert!(!counts_as_played(20, 20_000));
        assert!(counts_as_played(1200, 240_000));
        assert!(!counts_as_played(1200, 239_000));
    }
}

#[cfg(test)]
mod network {
    use super::*;

    /// Last.fm accepts the signed call: proves the key, the secret and the signing together (no account involved).
    #[test]
    #[ignore = "asks Last.fm"]
    fn lastfm_hands_out_a_token_for_a_signed_call() {
        let r = lastfm_call(vec![("method", "auth.getToken".into())], false).expect("Last.fm answered");
        assert!(r["token"].as_str().is_some_and(|t| t.len() >= 16), "no token: {r}");
    }

    /// ListenBrainz rejects a bad token cleanly.
    #[test]
    #[ignore = "asks ListenBrainz"]
    fn listenbrainz_rejects_a_bad_token() {
        assert!(lb_connect("not-a-real-token-0000").is_err());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod discord_wire {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    fn read_frame(s: &mut UnixStream) -> (i32, Value) {
        let mut h = [0u8; 8];
        s.read_exact(&mut h).unwrap();
        let op = i32::from_le_bytes([h[0], h[1], h[2], h[3]]);
        let len = i32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        let mut body = vec![0u8; len];
        s.read_exact(&mut body).unwrap();
        (op, serde_json::from_slice(&body).unwrap())
    }

    /// Against a stand-in for Discord's socket: handshake with our client id, then READY, then the activity arrives;
    /// a clear sends a null activity.
    #[test]
    fn the_worker_speaks_discords_protocol() {
        let _g = crate::prefs::test_lock(); // others read XDG_RUNTIME_DIR under this lock
        let dir = std::env::temp_dir().join(format!("adam-discord-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: only this test reads XDG_RUNTIME_DIR in this binary.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
        let listener = UnixListener::bind(dir.join("discord-ipc-0")).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || discord_worker(rx));
        let t = Track {
            name: "Khat".into(),
            artist: "Navjot Ahuja".into(),
            duration_s: 200,
            ..Track::default()
        };
        tx.send(Cmd::Set(activity(&t, true, 0, 1000))).unwrap();
        let (mut conn, _) = listener.accept().unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let (op, hello) = read_frame(&mut conn);
        assert_eq!((op, hello["client_id"].as_str()), (0, Some(DISCORD_CLIENT_ID)));
        conn.write_all(&frame(1, &json!({ "cmd": "DISPATCH", "evt": "READY", "data": {} })))
            .unwrap();
        let (op, set) = read_frame(&mut conn);
        assert_eq!(op, 1);
        assert_eq!(set["cmd"], "SET_ACTIVITY");
        assert_eq!(set["args"]["activity"]["details"], "Khat");
        assert_eq!(set["args"]["activity"]["state"], "Navjot Ahuja");
        tx.send(Cmd::Clear).unwrap();
        let (_, clear) = read_frame(&mut conn);
        assert!(clear["args"]["activity"].is_null());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use crate::load::nettest::{json, start};

    fn track() -> Track {
        Track { name: "Song".into(), artist: "Ann".into(), album: "Alb".into(), duration_s: 200, art_url: None, url: None }
    }

    #[test]
    fn lastfm_connects_in_two_steps_and_forgets() {
        let _l = crate::prefs::test_lock();
        let n = start(false, |_, p| {
            if p.contains("auth.getToken") {
                json(r#"{"token":"tok123456789012345"}"#)
            } else if p.contains("auth.getSession") {
                json(r#"{"session":{"key":"sk-1","name":"daksh"}}"#)
            } else {
                json(r#"{}"#)
            }
        });
        assert!(!lastfm_pending() && lastfm_finish().is_err(), "finishing needs a start");
        lastfm_begin().unwrap();
        assert!(lastfm_pending());
        assert_eq!(lastfm_finish().unwrap(), "daksh");
        assert!(!lastfm_pending());
        assert_eq!(lastfm_user().as_deref(), Some("daksh"));
        // Played songs are reported to it.
        now_playing(&track());
        scrobble(&track(), 1_700_000_000);
        let seen = n.seen.lock().unwrap().clone();
        assert!(seen.iter().filter(|(m, _)| m == "POST").count() >= 2, "{seen:?}");
        lastfm_disconnect();
        assert!(lastfm_user().is_none());
    }

    #[test]
    fn lastfm_errors_are_passed_on() {
        let _l = crate::prefs::test_lock();
        let _n = start(false, |_, p| {
            if p.contains("auth.getToken") {
                json(r#"{"message":"bad key"}"#)
            } else {
                (200, b"not json".to_vec())
            }
        });
        assert_eq!(lastfm_begin().unwrap_err(), "bad key");
        *PENDING_TOKEN.lock().unwrap() = Some("t".into());
        assert_eq!(lastfm_finish().unwrap_err(), "Last.fm did not answer");
        *PENDING_TOKEN.lock().unwrap() = None;
    }

    #[test]
    fn listenbrainz_checks_the_token_and_gets_listens() {
        let _l = crate::prefs::test_lock();
        let n = start(false, |_, p| {
            if p.contains("validate-token") {
                json(r#"{"valid":true,"user_name":"daksh"}"#)
            } else {
                json("{}")
            }
        });
        assert!(lb_connect("  ").is_err() && lb_connect("a b").is_err() && lb_connect(&"x".repeat(300)).is_err());
        assert_eq!(lb_connect(" good-token ").unwrap(), "daksh");
        assert_eq!(lb_user().as_deref(), Some("daksh"));
        let mut t = track();
        t.album.clear();
        now_playing(&t);
        scrobble(&t, 5);
        assert!(n.seen.lock().unwrap().iter().filter(|(_, p)| p.contains("submit-listens")).count() >= 2);
        crate::prefs::set("lb_on", Value::Bool(false));
        now_playing(&t);
        crate::prefs::remove("lb_on");
        lb_disconnect();
        assert!(lb_user().is_none());
        drop(n);
        let _bad = start(false, |_, p| if p.contains("validate") { json(r#"{"valid":false}"#) } else { (200, b"x".to_vec()) });
        assert!(lb_connect("nope").is_err());
        let _worse = ();
    }

    #[test]
    fn the_track_params_list_what_is_known() {
        let p = lastfm_track_params(&track(), "m", "sk".into());
        assert!(p.iter().any(|(k, v)| *k == "album" && v == "Alb") && p.iter().any(|(k, _)| *k == "duration"));
        let mut t = track();
        t.album.clear();
        t.duration_s = 0;
        let p = lastfm_track_params(&t, "m", "sk".into());
        assert_eq!(p.len(), 4);
        assert_eq!(lb_meta(&t), json!({"artist_name": "Ann", "track_name": "Song"}));
    }
}

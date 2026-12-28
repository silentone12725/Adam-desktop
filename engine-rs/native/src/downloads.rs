//! Downloads: the settings, the requests to the engine's export queue, the retry rules, the checks on a finished file and
//! the playlist and animated-artwork extras. The engine (`bad-apple-export`) does the real work (fetch, decrypt, tag, move);
//! this module is what the Downloads panel and the Downloads settings stand on, with no UI in it so every rule is tested.
//!
//! The choices live in the same preference names as the earlier Bad Apple app (`dl-quality`, `dl-filename-track`, ...), and the
//! request a download sends is the same one.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Track filename templates the Settings row steps through: template, label (the earlier app's presets).
pub const TRACK_PRESETS: [(&str, &str); 3] = [
    ("{track_number:02d} - {title}", "Track# - Title"),
    ("{title}", "Title only"),
    ("{artist} - {title}", "Artist - Title"),
];
/// Album folder templates.
pub const ALBUM_PRESETS: [(&str, &str); 3] = [
    ("{album_artist}/{year} - {album}", "Artist/Year - Album"),
    ("{album_artist}/{album}", "Artist/Album"),
    ("{album}", "Album only"),
];
/// Quality: preference value, label.
pub const QUALITIES: [(&str, &str); 3] = [
    ("high-quality", "High Quality (AAC 256 kbps)"),
    ("lossless", "Lossless (ALAC up to 24-bit / 48 kHz)"),
    ("hi-res-lossless", "Hi-Res Lossless (ALAC up to 24-bit / 192 kHz)"),
];
/// Music video resolution: preference value, label, the height asked of the engine (0 is the best there is).
pub const MV_RES: [(&str, &str, i32); 5] = [
    ("best", "Best Available", 0),
    ("4k", "4K (2160p)", 2160),
    ("1080p", "1080p", 1080),
    ("720p", "720p", 720),
    ("480p", "480p", 480),
];
/// The cover sizes (square, in pixels) a download may ask for.
pub const ART_RANGE: std::ops::RangeInclusive<i64> = 100..=10_000;
/// Seconds before a failed download is tried again.
pub const RETRY_SECS: [i64; 4] = [15, 30, 60, 300];
/// A download that fails again and again stops after this many automatic tries.
pub const MAX_AUTO_RETRIES: u32 = 3;

// ───────────────────────────── settings ─────────────────────────────

/// Everything the Downloads settings decide, read from the saved preferences with the earlier app's defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub quality: String,
    pub track_tpl: String,
    pub album_tpl: String,
    pub convert: bool,
    pub embed_art: bool,
    pub art_size: i64,
    pub motion_art: bool,
    pub mv_res: String,
    pub embed_lyrics: bool,
    pub timed_lyrics: bool,
    pub retry: bool,
    pub retry_secs: i64,
    pub playlist_m3u8: bool,
    pub dir: PathBuf,
}

fn pref_int(key: &str, default: i64) -> i64 {
    crate::prefs::get_str(key)
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(default)
}

/// Where downloads go until the user picks a folder: `Music/Bad Apple` in the home folder (the engine only writes under the
/// home folder, unless the export roots say otherwise).
pub fn default_dir() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Music").join("Adam")
}

impl Settings {
    pub fn load() -> Settings {
        Settings {
            quality: crate::prefs::get_str("dl-quality")
                .filter(|q| QUALITIES.iter().any(|(v, _)| v == q))
                .unwrap_or_else(|| "lossless".into()),
            track_tpl: crate::prefs::get_str("dl-filename-track").unwrap_or_else(|| TRACK_PRESETS[0].0.into()),
            album_tpl: crate::prefs::get_str("dl-dirname-album").unwrap_or_else(|| ALBUM_PRESETS[0].0.into()),
            convert: crate::prefs::get_bool("dl-ffmpeg-enabled", false),
            embed_art: crate::prefs::get_bool("dl-embed-art", true),
            art_size: Some(pref_int("dl-artwork-size", 1200))
                .filter(|s| ART_RANGE.contains(s))
                .unwrap_or(1200),
            motion_art: crate::prefs::get_bool("dl-motion-art", false),
            mv_res: crate::prefs::get_str("dl-mv-quality")
                .filter(|q| MV_RES.iter().any(|(v, _, _)| v == q))
                .unwrap_or_else(|| "best".into()),
            embed_lyrics: crate::prefs::get_bool("dl-lyrics", true),
            timed_lyrics: crate::prefs::get_bool("dl-timed-lyrics", true),
            retry: crate::prefs::get_bool("retry-on-fail", true),
            retry_secs: Some(pref_int("retry-timeout", 30))
                .filter(|s| RETRY_SECS.contains(s))
                .unwrap_or(30),
            playlist_m3u8: crate::prefs::get_str("dl-playlist-meta").as_deref() != Some("none"),
            dir: crate::prefs::get_str("download-dir")
                .map(PathBuf::from)
                .unwrap_or_else(default_dir),
        }
    }

    /// What to ask the engine for: lossless only when the account can decrypt it right now and the global Lossless
    /// switch is on, hi-res only for the hi-res choice. The engine decides again from its own DRM state, so a wrong
    /// guess costs a lower quality, never a failed download.
    pub fn capabilities(&self, lossless_ready: bool, global_lossless: bool) -> (bool, bool) {
        let lossless = lossless_ready && global_lossless && self.quality != "high-quality";
        (lossless, lossless && self.quality == "hi-res-lossless")
    }

    pub fn mv_height(&self) -> i32 {
        MV_RES.iter().find(|(v, _, _)| *v == self.mv_res).map_or(0, |(_, _, h)| *h)
    }

    /// The path template under the download folder: album folder, then track file.
    pub fn template(&self) -> String {
        if self.album_tpl.is_empty() {
            return self.track_tpl.clone();
        }
        format!("{}/{}", self.album_tpl, self.track_tpl)
    }
}

/// Where the preset after (or before) `current` is, wrapping nowhere: the last one stays last.
pub fn step_index(len: usize, current: usize, up: bool) -> usize {
    if up { (current + 1).min(len - 1) } else { current.saturating_sub(1) }
}

// ───────────────────────────── jobs ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Queued,
    Resolving,
    Downloading,
    Tagging,
    Moving,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn parse(s: &str) -> Phase {
        match s {
            "resolving" => Phase::Resolving,
            "downloading" => Phase::Downloading,
            "tagging" => Phase::Tagging,
            "moving" => Phase::Moving,
            "done" => Phase::Done,
            "failed" => Phase::Failed,
            "cancelled" => Phase::Cancelled,
            _ => Phase::Queued,
        }
    }

    /// The pill's text, as the earlier panel worded it.
    pub fn label(self) -> &'static str {
        match self {
            Phase::Queued => "Queued",
            Phase::Resolving => "Resolving…",
            Phase::Downloading => "Downloading",
            Phase::Tagging => "Tagging…",
            Phase::Moving => "Saving…",
            Phase::Done => "Done",
            Phase::Failed => "Failed",
            Phase::Cancelled => "Cancelled",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Phase::Done | Phase::Failed | Phase::Cancelled)
    }
}

/// One job of the engine's export queue.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub asset_id: String,
    pub phase: Phase,
    pub percent: i64,
    pub queue_pos: i64,
    pub title: String,
    pub artist: String,
    pub artwork: String,
    pub bytes_done: i64,
    pub bytes_total: i64,
    pub output: String,
    /// Where the engine took the bytes from; empty when it wrote nothing (a file of that name was there already).
    pub source: String,
    pub error: String,
}

impl Job {
    fn from_json(v: &Value) -> Option<Job> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let n = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0);
        Some(Job {
            id: v.get("jobId")?.as_str()?.to_owned(),
            asset_id: s("assetId"),
            phase: Phase::parse(v.get("phase").and_then(Value::as_str).unwrap_or("queued")),
            percent: n("percent"),
            queue_pos: n("queuePos"),
            title: s("title"),
            artist: s("artistName"),
            artwork: s("artworkUrl"),
            bytes_done: n("bytesDone"),
            bytes_total: n("bytesTotal"),
            output: s("output"),
            source: s("source"),
            error: s("error"),
        })
    }
}

pub fn parse_jobs(text: &str) -> Vec<Job> {
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut jobs: Vec<Job> = a.iter().filter_map(Job::from_json).collect();
    jobs.sort_by_key(|j| j.queue_pos);
    jobs
}

/// Bytes the way the earlier panel wrote them.
pub fn fmt_bytes(n: i64) -> String {
    match n {
        n if n <= 0 => String::new(),
        n if n < 1024 => format!("{n} B"),
        n if n < 1 << 20 => format!("{:.1} KB", n as f64 / 1024.),
        n if n < 1 << 30 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n => format!("{:.2} GB", n as f64 / (1u64 << 30) as f64),
    }
}

/// The size column: "done / total" while downloading, else the bytes so far.
pub fn size_text(j: &Job) -> String {
    if j.phase == Phase::Downloading && j.bytes_total > 0 && j.bytes_done > 0 {
        format!("{} / {}", fmt_bytes(j.bytes_done), fmt_bytes(j.bytes_total))
    } else {
        fmt_bytes(j.bytes_done)
    }
}

/// The picture of a job at `px` pixels, from Apple's template (`{w}x{h}` or `{w}` and `{h}`).
pub fn art_at(template: &str, px: i64) -> String {
    let size = format!("{px}x{px}");
    template
        .replace("{w}x{h}", &size)
        .replace("{w}", &px.to_string())
        .replace("{h}", &px.to_string())
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

// ───────────────────────────── requests ─────────────────────────────

/// What to download: a catalog song or music video and what the row can show before the engine has resolved it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artwork: String,
    pub duration_ms: i64,
    pub video: bool,
}

pub struct Creds {
    pub token: String,
    pub user_token: String,
    pub storefront: String,
    pub language: String,
}

/// The body of `POST /api/v1/export` for one track.
pub fn request_body(t: &Track, s: &Settings, c: &Creds, lossless_ready: bool, global_lossless: bool) -> Value {
    let (lossless, hi_res) = s.capabilities(lossless_ready, global_lossless);
    // A music video is not audio: no lossless tiers, and nothing to convert.
    let (lossless, hi_res) = (lossless && !t.video, hi_res && !t.video);
    // Synced lyrics: word by word when timed lyrics are on, with a `.lrc` file beside the track for players that read one.
    let (lrc_type, sidecar) = if s.timed_lyrics { ("syllable-lyrics", true) } else { ("lyrics", false) };
    json!({
        "assetId": t.id,
        "storefront": c.storefront,
        "token": c.token,
        "mut": c.user_token,
        "language": c.language,
        "capabilities": {
            "lossless": lossless, "hiRes": hi_res, "atmos": false, "video": t.video,
            "playlist": false, "libraryPlaylist": false,
        },
        "mvMaxHeight": if t.video { s.mv_height() } else { 0 },
        "outputDir": s.dir.to_string_lossy(),
        // A video belongs to no album: its folder is the artist, not "2017 - ".
        "filenameTemplate": if t.video { "{artist}/{title}".to_owned() } else { s.template() },
        "options": {
            "embedArtwork": s.embed_art,
            "artworkSize": s.art_size,
            "embedLyrics": s.embed_lyrics,
            "lrcFormat": "lrc",
            "lrcType": lrc_type,
            "saveLrcSidecar": s.embed_lyrics && sidecar,
            "overwritePolicy": "skip",
            "convertToFlac": s.convert,
            "keepOriginal": false,
            "explicitChoice": "[E]",
            "cleanChoice": "",
            "masterChoice": "[M]",
        },
        "hintTitle": t.title,
        "hintArtist": t.artist,
        "hintArtwork": t.artwork,
    })
}

/// One request to the engine of this process.
fn call(method: &str, path: &str, body: Option<&Value>) -> Result<String> {
    crate::engine::call(method, path, body)
}

/// Queues a download. The job it returns is the engine's row for it.
pub fn enqueue(body: &Value) -> Result<Job> {
    crate::engine::ensure()?;
    let text = call("POST", "/api/v1/export", Some(body))?;
    let v: Value = serde_json::from_str(&text)?;
    Job::from_json(&v).ok_or_else(|| anyhow!("the engine did not return a job"))
}

pub fn list() -> Vec<Job> {
    call("GET", "/api/v1/export", None).map(|t| parse_jobs(&t)).unwrap_or_default()
}

/// Cancels a running or queued job; on a finished one it removes the row ("Clear done" uses that).
pub fn cancel(id: &str) -> bool {
    call("DELETE", &format!("/api/v1/export/{id}"), None).is_ok()
}

pub fn retry(id: &str) -> Result<Job> {
    let text = call("POST", &format!("/api/v1/export/{id}/retry"), Some(&json!({})))?;
    let v: Value = serde_json::from_str(&text)?;
    Job::from_json(&v).ok_or_else(|| anyhow!("the engine did not return a job"))
}

// ───────────────────────────── retry ─────────────────────────────

/// The panel's automatic retry rules (the earlier panel's): a failed job is retried once, after the chosen delay; a retry
/// is a new job, so the failed one is remembered and not retried again; one song gets at most [`MAX_AUTO_RETRIES`] tries
/// in a row, so a download that cannot work (not available, no rights) stops instead of looping.
#[derive(Default)]
pub struct AutoRetry {
    retried: HashSet<String>,
    tries: HashMap<String, u32>,
    due: HashMap<String, Instant>,
    /// Retries just sent: id -> rounds left in which the queue may not list the new job yet.
    sent: HashMap<String, u8>,
    /// Finished jobs that have already cleared their song's count.
    succeeded: HashSet<String>,
}

impl AutoRetry {
    /// Looks at the queue: returns the jobs to retry now.
    pub fn tick(&mut self, jobs: &[Job], now: Instant, enabled: bool, delay: Duration) -> Vec<String> {
        let mut out = Vec::new();
        let live: HashSet<&str> = jobs.iter().map(|j| j.id.as_str()).collect();
        self.due.retain(|id, _| live.contains(id.as_str()));
        self.sent.retain(|_, left| {
            *left -= 1;
            *left > 0
        });
        for j in jobs {
            // Once per job: a finished row stays in the list, and would let a later failing one of its song retry for ever.
            if j.phase == Phase::Done && self.succeeded.insert(j.id.clone()) {
                self.tries.remove(&j.asset_id);
            }
            let can = j.phase == Phase::Failed
                && enabled
                && !self.retried.contains(&j.id)
                && self.tries.get(&j.asset_id).copied().unwrap_or(0) < MAX_AUTO_RETRIES;
            if !can {
                self.due.remove(&j.id);
                continue;
            }
            let at = *self.due.entry(j.id.clone()).or_insert(now + delay);
            if now >= at {
                self.due.remove(&j.id);
                *self.tries.entry(j.asset_id.clone()).or_default() += 1;
                self.retried.insert(j.id.clone());
                self.sent.insert(j.id.clone(), 2);
                out.push(j.id.clone());
            }
        }
        out
    }

    /// The user pressed Retry: no automatic retry of that job any more.
    pub fn manual(&mut self, id: &str) {
        self.retried.insert(id.to_owned());
        self.due.remove(id);
        self.sent.insert(id.to_owned(), 2);
    }

    /// Seconds until the automatic retry of `id`, when one is waiting.
    pub fn countdown(&self, id: &str, now: Instant) -> Option<u64> {
        self.due.get(id).map(|at| at.saturating_duration_since(now).as_secs_f64().ceil() as u64)
    }

    pub fn pending(&self, id: &str) -> bool {
        self.due.contains_key(id)
    }

    /// A retry of `id` is waiting or on its way: its song is not settled yet.
    pub fn unsettled(&self, id: &str) -> bool {
        self.pending(id) || self.sent.contains_key(id)
    }
}

// ───────────────────────── checks on a finished file ─────────────────────────

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// The children of a run of MP4 boxes: (type, payload).
fn boxes(mut b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 8 {
        let mut size = be32(b) as usize;
        let ty = [b[4], b[5], b[6], b[7]];
        let mut head = 8;
        if size == 1 && b.len() >= 16 {
            size = be64(&b[8..]) as usize;
            head = 16;
        } else if size == 0 {
            size = b.len();
        }
        if size < head || size > b.len() {
            break;
        }
        out.push((ty, &b[head..size]));
        b = &b[size..];
    }
    out
}

fn child<'a>(of: &'a [u8], ty: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(of).into_iter().find(|(t, _)| t == ty).map(|(_, p)| p)
}

/// What the checks read of a file.
#[derive(Debug, PartialEq)]
pub struct Facts {
    /// 0 when the file does not say (a fragmented file).
    pub duration_ms: i64,
    pub tagged: bool,
}

/// The `moov` box of an MP4 file, read from disk (the top-level boxes are walked by seeking, so `mdat` is never read).
fn read_moov(f: &mut std::fs::File) -> Result<Vec<u8>> {
    let len = f.metadata()?.len();
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 16];
        let n = f.read(&mut h)?;
        if n < 8 {
            break;
        }
        let mut size = be32(&h) as u64;
        let mut head = 8;
        if size == 1 && n >= 16 {
            size = be64(&h[8..]);
            head = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < head {
            break;
        }
        if &h[4..8] == b"moov" {
            anyhow::ensure!(size <= 256 << 20, "the file's index is too large");
            let want = (size - head).min(len.saturating_sub(pos + head)) as usize;
            f.seek(SeekFrom::Start(pos + head))?;
            let mut buf = vec![0u8; want];
            f.read_exact(&mut buf)?;
            return Ok(buf);
        }
        pos += size;
    }
    Err(anyhow!("the file has no index"))
}

/// Duration and tags of an MP4 file's `moov` payload.
pub fn mp4_facts(moov: &[u8]) -> Result<Facts> {
    let mvhd = child(moov, b"mvhd").ok_or_else(|| anyhow!("the file has no header"))?;
    anyhow::ensure!(mvhd.len() >= 20, "the file's header is cut short");
    let duration_ms = if mvhd[0] == 1 {
        anyhow::ensure!(mvhd.len() >= 32, "the file's header is cut short");
        let (ts, d) = (be32(&mvhd[20..]) as u64, be64(&mvhd[24..]));
        if ts == 0 { 0 } else { (d * 1000 / ts) as i64 }
    } else {
        let (ts, d) = (be32(&mvhd[12..]) as u64, be32(&mvhd[16..]) as u64);
        if ts == 0 { 0 } else { (d * 1000 / ts as u64) as i64 }
    };
    // iTunes-style tags: moov/udta/meta (4 bytes of version and flags first)/ilst.
    let ilst = child(moov, b"udta")
        .and_then(|u| child(u, b"meta"))
        .filter(|m| m.len() > 4)
        .and_then(|m| child(&m[4..], b"ilst"));
    let tagged = ilst.is_some_and(|l| boxes(l).iter().any(|(t, _)| t == b"\xa9nam"));
    Ok(Facts { duration_ms, tagged })
}

/// Duration and tags of a FLAC file from its metadata blocks (STREAMINFO, VORBIS_COMMENT).
pub fn flac_facts(head: &[u8]) -> Result<Facts> {
    anyhow::ensure!(head.len() > 8 && &head[..4] == b"fLaC", "not a FLAC file");
    let (mut pos, mut duration_ms, mut tagged) = (4usize, 0i64, false);
    loop {
        anyhow::ensure!(pos + 4 <= head.len(), "the file's header is cut short");
        let (last, ty) = (head[pos] & 0x80 != 0, head[pos] & 0x7f);
        let len = ((head[pos + 1] as usize) << 16) | ((head[pos + 2] as usize) << 8) | head[pos + 3] as usize;
        let body = head.get(pos + 4..pos + 4 + len).ok_or_else(|| anyhow!("the file's header is cut short"))?;
        match ty {
            0 if body.len() >= 18 => {
                let rate = ((body[10] as u64) << 12) | ((body[11] as u64) << 4) | (body[12] as u64 >> 4);
                let total = (((body[13] & 0x0f) as u64) << 32) | be32(&body[14..]) as u64;
                if rate > 0 {
                    duration_ms = (total * 1000 / rate) as i64;
                }
            }
            4 => {
                // vendor string, then comments: "TITLE=..."
                let text = String::from_utf8_lossy(body).to_ascii_uppercase();
                tagged = text.contains("TITLE=");
            }
            _ => {}
        }
        if last {
            return Ok(Facts { duration_ms, tagged });
        }
        pos += 4 + len;
    }
}

/// The checks on a finished download: the file is there, not empty, a readable container of the right length (within
/// 5 %, at least 3 s: catalog and file lengths differ by priming and silence) and carries tags. A failure is the reason, in words
/// the panel shows.
pub fn verify(path: &Path, expected_ms: i64) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|_| "the file is missing".to_owned())?;
    if meta.len() == 0 {
        return Err("the file is empty".into());
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut f = std::fs::File::open(path).map_err(|e| format!("the file cannot be read: {e}"))?;
    let facts = match ext.as_str() {
        "flac" => {
            let mut head = vec![0u8; 256 << 10];
            let n = f.read(&mut head).map_err(|e| format!("the file cannot be read: {e}"))?;
            head.truncate(n);
            flac_facts(&head)
        }
        "m4a" | "mp4" | "m4v" => read_moov(&mut f).and_then(|m| mp4_facts(&m)),
        // Unknown container (an extension the engine may add): the checks above are all there is.
        _ => return Ok(()),
    }
    .map_err(|e| e.to_string())?;
    if expected_ms > 0 && facts.duration_ms > 0 {
        let tol = (expected_ms / 20).max(3000);
        if (facts.duration_ms - expected_ms).abs() > tol {
            return Err(format!(
                "the length is {} s, expected {} s",
                facts.duration_ms / 1000,
                expected_ms / 1000
            ));
        }
    }
    // The engine tags songs, not videos: a music video has no tags to find.
    if !facts.tagged && !matches!(ext.as_str(), "mp4" | "m4v") {
        return Err("the tags were not written".into());
    }
    Ok(())
}

// ───────────────────────────── batches ─────────────────────────────

/// An album or playlist downloaded as one: its songs, in order, and the extras that follow when they are done.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub name: String,
    pub playlist: bool,
    /// The animated cover's HLS playlist, when the album has one and the setting is on.
    pub motion: Option<String>,
    /// Asset id and length of each song, in play order.
    pub assets: Vec<(String, i64)>,
    pub m3u8_written: bool,
    pub motion_started: bool,
}

/// What a batch has to do next.
#[derive(Debug, PartialEq)]
pub enum Next {
    WriteM3u8 { name: String, entries: Vec<M3uEntry> },
    Motion { url: String, folder: PathBuf },
}

#[derive(Debug, PartialEq, Clone)]
pub struct M3uEntry {
    pub path: PathBuf,
    pub secs: i64,
    pub label: String,
}

/// The newest job of a song (a retry makes a newer one).
pub fn latest<'a>(jobs: &'a [Job], asset: &str) -> Option<&'a Job> {
    jobs.iter().filter(|j| j.asset_id == asset).max_by_key(|j| j.queue_pos)
}

impl Batch {
    /// The steps that are due: the animated cover as soon as a song is saved (its folder is the album's), the playlist file
    /// once nothing of the batch is left to run or to retry.
    pub fn due(&mut self, jobs: &[Job], retry_pending: &dyn Fn(&str) -> bool, m3u8: bool) -> Vec<Next> {
        let mut out = Vec::new();
        let mut finished = true;
        let mut first_done: Option<&Job> = None;
        let mut entries = Vec::new();
        for (asset, ms) in &self.assets {
            match latest(jobs, asset) {
                Some(j) if j.phase == Phase::Done && !j.output.is_empty() => {
                    first_done.get_or_insert(j);
                    let label = match (j.artist.is_empty(), j.title.is_empty()) {
                        (false, false) => format!("{} - {}", j.artist, j.title),
                        (_, false) => j.title.clone(),
                        _ => asset.clone(),
                    };
                    entries.push(M3uEntry { path: PathBuf::from(&j.output), secs: ms / 1000, label });
                }
                Some(j) if j.phase.is_terminal() => {
                    if j.phase == Phase::Failed && retry_pending(&j.id) {
                        finished = false;
                    }
                }
                _ => finished = false,
            }
        }
        if let (Some(url), false, Some(j)) = (&self.motion, self.motion_started, first_done)
            && let Some(folder) = Path::new(&j.output).parent()
        {
            self.motion_started = true;
            out.push(Next::Motion { url: url.clone(), folder: folder.to_path_buf() });
        }
        if self.playlist && m3u8 && finished && !self.m3u8_written && !entries.is_empty() {
            self.m3u8_written = true;
            out.push(Next::WriteM3u8 { name: self.name.clone(), entries });
        }
        out
    }
}

/// A name that is safe as a file name on every system.
pub fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').trim();
    if s.is_empty() { "Playlist".into() } else { s.chars().take(120).collect() }
}

/// The `.m3u8` text: paths relative to the playlist file's folder when they lie under it.
pub fn m3u8_text(base: &Path, entries: &[M3uEntry]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for e in entries {
        let p = e.path.strip_prefix(base).unwrap_or(&e.path);
        out.push_str(&format!("#EXTINF:{},{}\n{}\n", e.secs, e.label.replace('\n', " "), p.to_string_lossy().replace('\\', "/")));
    }
    out
}

/// Writes `<folder>/<name>.m3u8`; returns the file.
pub fn write_m3u8(folder: &Path, name: &str, entries: &[M3uEntry]) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let file = folder.join(format!("{}.m3u8", safe_name(name)));
    std::fs::write(&file, m3u8_text(folder, entries))?;
    Ok(file)
}

/// The FFmpeg to run: `ADAM_FFMPEG`, else the system's.
pub fn ffmpeg_exe() -> String {
    std::env::var("ADAM_FFMPEG").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "ffmpeg".into())
}

/// Saves the album's animated cover beside the songs as `AnimatedArtwork.mp4` (the HLS loop, copied as it is).
pub fn download_motion(ffmpeg: &str, url: &str, folder: &Path) -> Result<PathBuf> {
    anyhow::ensure!(url.starts_with("https://"), "not an https address");
    std::fs::create_dir_all(folder)?;
    let out = folder.join("AnimatedArtwork.mp4");
    if out.is_file() {
        return Ok(out);
    }
    let tmp = folder.join(".AnimatedArtwork.part.mp4");
    let status = bad_apple_appdir::command(ffmpeg)
        .args(["-y", "-loglevel", "error", "-protocol_whitelist", "https,tls,tcp,crypto,file", "-i", url])
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(&tmp)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| anyhow!("could not run FFmpeg: {e}"))?;
    if !status.success() || std::fs::metadata(&tmp).map_or(true, |m| m.len() == 0) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow!("FFmpeg could not save the animated cover"));
    }
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

/// Opens the folder of a finished download in the system's file manager.
pub fn reveal(file: &Path) {
    let folder = file.parent().unwrap_or(file);
    let _ = if cfg!(windows) {
        std::process::Command::new("explorer").arg(folder).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(folder).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(folder).spawn()
    };
}

/// A bad file this job just wrote may be removed so the retry can write it again (the engine skips a file that exists):
/// only inside the download folder, and only a file written in the last hour.
pub fn may_remove(file: &Path, root: &Path) -> bool {
    file.starts_with(root)
        && std::fs::metadata(file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(3600))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, asset: &str, phase: Phase, pos: i64) -> Job {
        Job {
            id: id.into(),
            asset_id: asset.into(),
            phase,
            percent: 0,
            queue_pos: pos,
            title: format!("T{asset}"),
            artist: "A".into(),
            artwork: String::new(),
            bytes_done: 0,
            bytes_total: 0,
            output: String::new(),
            source: String::new(),
            error: String::new(),
        }
    }

    fn done(id: &str, asset: &str, pos: i64, out: &str) -> Job {
        Job { output: out.into(), ..job(id, asset, Phase::Done, pos) }
    }

    #[test]
    fn settings_default_to_the_earlier_choices() {
        let s = Settings::load();
        assert_eq!(s.quality, "lossless");
        assert_eq!(s.track_tpl, "{track_number:02d} - {title}");
        assert_eq!(s.album_tpl, "{album_artist}/{year} - {album}");
        assert!(s.embed_art && s.embed_lyrics && s.timed_lyrics && s.retry && s.playlist_m3u8);
        assert!(!s.convert && !s.motion_art);
        assert_eq!((s.art_size, s.retry_secs, s.mv_res.as_str()), (1200, 30, "best"));
        assert_eq!(s.template(), "{album_artist}/{year} - {album}/{track_number:02d} - {title}");
        assert_eq!(s.dir, default_dir());
    }

    #[test]
    fn lossless_is_asked_for_only_when_it_can_be_had() {
        let mut s = Settings::load();
        assert_eq!(s.capabilities(true, true), (true, false));
        assert_eq!(s.capabilities(false, true), (false, false), "FairPlay is not up");
        assert_eq!(s.capabilities(true, false), (false, false), "the global Lossless switch is off");
        s.quality = "hi-res-lossless".into();
        assert_eq!(s.capabilities(true, true), (true, true));
        assert_eq!(s.capabilities(false, true), (false, false));
        s.quality = "high-quality".into();
        assert_eq!(s.capabilities(true, true), (false, false));
    }

    #[test]
    fn presets_step_without_wrapping() {
        assert_eq!(step_index(3, 0, false), 0);
        assert_eq!(step_index(3, 0, true), 1);
        assert_eq!(step_index(3, 2, true), 2);
    }

    #[test]
    fn a_request_is_what_the_engine_reads() {
        let s = Settings { timed_lyrics: true, ..Settings::load() };
        let t = Track { id: "123".into(), title: "Song".into(), artist: "Band".into(), artwork: "u".into(), ..Default::default() };
        let c = Creds { token: "d".into(), user_token: "m".into(), storefront: "in".into(), language: "en-US".into() };
        let b = request_body(&t, &s, &c, true, true);
        assert_eq!(b["assetId"], "123");
        assert_eq!(b["mut"], "m");
        assert_eq!(b["capabilities"]["lossless"], true);
        assert_eq!(b["capabilities"]["video"], false);
        assert_eq!(b["filenameTemplate"], s.template());
        assert_eq!(b["options"]["lrcType"], "syllable-lyrics");
        assert_eq!(b["options"]["saveLrcSidecar"], true);
        assert_eq!(b["options"]["artworkSize"], 1200);
        assert_eq!(b["hintTitle"], "Song");
        // The engine's own decoder accepts it, field for field.
        let req: bad_apple_export::ExportRequest = serde_json::from_value(b).unwrap();
        assert_eq!(req.asset_id, "123");
        assert_eq!(req.mut_, "m");
        assert!(req.capabilities.lossless && !req.capabilities.hi_res);
        assert_eq!(req.options.lrc_type, "syllable-lyrics");
        assert_eq!(req.options.overwrite_policy, "skip");
        assert_eq!(req.options.master_choice, "[M]");
        assert_eq!(req.hint_artist, "Band");
    }

    #[test]
    fn plain_lyrics_and_a_video_change_the_request() {
        let s = Settings { timed_lyrics: false, mv_res: "720p".into(), ..Settings::load() };
        let t = Track { id: "9".into(), video: true, ..Default::default() };
        let c = Creds { token: "d".into(), user_token: "m".into(), storefront: "us".into(), language: "en".into() };
        let b = request_body(&t, &s, &c, true, true);
        assert_eq!(b["options"]["lrcType"], "lyrics");
        assert_eq!(b["options"]["saveLrcSidecar"], false);
        assert_eq!(b["capabilities"]["video"], true);
        assert_eq!(b["capabilities"]["lossless"], false, "a video is never lossless audio");
        assert_eq!(b["mvMaxHeight"], 720);
    }

    #[test]
    fn jobs_are_read_from_the_engines_list() {
        let text = r#"[{"jobId":"b","assetId":"2","phase":"downloading","percent":40,"queuePos":2,"title":"Two",
            "artistName":"X","bytesDone":1048576,"bytesTotal":4194304},
            {"jobId":"a","assetId":"1","phase":"done","percent":100,"queuePos":1,"output":"/m/a.m4a"}, {"nope":1}]"#;
        let jobs = parse_jobs(text);
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "a", "oldest first");
        assert_eq!(jobs[1].phase, Phase::Downloading);
        assert_eq!(size_text(&jobs[1]), "1.0 MB / 4.0 MB");
        assert_eq!(size_text(&jobs[0]), "");
        assert!(parse_jobs("not json").is_empty());
    }

    #[test]
    fn phases_read_like_the_earlier_panel() {
        assert_eq!(Phase::parse("tagging").label(), "Tagging…");
        assert_eq!(Phase::parse("moving").label(), "Saving…");
        assert_eq!(Phase::parse("???"), Phase::Queued);
        assert!(Phase::Failed.is_terminal() && !Phase::Queued.is_terminal());
        assert_eq!(art_at("https://x/{w}x{h}bb.jpg", 96), "https://x/96x96bb.jpg");
        assert_eq!(art_at("https://x/{w}/{h}.{f}", 84), "https://x/84/84.jpg");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(3 << 30), "3.00 GB");
    }

    #[test]
    fn a_failed_job_is_retried_once_after_the_delay() {
        let mut r = AutoRetry::default();
        let t0 = Instant::now();
        let d = Duration::from_secs(30);
        let jobs = vec![job("j1", "7", Phase::Failed, 1)];
        assert!(r.tick(&jobs, t0, true, d).is_empty(), "it waits first");
        assert_eq!(r.countdown("j1", t0 + Duration::from_secs(10)), Some(20));
        assert!(r.tick(&jobs, t0 + Duration::from_secs(29), true, d).is_empty());
        assert_eq!(r.tick(&jobs, t0 + Duration::from_secs(30), true, d), vec!["j1"]);
        // The old job still says failed: it is not retried a second time.
        assert!(r.tick(&jobs, t0 + Duration::from_secs(90), true, d).is_empty());
        assert_eq!(r.countdown("j1", t0), None);
    }

    #[test]
    fn a_song_that_keeps_failing_stops_after_three_tries() {
        let mut r = AutoRetry::default();
        let mut t = Instant::now();
        let d = Duration::from_secs(15);
        let mut retried = 0;
        for n in 0..8 {
            // Each retry is a new job of the same song, and it fails too.
            let jobs = vec![job(&format!("j{n}"), "7", Phase::Failed, n)];
            r.tick(&jobs, t, true, d);
            t += d;
            retried += r.tick(&jobs, t, true, d).len();
            t += d;
        }
        assert_eq!(retried, MAX_AUTO_RETRIES as usize);
    }

    #[test]
    fn success_resets_the_tries_and_the_setting_turns_it_off() {
        let mut r = AutoRetry::default();
        let t0 = Instant::now();
        let d = Duration::from_secs(1);
        let failed = vec![job("a", "1", Phase::Failed, 1)];
        r.tick(&failed, t0, true, d);
        assert_eq!(r.tick(&failed, t0 + d, true, d), vec!["a"]);
        let ok = vec![job("a", "1", Phase::Failed, 1), done("b", "1", 2, "/x.m4a")];
        r.tick(&ok, t0 + d, true, d);
        let again = vec![job("c", "1", Phase::Failed, 3)];
        r.tick(&again, t0 + d, true, d);
        assert_eq!(r.tick(&again, t0 + d * 3, true, d), vec!["c"], "a success cleared the count");
        let off = vec![job("z", "9", Phase::Failed, 4)];
        r.tick(&off, t0, false, d);
        assert!(r.tick(&off, t0 + d * 10, false, d).is_empty());
        assert!(!r.pending("z"));
    }

    #[test]
    fn a_song_is_unsettled_until_its_retry_is_listed() {
        let mut r = AutoRetry::default();
        let t0 = Instant::now();
        let d = Duration::from_secs(1);
        let jobs = vec![job("a", "1", Phase::Failed, 1)];
        r.tick(&jobs, t0, true, d);
        assert_eq!(r.tick(&jobs, t0 + d, true, d), vec!["a"]);
        assert!(r.unsettled("a"), "the new job is not in the queue yet");
        r.tick(&jobs, t0 + d * 2, true, d);
        assert!(r.unsettled("a"));
        r.tick(&jobs, t0 + d * 3, true, d);
        assert!(!r.unsettled("a"), "a retry that never arrived is given up");
        r.manual("b");
        assert!(r.unsettled("b"));
    }

    #[test]
    fn an_old_success_does_not_let_a_failing_song_retry_for_ever() {
        let mut r = AutoRetry::default();
        let mut t = Instant::now();
        let d = Duration::from_secs(15);
        let mut retried = 0;
        for n in 1..8 {
            let jobs = vec![done("ok", "7", 0, "/x.m4a"), job(&format!("j{n}"), "7", Phase::Failed, n)];
            r.tick(&jobs, t, true, d);
            t += d;
            retried += r.tick(&jobs, t, true, d).len();
            t += d;
        }
        assert_eq!(retried, MAX_AUTO_RETRIES as usize);
    }

    #[test]
    fn a_manual_retry_cancels_the_automatic_one() {
        let mut r = AutoRetry::default();
        let t0 = Instant::now();
        let jobs = vec![job("a", "1", Phase::Failed, 1)];
        r.tick(&jobs, t0, true, Duration::from_secs(5));
        assert!(r.pending("a"));
        r.manual("a");
        assert!(!r.pending("a"));
        assert!(r.tick(&jobs, t0 + Duration::from_secs(60), true, Duration::from_secs(5)).is_empty());
    }

    fn mp4_file(duration_ms: u32, tagged: bool) -> Vec<u8> {
        fn bx(ty: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend_from_slice(ty);
            v.extend_from_slice(body);
            v
        }
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&duration_ms.to_be_bytes());
        let mut moov = bx(b"mvhd", &mvhd);
        if tagged {
            let ilst = bx(b"ilst", &bx(b"\xa9nam", &bx(b"data", &[0; 12])));
            let mut meta = vec![0u8; 4];
            meta.extend(ilst);
            moov.extend(bx(b"udta", &bx(b"meta", &meta)));
        }
        let mut f = bx(b"ftyp", b"M4A \0\0\0\0M4A ");
        f.extend(bx(b"mdat", &[1, 2, 3, 4]));
        f.extend(bx(b"moov", &moov));
        f
    }

    fn write_tmp(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adam-dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn a_good_m4a_passes_the_checks() {
        let p = write_tmp("good.m4a", &mp4_file(200_000, true));
        assert_eq!(verify(&p, 200_000), Ok(()));
        assert_eq!(verify(&p, 203_000), Ok(()), "within the tolerance");
        assert_eq!(verify(&p, 0), Ok(()), "no expected length: only the container is checked");
    }

    #[test]
    fn a_bad_file_fails_with_a_reason() {
        let p = write_tmp("short.m4a", &mp4_file(60_000, true));
        assert!(verify(&p, 200_000).unwrap_err().contains("length"));
        let p = write_tmp("untagged.m4a", &mp4_file(200_000, false));
        assert!(verify(&p, 200_000).unwrap_err().contains("tags"));
        let p = write_tmp("empty.m4a", &[]);
        assert_eq!(verify(&p, 1000).unwrap_err(), "the file is empty");
        let p = write_tmp("junk.m4a", b"this is not an mp4 file at all");
        assert!(verify(&p, 1000).is_err());
        assert_eq!(verify(Path::new("/nonexistent/x.m4a"), 1).unwrap_err(), "the file is missing");
        assert_eq!(verify(&write_tmp("x.bin", b"abc"), 1), Ok(()), "an unknown container is left alone");
    }

    #[test]
    fn a_music_video_needs_no_tags_but_a_song_does() {
        // The engine tags songs and leaves videos alone: an untagged .mp4 or .m4v is a good download.
        let p = write_tmp("clip.mp4", &mp4_file(200_000, false));
        assert_eq!(verify(&p, 200_000), Ok(()));
        let p = write_tmp("clip.m4v", &mp4_file(200_000, false));
        assert_eq!(verify(&p, 200_000), Ok(()));
        let p = write_tmp("song.m4a", &mp4_file(200_000, false));
        assert!(verify(&p, 200_000).unwrap_err().contains("tags"));
        // A video of the wrong length is still bad.
        let p = write_tmp("short.mp4", &mp4_file(60_000, false));
        assert!(verify(&p, 200_000).unwrap_err().contains("length"));
    }

    #[test]
    fn a_video_is_filed_under_its_artist_not_an_empty_album() {
        let s = Settings::load();
        let t = Track { id: "9".into(), title: "Clip".into(), artist: "Band".into(), video: true, ..Default::default() };
        let c = Creds { token: "d".into(), user_token: "m".into(), storefront: "in".into(), language: "en-US".into() };
        let b = request_body(&t, &s, &c, true, true);
        assert_eq!(b["filenameTemplate"], "{artist}/{title}");
        assert_eq!(b["capabilities"]["video"], true);
    }

    #[test]
    fn a_fragmented_file_with_no_duration_is_not_failed_for_it() {
        let p = write_tmp("frag.m4a", &mp4_file(0, true));
        assert_eq!(verify(&p, 200_000), Ok(()));
    }

    fn flac_file(rate: u64, samples: u64, title: bool) -> Vec<u8> {
        let mut f = b"fLaC".to_vec();
        let mut si = vec![0u8; 34];
        si[10] = (rate >> 12) as u8;
        si[11] = (rate >> 4) as u8;
        si[12] = ((rate & 0xf) as u8) << 4 | 0x0a;
        si[13] = ((samples >> 32) & 0x0f) as u8 | (si[13] & 0xf0);
        si[14..18].copy_from_slice(&(samples as u32).to_be_bytes());
        f.push(if title { 0 } else { 0x80 });
        f.extend_from_slice(&[0, 0, 34]);
        f.extend(si);
        if title {
            let mut vc = 5u32.to_le_bytes().to_vec();
            vc.extend_from_slice(b"adam!");
            vc.extend_from_slice(&1u32.to_le_bytes());
            let c = b"TITLE=Song";
            vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
            vc.extend_from_slice(c);
            f.push(0x84);
            f.extend_from_slice(&(vc.len() as u32).to_be_bytes()[1..]);
            f.extend(vc);
        }
        f
    }

    #[test]
    fn flac_length_and_tags_are_read() {
        let facts = flac_facts(&flac_file(44_100, 44_100 * 200, true)).unwrap();
        assert_eq!(facts, Facts { duration_ms: 200_000, tagged: true });
        assert!(!flac_facts(&flac_file(48_000, 48_000 * 10, false)).unwrap().tagged);
        let p = write_tmp("ok.flac", &flac_file(44_100, 44_100 * 200, true));
        assert_eq!(verify(&p, 200_000), Ok(()));
        assert!(flac_facts(b"RIFFxxxxxxxxxxxx").is_err());
    }

    #[test]
    fn a_playlist_file_waits_for_every_song_then_lists_them_in_order() {
        let mut b = Batch {
            name: "Mix: 1/2".into(),
            playlist: true,
            motion: None,
            assets: vec![("1".into(), 180_000), ("2".into(), 200_000)],
            m3u8_written: false,
            motion_started: false,
        };
        let none = |_: &str| false;
        let mut jobs = vec![done("a", "1", 1, "/m/Adam/A/one.m4a"), job("b", "2", Phase::Downloading, 2)];
        assert!(b.due(&jobs, &none, true).is_empty(), "one song is still running");
        jobs[1] = done("b", "2", 2, "/m/Adam/A/two.m4a");
        let next = b.due(&jobs, &none, true);
        assert_eq!(next.len(), 1);
        let Next::WriteM3u8 { name, entries } = &next[0] else { panic!("{next:?}") };
        assert_eq!(name, "Mix: 1/2");
        assert_eq!(entries[0].path, PathBuf::from("/m/Adam/A/one.m4a"));
        assert_eq!(entries[1].secs, 200);
        assert!(b.due(&jobs, &none, true).is_empty(), "written once");
        let text = m3u8_text(Path::new("/m/Adam"), entries);
        assert_eq!(
            text,
            "#EXTM3U\n#EXTINF:180,A - T1\nA/one.m4a\n#EXTINF:200,A - T2\nA/two.m4a\n"
        );
        assert_eq!(safe_name("Mix: 1/2"), "Mix_ 1_2");
        assert_eq!(safe_name("..."), "Playlist");
    }

    #[test]
    fn a_playlist_file_waits_for_a_pending_retry_and_skips_a_dead_song() {
        let mk = || Batch {
            name: "P".into(),
            playlist: true,
            motion: None,
            assets: vec![("1".into(), 1000), ("2".into(), 1000)],
            m3u8_written: false,
            motion_started: false,
        };
        let jobs = vec![done("a", "1", 1, "/x/1.m4a"), job("b", "2", Phase::Failed, 2)];
        let mut b = mk();
        assert!(b.due(&jobs, &|id| id == "b", true).is_empty(), "a retry is on its way");
        let next = b.due(&jobs, &|_| false, true);
        assert!(matches!(&next[..], [Next::WriteM3u8 { entries, .. }] if entries.len() == 1), "the failed song is left out");
        let mut off = mk();
        assert!(off.due(&jobs, &|_| false, false).is_empty(), "setting off");
        let mut album = Batch { playlist: false, ..mk() };
        assert!(album.due(&jobs, &|_| false, true).is_empty(), "an album gets no playlist file");
    }

    #[test]
    fn the_animated_cover_starts_with_the_first_saved_song() {
        let mut b = Batch {
            name: "Album".into(),
            playlist: false,
            motion: Some("https://x/loop.m3u8".into()),
            assets: vec![("1".into(), 1000), ("2".into(), 1000)],
            m3u8_written: false,
            motion_started: false,
        };
        let jobs = vec![job("a", "1", Phase::Downloading, 1)];
        assert!(b.due(&jobs, &|_| false, true).is_empty());
        let jobs = vec![done("a", "1", 1, "/m/Artist/Album/01.m4a"), job("b", "2", Phase::Queued, 2)];
        assert_eq!(
            b.due(&jobs, &|_| false, true),
            vec![Next::Motion { url: "https://x/loop.m3u8".into(), folder: PathBuf::from("/m/Artist/Album") }]
        );
        assert!(b.due(&jobs, &|_| false, true).is_empty(), "once");
    }

    #[test]
    fn a_retry_replaces_the_job_a_song_is_judged_by() {
        let jobs = vec![job("old", "5", Phase::Failed, 1), done("new", "5", 4, "/o.m4a")];
        assert_eq!(latest(&jobs, "5").unwrap().id, "new");
        assert!(latest(&jobs, "6").is_none());
    }

    #[test]
    fn m3u8_files_are_written_into_the_folder() {
        let dir = std::env::temp_dir().join(format!("adam-m3u-{}", std::process::id()));
        let e = vec![M3uEntry { path: dir.join("A/x.m4a"), secs: 10, label: "A - X".into() }];
        let f = write_m3u8(&dir, "My list", &e).unwrap();
        assert_eq!(f, dir.join("My list.m3u8"));
        assert!(std::fs::read_to_string(f).unwrap().contains("\nA/x.m4a\n"));
    }

    #[test]
    fn only_a_fresh_file_in_the_download_folder_may_be_removed() {
        let p = write_tmp("fresh.m4a", b"x");
        assert!(may_remove(&p, p.parent().unwrap()));
        assert!(!may_remove(&p, Path::new("/somewhere/else")));
        assert!(!may_remove(Path::new("/nonexistent/f.m4a"), Path::new("/nonexistent")));
    }

    #[test]
    fn every_phase_name_has_its_own_label() {
        let labels: std::collections::HashSet<_> =
            ["queued", "resolving", "downloading", "tagging", "moving", "done", "failed", "cancelled"]
                .iter()
                .map(|s| Phase::parse(s).label())
                .collect();
        assert_eq!(labels.len(), 8);
        assert_eq!(Phase::parse("something new"), Phase::Queued);
    }

    #[test]
    fn long_box_sizes_and_the_wide_header_are_read() {
        let boxed = |ty: &[u8; 4], body: &[u8]| {
            let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(ty);
            b.extend_from_slice(body);
            b
        };
        let long = |ty: &[u8; 4], body: &[u8]| {
            let mut b = 1u32.to_be_bytes().to_vec();
            b.extend_from_slice(ty);
            b.extend_from_slice(&((body.len() + 16) as u64).to_be_bytes());
            b.extend_from_slice(body);
            b
        };
        // Version 1: the timescale is at 20 and a 64-bit duration follows.
        let mut mvhd = vec![0u8; 32];
        mvhd[0] = 1;
        mvhd[20..24].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[24..32].copy_from_slice(&5000u64.to_be_bytes());
        let moov = long(b"mvhd", &mvhd);
        assert_eq!(mp4_facts(&moov).unwrap(), Facts { duration_ms: 5000, tagged: false });
        assert!(mp4_facts(&boxed(b"mvhd", &mvhd[..24])).is_err(), "a wide header cut short");
        let path = std::env::temp_dir().join(format!("adam-long-moov-{}.m4v", std::process::id()));
        let mut file = long(b"mdat", &[0u8; 8]);
        file.extend(long(b"moov", &moov));
        std::fs::write(&path, &file).unwrap();
        assert_eq!(verify(&path, 5000), Ok(()));
        assert!(verify(&path, 60_000).is_err());
        // A last box of size 0 runs to the end of the file.
        let mut rest = 0u32.to_be_bytes().to_vec();
        rest.extend_from_slice(b"moov");
        rest.extend(&moov);
        std::fs::write(&path, &rest).unwrap();
        assert_eq!(verify(&path, 5000), Ok(()));
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(all(test, unix))]
mod motion_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, name: &str, body: &str) -> String {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn the_animated_cover_is_saved_once_and_failures_leave_nothing() {
        let root = std::env::temp_dir().join(format!("adam-motion-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        // The last argument is the file to write.
        let good = script(&root, "good", "for a; do out=$a; done; echo data > \"$out\"");
        let empty = script(&root, "empty", "for a; do out=$a; done; : > \"$out\"");
        let bad = script(&root, "bad", "exit 3");
        let url = "https://example.com/a.m3u8";
        assert!(download_motion(&good, "http://x/a", &root.join("f0")).is_err(), "only https");
        assert!(download_motion("/nonexistent/ffmpeg", url, &root.join("f1")).is_err());
        assert!(download_motion(&bad, url, &root.join("f2")).is_err());
        assert!(download_motion(&empty, url, &root.join("f3")).is_err());
        assert!(!root.join("f3/.AnimatedArtwork.part.mp4").exists(), "the part file is removed");
        let out = download_motion(&good, url, &root.join("f4")).unwrap();
        assert!(out.is_file());
        // A second call finds it and does not run FFmpeg again.
        assert_eq!(download_motion(&bad, url, &root.join("f4")).unwrap(), out);
        // A file this job just wrote may be removed, one outside the folder may not.
        assert!(may_remove(&out, &root));
        assert!(!may_remove(&out, &root.join("elsewhere")));
        assert!(!may_remove(&root.join("missing"), &root));
        assert!(!ffmpeg_exe().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}

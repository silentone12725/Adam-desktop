//! The music-video page's player: the facts of one video (from Apple's catalog), and a muted video decoder.
//!
//! The picture comes from ffmpeg decoding the video's preview to raw BGRA frames at the size it is drawn at (the
//! technique of `banner`, but with a start position, so it can be seeked and kept in step). The sound is the
//! song's, played by the engine (`crate::engine`); the player follows the engine's clock while it is playing.

use std::collections::HashMap;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use serde_json::Value;

/// The facts of one music video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MvInfo {
    pub id: String,
    pub name: String,
    pub artist: String,
    pub genre: String,
    pub year: String,
    pub isrc: String,
    pub duration_ms: i64,
    /// The preview clip (a progressive mp4 on Apple's video host), which is what plays without a video licence.
    pub preview: Option<String>,
}

impl MvInfo {
    /// Reads a catalog `music-videos` resource.
    pub fn parse(res: &Value) -> Option<MvInfo> {
        let a = res.get("attributes")?;
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let genre = a["genreNames"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .find(|g| *g != "Music Videos" && *g != "Music")
            .unwrap_or_default()
            .to_owned();
        let preview = a["previews"]
            .as_array()
            .and_then(|p| p.first())
            .and_then(|p| p["url"].as_str().or_else(|| p["hlsUrl"].as_str()))
            .filter(|u| trusted(u))
            .map(str::to_owned);
        Some(MvInfo {
            id: res.get("id")?.as_str()?.to_owned(),
            name: s("name"),
            artist: s("artistName"),
            genre,
            year: s("releaseDate").chars().take(4).collect(),
            isrc: s("isrc"),
            duration_ms: a["durationInMillis"].as_i64().unwrap_or(0),
            preview,
        })
    }

    /// "POP · 2022", the small line under the artist.
    pub fn meta(&self) -> String {
        [self.genre.as_str(), self.year.as_str()]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_uppercase())
            .collect::<Vec<_>>()
            .join(" \u{b7} ")
    }
}

/// Only Apple's own video hosts are handed to ffmpeg.
fn trusted(u: &str) -> bool {
    u.starts_with("https://")
        && [
            "video-ssl.itunes.apple.com/",
            "mvod.itunes.apple.com/",
            "play-edge.itunes.apple.com/",
        ]
        .iter()
        .any(|h| u["https://".len()..].starts_with(h))
}

static INFO: Mutex<Option<HashMap<String, MvInfo>>> = Mutex::new(None);

/// Kept by the page loader, read by the view.
pub fn remember(info: MvInfo) {
    INFO.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(info.id.clone(), info);
}

pub fn info(id: &str) -> Option<MvInfo> {
    INFO.lock().unwrap().as_ref()?.get(id).cloned()
}

/// "0:03" / "-0:27".
pub fn clock_text(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Frames per second of the decoded picture.
const FPS: i64 = 25;
/// How far the picture may drift from the wanted position before the decoder restarts at it.
const DRIFT_MS: i64 = 1200;
const SETTLE: Duration = Duration::from_millis(250);

struct Inner {
    url: String,
    /// The size to decode at, in device pixels.
    want: Mutex<(u32, u32)>,
    /// Where the picture should be (ms), and whether it moves.
    pos_ms: AtomicI64,
    playing: AtomicBool,
    frame: Mutex<Option<Arc<RenderImage>>>,
    seq: AtomicU64,
    retired: Mutex<Vec<Arc<RenderImage>>>,
}

/// A running decoder. Dropping the last handle stops it.
#[derive(Clone)]
pub struct Video {
    inner: Arc<Inner>,
}

impl Video {
    pub fn start(url: &str) -> Option<Video> {
        if !trusted(url) {
            return None;
        }
        let inner = Arc::new(Inner {
            url: url.to_owned(),
            want: Mutex::new((0, 0)),
            pos_ms: AtomicI64::new(0),
            playing: AtomicBool::new(false),
            frame: Mutex::new(None),
            seq: AtomicU64::new(0),
            retired: Mutex::new(Vec::new()),
        });
        let weak = Arc::downgrade(&inner);
        std::thread::spawn(move || run(weak));
        Some(Video { inner })
    }

    /// Frames of `w` x `h` device pixels (rounded to what the decoder takes).
    pub fn want(&self, w: f32, h: f32) {
        let w = (w.round() as u32).clamp(64, 1920) & !1;
        let h = (h.round() as u32).clamp(36, 1080) & !1;
        *self.inner.want.lock().unwrap() = (w, h);
    }

    /// Where the picture should be and whether it moves (paused: the decoder stops and the last frame stays).
    pub fn set(&self, pos_ms: i64, playing: bool) {
        self.inner.pos_ms.store(pos_ms, Ordering::Relaxed);
        self.inner.playing.store(playing, Ordering::Relaxed);
    }

    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        self.inner.frame.lock().unwrap().clone()
    }

    pub fn seq(&self) -> u64 {
        self.inner.seq.load(Ordering::Relaxed)
    }

    pub fn take_retired(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut *self.inner.retired.lock().unwrap())
    }
}

#[cfg(test)]
pub(crate) static TEST_FFMPEG: Mutex<Option<String>> = Mutex::new(None);

fn ffmpeg_program() -> String {
    #[cfg(test)]
    if let Some(p) = TEST_FFMPEG.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return p;
    }
    "ffmpeg".to_owned()
}

fn spawn(url: &str, from_ms: i64, w: u32, h: u32) -> Option<Child> {
    Command::new(ffmpeg_program())
        .args(["-loglevel", "quiet", "-ss"])
        .arg(format!("{:.3}", from_ms as f64 / 1000.))
        .args(["-re", "-i", url, "-an", "-vf"])
        .arg(format!(
            "fps={FPS},scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,format=bgra"
        ))
        .args(["-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn kill(c: &mut Option<(Child, (u32, u32), i64, i64)>) {
    if let Some((mut c, ..)) = c.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn run(weak: Weak<Inner>) {
    // (decoder, size, position it started at, frames read)
    let mut child: Option<(Child, (u32, u32), i64, i64)> = None;
    let mut changed_at: Option<Instant> = None;
    loop {
        let Some(inner) = weak.upgrade() else { break };
        let want = *inner.want.lock().unwrap();
        let target = inner.pos_ms.load(Ordering::Relaxed);
        if want.0 == 0 || !inner.playing.load(Ordering::Relaxed) {
            kill(&mut child);
            drop(inner);
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        if let Some((_, size, from, n)) = child.as_ref() {
            let at = from + n * 1000 / FPS;
            let resize = *size != want;
            if resize {
                let since = *changed_at.get_or_insert_with(Instant::now);
                if since.elapsed() >= SETTLE {
                    kill(&mut child);
                    changed_at = None;
                }
            } else {
                changed_at = None;
                if (at - target).abs() > DRIFT_MS {
                    kill(&mut child);
                }
            }
        }
        if child.is_none() {
            match spawn(&inner.url, target.max(0), want.0, want.1) {
                Some(c) => child = Some((c, want, target.max(0), 0)),
                None => break,
            }
        }
        let Some((c, (w, h), _, n)) = child.as_mut() else {
            continue;
        };
        let (w, h) = (*w, *h);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let ok = c.stdout.as_mut().is_some_and(|o| o.read_exact(&mut buf).is_ok());
        if !ok {
            // The clip ended (or ffmpeg is gone): hold the last frame until the position moves.
            let ended = *n > 0;
            kill(&mut child);
            drop(inner);
            std::thread::sleep(Duration::from_millis(if ended { 250 } else { 500 }));
            continue;
        }
        *n += 1;
        let Some(pic) = RgbaImage::from_raw(w, h, buf) else {
            continue;
        };
        let new = Arc::new(RenderImage::new(vec![Frame::new(pic)]));
        if let Some(old) = inner.frame.lock().unwrap().replace(new) {
            let mut r = inner.retired.lock().unwrap();
            if r.len() < 8 {
                r.push(old);
            }
        }
        inner.seq.fetch_add(1, Ordering::Relaxed);
    }
    kill(&mut child);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in ffmpeg that writes three grey frames of the size asked for, then ends.
    #[cfg(unix)]
    #[test]
    fn the_decoder_follows_the_wanted_position_and_size() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("adam-fake-ffmpeg-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let exe = dir.join("ffmpeg");
        std::fs::write(
            &exe,
            "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in fps=*) s=${a#*scale=}; s=${s%%:force*};; esac; done\nw=${s%%:*}; h=${s##*:}\nfor i in 1 2 3; do head -c $((w*h*4)) /dev/zero; done\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        *TEST_FFMPEG.lock().unwrap() = Some(exe.to_string_lossy().into_owned());
        let v = Video::start("https://video-ssl.itunes.apple.com/a.m4v").expect("a trusted address");
        assert!(Video::start("http://evil.example/a.m4v").is_none());
        assert!(v.frame().is_none());
        v.want(200., 100.);
        v.set(0, true);
        let t = Instant::now();
        while v.seq() < 3 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(v.seq() >= 3, "frames came");
        assert!(v.frame().is_some());
        // Moving far restarts it; a new size restarts it after the settle time; pausing stops it.
        v.set(60_000, true);
        v.want(300., 150.);
        std::thread::sleep(Duration::from_millis(900));
        v.set(60_000, false);
        std::thread::sleep(Duration::from_millis(100));
        let _ = v.take_retired();
        drop(v);
        *TEST_FFMPEG.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&dir);
        // A program that is not there ends the decoder quietly.
        *TEST_FFMPEG.lock().unwrap() = Some("/nonexistent/ffmpeg".into());
        let v = Video::start("https://video-ssl.itunes.apple.com/a.m4v").unwrap();
        v.want(200., 100.);
        v.set(0, true);
        std::thread::sleep(Duration::from_millis(200));
        assert!(v.frame().is_none());
        *TEST_FFMPEG.lock().unwrap() = None;
    }

    #[test]
    fn parses_a_catalog_video() {
        let v: Value = serde_json::json!({"id":"1","attributes":{
            "name":"Anti-Hero","artistName":"Taylor Swift","genreNames":["Pop","Music Videos"],
            "releaseDate":"2022-10-21","isrc":"X","durationInMillis":309422,
            "previews":[{"url":"https://video-ssl.itunes.apple.com/a.m4v"}]}});
        let i = MvInfo::parse(&v).unwrap();
        assert_eq!(i.meta(), "POP \u{b7} 2022");
        assert_eq!(i.preview.as_deref(), Some("https://video-ssl.itunes.apple.com/a.m4v"));
    }

    #[test]
    fn refuses_foreign_hosts() {
        assert!(!trusted("https://evil.example/video-ssl.itunes.apple.com/"));
        assert!(!trusted("file:///etc/passwd"));
        assert!(Video::start("http://video-ssl.itunes.apple.com/x").is_none());
    }

    #[test]
    fn clock_text_matches_the_web_player() {
        assert_eq!(clock_text(3_000), "0:03");
        assert_eq!(clock_text(27_000), "0:27");
    }
}

//! Plays the page-wide feature banner like the web player does: Apple's 21:9 video at its own frame rate, decoded
//! live and scaled to the size it is drawn at (in device pixels), re-scaled when the window or the interface scale
//! changes. ffmpeg decodes and scales; this module only reads raw frames from it.
//!
//! The loop is fetched once to a local file and played with `-stream_loop`, so the repeat has no gap and no new
//! network request.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use gpui::RenderImage;
use image::{Frame, RgbaImage};

/// How long a new size must hold before the decoder restarts at it (a window drag changes it every frame).
const SETTLE: Duration = Duration::from_millis(250);

/// Largest picture decoded, in pixels per side (the source is 1918 wide, so more would only be upscaling).
const MAX_W: u32 = 1920;

struct Inner {
    /// The size the page draws the banner at, in device pixels.
    want: Mutex<(u32, u32)>,
    /// The newest decoded frame, and how many have been decoded.
    frame: Mutex<Option<Arc<RenderImage>>>,
    seq: AtomicU64,
    /// Frames the view has replaced; the window must drop them from its texture atlas.
    retired: Mutex<Vec<Arc<RenderImage>>>,
}

/// A running banner player. Dropping the last handle stops the decoder.
#[derive(Clone)]
pub struct Banner {
    inner: Arc<Inner>,
    url: Arc<str>,
}

impl Banner {
    /// Starts fetching and decoding the loop at `url` (an HLS playlist on Apple's video host).
    /// `proxy` is the size of a smaller copy made once (cover-cropped, h264) for loops whose source is far larger
    /// than any card, so playing them stays cheap.
    pub fn start(url: &str, proxy: Option<(u32, u32)>) -> Option<Banner> {
        if !url.starts_with("https://mvod.itunes.apple.com/") {
            return None;
        }
        let inner = Arc::new(Inner {
            want: Mutex::new((0, 0)),
            frame: Mutex::new(None),
            seq: AtomicU64::new(0),
            retired: Mutex::new(Vec::new()),
        });
        let weak = Arc::downgrade(&inner);
        let u = url.to_owned();
        std::thread::spawn(move || run(weak, &u, proxy));
        Some(Banner { inner, url: url.into() })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Asks for frames of `w` x `h` device pixels (rounded to what the decoder takes).
    pub fn want(&self, w: f32, h: f32) {
        let w = (w.round() as u32).clamp(64, MAX_W) & !1;
        let h = (h.round() as u32).clamp(32, MAX_W) & !1;
        *self.inner.want.lock().unwrap() = (w, h);
    }

    /// The frame to draw, if one has been decoded yet.
    pub fn frame(&self) -> Option<Arc<RenderImage>> {
        self.inner.frame.lock().unwrap().clone()
    }

    /// How many frames have been decoded (the view redraws when this moves).
    pub fn seq(&self) -> u64 {
        self.inner.seq.load(Ordering::Relaxed)
    }

    /// Frames that are no longer shown.
    pub fn take_retired(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut *self.inner.retired.lock().unwrap())
    }
}

/// The decoder program (a test points it at a script).
fn ffmpeg() -> std::ffi::OsString {
    #[cfg(test)]
    if let Some(p) = TEST_FFMPEG.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return p.into();
    }
    "ffmpeg".into()
}

#[cfg(test)]
static TEST_FFMPEG: Mutex<Option<PathBuf>> = Mutex::new(None);

fn dir() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join(format!("adam-banner-test-{}", std::process::id()));
    #[cfg(not(test))]
    dir_real()
}

#[cfg_attr(test, allow(dead_code))]
fn dir_real() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("adam-native").join("banner")
}

/// The loop as a local mp4: the video track copied once out of the HLS playlist.
fn fetch(url: &str, proxy: Option<(u32, u32)>) -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (url, proxy).hash(&mut h);
    let file = dir().join(format!("{:016x}.mp4", h.finish()));
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 10_000) {
        return Some(file);
    }
    std::fs::create_dir_all(dir()).ok()?;
    let part = file.with_extension("part.mp4");
    let mut cmd = Command::new(ffmpeg());
    cmd.args(["-y", "-loglevel", "quiet", "-t", "40", "-i", url, "-an"]);
    match proxy {
        None => cmd.args(["-c", "copy"]),
        Some((w, h)) => cmd
            .arg("-vf")
            .arg(format!(
                "scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"
            ))
            .args([
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p",
            ]),
    };
    let ok = cmd
        .arg(&part)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?
        .success();
    if !ok || std::fs::rename(&part, &file).is_err() {
        let _ = std::fs::remove_file(&part);
        return None;
    }
    Some(file)
}

fn spawn(file: &std::path::Path, w: u32, h: u32) -> Option<Child> {
    Command::new(ffmpeg())
        .args(["-loglevel", "quiet", "-re", "-stream_loop", "-1", "-i"])
        .arg(file)
        .args(["-an", "-vf"])
        .arg(format!(
            "scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h},format=bgra"
        ))
        .args(["-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn run(weak: Weak<Inner>, url: &str, proxy: Option<(u32, u32)>) {
    let Some(file) = fetch(url, proxy) else { return };
    let mut child: Option<(Child, (u32, u32))> = None;
    let mut changed_at: Option<Instant> = None;
    loop {
        let Some(inner) = weak.upgrade() else { break };
        let want = *inner.want.lock().unwrap();
        if want.0 == 0 {
            drop(inner);
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        // A new size has to hold for a moment before the decoder restarts at it.
        if child.as_ref().is_some_and(|(_, size)| *size != want) {
            let since = *changed_at.get_or_insert_with(Instant::now);
            if since.elapsed() >= SETTLE {
                if let Some((mut c, _)) = child.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                changed_at = None;
            }
        } else {
            changed_at = None;
        }
        if child.is_none() {
            match spawn(&file, want.0, want.1) {
                Some(c) => child = Some((c, want)),
                None => break,
            }
        }
        let Some((c, (w, h))) = child.as_mut() else { continue };
        let (w, h) = (*w, *h);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let read = match c.stdout.as_mut() {
            Some(out) => out.read_exact(&mut buf).is_ok(),
            None => false,
        };
        if !read {
            // The decoder ended (it is killed, or ffmpeg is gone): start again, or give up if it dies at once.
            if let Some((mut c, _)) = child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        // The bytes are BGRA, which is the order the renderer takes.
        let Some(pic) = RgbaImage::from_raw(w, h, buf) else {
            continue;
        };
        let new = Arc::new(RenderImage::new(vec![Frame::new(pic)]));
        let old = inner.frame.lock().unwrap().replace(new);
        if let Some(old) = old {
            let mut r = inner.retired.lock().unwrap();
            // Bounded: if the view stops draining, old frames are simply freed.
            if r.len() < 8 {
                r.push(old);
            }
        }
        inner.seq.fetch_add(1, Ordering::Relaxed);
    }
    if let Some((mut c, _)) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// A card the last draw put on screen: what to play and at what size.
#[derive(Clone)]
pub struct Seen {
    pub key: String,
    pub url: String,
    pub proxy: Option<(u32, u32)>,
    pub size: (f32, f32),
    at: Instant,
    order: u64,
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
static ORDER: AtomicU64 = AtomicU64::new(0);

/// Called while drawing a card that is inside the window: records that it is visible.
pub fn report(key: &str, url: &str, proxy: Option<(u32, u32)>, size: (f32, f32)) {
    let mut v = SEEN.lock().unwrap();
    let order = ORDER.fetch_add(1, Ordering::Relaxed);
    let now = Instant::now();
    match v.iter_mut().find(|s| s.key == key) {
        Some(s) => {
            s.size = size;
            s.at = now;
            s.order = order;
        }
        None => v.push(Seen {
            key: key.into(),
            url: url.into(),
            proxy,
            size,
            at: now,
            order,
        }),
    }
}

static LAST_DRAW: Mutex<Option<Instant>> = Mutex::new(None);

/// Called at the start of every page draw, so a page that is simply idle is told apart from one with nothing playing.
pub fn drew() {
    *LAST_DRAW.lock().unwrap() = Some(Instant::now());
}

/// The cards the latest draw put on screen, in the order they were drawn (top of the page first); `None` when the
/// page has not been drawn within `within` (nothing changed, so the last answer still holds).
pub fn visible(within: Duration) -> Option<Vec<Seen>> {
    if !LAST_DRAW.lock().unwrap().is_some_and(|t| t.elapsed() < within) {
        return None;
    }
    let mut v = SEEN.lock().unwrap();
    v.retain(|s| s.at.elapsed() < Duration::from_secs(5));
    let mut out: Vec<Seen> = v.iter().filter(|s| s.at.elapsed() < within).cloned().collect();
    out.sort_by_key(|s| s.order);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A stand-in for ffmpeg: as a fetch it writes a small file, as a decoder it streams grey frames.
    fn fake(dir: &std::path::Path, works: bool) -> PathBuf {
        let f = dir.join(if works { "ffmpeg-ok" } else { "ffmpeg-bad" });
        let body = if works {
            "#!/bin/sh\nfor last; do :; done\ncase \"$*\" in\n*rawvideo*) exec cat /dev/zero;;\n*) head -c 20000 /dev/zero > \"$last\";;\nesac\n"
        } else {
            "#!/bin/sh\nexit 1\n"
        };
        std::fs::write(&f, body).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        f
    }

    fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        for _ in 0..200 {
            if ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn a_banner_decodes_frames_resizes_and_stops() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("adam-banner-fake-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        *TEST_FFMPEG.lock().unwrap() = Some(fake(&d, true));
        assert!(Banner::start("https://example.com/x.m3u8", None).is_none(), "only Apple's video host is played");
        let b = Banner::start("https://mvod.itunes.apple.com/a/b.m3u8", Some((64, 32))).unwrap();
        assert_eq!(b.url(), "https://mvod.itunes.apple.com/a/b.m3u8");
        assert!(b.frame().is_none() && b.seq() == 0, "nothing is decoded until a size is asked for");
        b.want(100., 50.);
        wait_for("a frame", || b.seq() >= 2);
        assert!(b.frame().is_some());
        // A new size makes the decoder restart once it holds.
        b.want(200., 100.);
        let before = b.seq();
        wait_for("frames at the new size", || {
            b.frame().is_some_and(|f| {
                use gpui::RenderImage;
                let _: &RenderImage = &f;
                f.size(0).width.0 == 200
            })
        });
        assert!(b.seq() > before);
        assert!(!b.take_retired().is_empty(), "replaced frames are handed back");
        // The size is clamped to what the decoder takes and kept even.
        b.want(1.0, 1.0);
        assert_eq!(*b.inner.want.lock().unwrap(), (64, 32));
        b.want(99999., 99999.);
        assert_eq!(*b.inner.want.lock().unwrap(), (MAX_W, MAX_W));
        drop(b);
        *TEST_FFMPEG.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_or_failing_decoder_gives_up_quietly() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("adam-banner-bad-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        *TEST_FFMPEG.lock().unwrap() = Some(fake(&d, false));
        assert!(fetch("https://mvod.itunes.apple.com/bad.m3u8", None).is_none());
        assert!(fetch("https://mvod.itunes.apple.com/bad.m3u8", Some((8, 8))).is_none());
        *TEST_FFMPEG.lock().unwrap() = Some(d.join("nothing-here"));
        assert!(fetch("https://mvod.itunes.apple.com/none.m3u8", None).is_none());
        assert!(spawn(&d.join("nothing-here"), 8, 8).is_none());
        let b = Banner::start("https://mvod.itunes.apple.com/none.m3u8", None).unwrap();
        b.want(64., 32.);
        std::thread::sleep(Duration::from_millis(100));
        assert!(b.frame().is_none());
        *TEST_FFMPEG.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_cards_on_screen_are_the_ones_drawn_lately_in_drawing_order() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        SEEN.lock().unwrap().clear();
        *LAST_DRAW.lock().unwrap() = None;
        assert!(visible(Duration::from_secs(1)).is_none(), "never drawn");
        drew();
        report("b", "https://mvod.itunes.apple.com/b", None, (10., 10.));
        report("a", "https://mvod.itunes.apple.com/a", Some((4, 4)), (20., 20.));
        report("b", "https://mvod.itunes.apple.com/b", None, (30., 30.));
        let v = visible(Duration::from_secs(1)).unwrap();
        assert_eq!(v.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["a", "b"], "the last drawn comes last");
        assert_eq!(v[1].size, (30., 30.), "a card seen again has its newest size");
        assert_eq!(v[0].proxy, Some((4, 4)));
        std::thread::sleep(Duration::from_millis(30));
        assert!(visible(Duration::from_millis(10)).is_none(), "an idle page keeps the last answer");
        SEEN.lock().unwrap().clear();
    }
}

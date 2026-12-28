//! Plays the page-wide feature banner like the web player does: Apple's 21:9 video at its own frame rate, decoded
//! live and scaled to the size it is drawn at (in device pixels), re-scaled when the window or the interface scale
//! changes. ffmpeg decodes and scales; this module only reads raw frames from it.
//!
//! The loop is fetched once to a local file and played with `-stream_loop`, so the repeat has no gap and no new
//! network request.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use bad_apple_core::context::Context;
use bad_apple_http::{Client, HttpGet};
use gpui::RenderImage;
use image::{Frame, RgbaImage};

/// How long a new size must hold before the decoder restarts at it (a window drag changes it every frame).
const SETTLE: Duration = Duration::from_millis(250);

/// Decoders that die one after another without a frame before the player stops trying.
const GIVE_UP: u32 = 5;

/// The widest picture decoded for a loop copied at up to 1080p: more would only be upscaling.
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
    /// The widest frame worth decoding from the copy that was asked for.
    cap: u32,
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
        let cap = proxy.map_or(MAX_W, |p| p.0.max(MAX_W));
        Some(Banner { inner, url: url.into(), cap })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Asks for frames of `w` x `h` device pixels (rounded to what the decoder takes).
    pub fn want(&self, w: f32, h: f32) {
        // Over the limit both sides shrink alike: the picture keeps its shape.
        let k = (self.cap as f32 / w.max(h)).min(1.);
        let w = ((w * k).round() as u32).clamp(64, self.cap) & !1;
        let h = ((h * k).round() as u32).clamp(32, self.cap) & !1;
        *self.inner.want.lock().unwrap() = (w, h);
    }

    /// Stops decoding until a size is asked for again; the last frame stays.
    pub fn pause(&self) {
        *self.inner.want.lock().unwrap() = (0, 0);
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

pub(crate) fn dir() -> PathBuf {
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

/// The smallest rendition of a master playlist that covers `w` x `h`, else the largest; `None` for a playlist that is not
/// a master. H.264 only, unless `hevc`: Apple's pictures above 1080p come in HEVC alone. A large picture takes the
/// richest stream of its size, a small card the lightest.
fn rendition(master: &str, w: u32, h: u32, hevc: bool) -> Option<&str> {
    let mut all = Vec::new();
    let mut lines = master.lines();
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let size = attrs.split("RESOLUTION=").nth(1).and_then(|r| r.split(',').next()?.split_once('x'));
        let uri = lines.next().map(str::trim);
        if let (Some((rw, rh)), Some(uri)) = (size, uri)
            && (attrs.contains("avc1") || (hevc && attrs.contains("hvc1")))
            && uri.starts_with("https://mvod.itunes.apple.com/")
            && let (Ok(rw), Ok(rh)) = (rw.parse::<u32>(), rh.trim().parse::<u32>())
        {
            let rate = attrs.split(',').find_map(|a| a.strip_prefix("BANDWIDTH=")?.parse::<u64>().ok()).unwrap_or(0);
            all.push((rw, rh, uri, rate));
        }
    }
    let area = |r: &(u32, u32, &str, u64)| u64::from(r.0) * u64::from(r.1);
    let rank = |r: &(u32, u32, &str, u64)| if w * h < LARGE { u64::MAX - r.3 } else { r.3 };
    all.iter()
        .filter(|r| r.0 >= w && r.1 >= h)
        .min_by_key(|r| (area(r), u64::MAX - rank(r)))
        .or_else(|| all.iter().max_by_key(|r| (area(r), rank(r))))
        .map(|r| r.2)
}

/// The rendition of `url` to copy for a card drawn at `size`.
fn pick(url: &str, (w, h): (u32, u32)) -> Option<String> {
    // Tests run a stand-in decoder and no network.
    if cfg!(test) {
        return None;
    }
    static HTTP: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    let http = HTTP.get_or_init(|| Client::new(Duration::from_secs(10)));
    let res = http.get(&Context::background(), url, &[]).ok()?;
    if res.status != 200 {
        return None;
    }
    let mut body = String::new();
    res.body.take(1 << 20).read_to_string(&mut body).ok()?;
    // HEVC above 1080p is only kept up with on the video chip.
    let hevc = w > MAX_W && bad_apple_server::vaapi::device().is_some();
    rendition(&body, w, h, hevc).map(str::to_owned)
}

/// The loop as a local mp4: the video track copied once out of the HLS playlist. A card takes the rendition of its own
/// size, so nothing larger is downloaded or re-encoded; without one the whole loop is re-encoded at the card's size.
fn fetch(url: &str, proxy: Option<(u32, u32)>) -> Option<PathBuf> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (url, proxy).hash(&mut h);
    let file = dir().join(format!("{:016x}.mp4", h.finish()));
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 10_000) && crate::load::in_use(&file) {
        return Some(file);
    }
    std::fs::create_dir_all(dir()).ok()?;
    // A name of its own: a card scrolled away and back fetches again while the first fetch still runs.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let part = file.with_extension(format!("{}-{}.part.mp4", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut cmd = bad_apple_appdir::command(ffmpeg());
    let chosen = proxy.and_then(|size| pick(url, size));
    // The address comes from a page: ffmpeg follows only web protocols from it.
    cmd.args(["-y", "-loglevel", "quiet", "-protocol_whitelist", "file,http,https,tcp,tls,crypto", "-t", "40"])
        .args(["-i", chosen.as_deref().unwrap_or(url), "-an"]);
    match proxy.filter(|_| chosen.is_none()) {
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

/// From this many pixels a picture is decoded and scaled on the video chip, or with more than one thread: in software
/// on one it does not keep up. Smaller ones are cheapest in software on one thread each.
const LARGE: u32 = 400_000;

/// FFmpeg's arguments to play `file` as raw BGRA frames of `w` x `h`, scaled on the video chip `va` when there is one.
fn decoder_args(file: &std::path::Path, w: u32, h: u32, va: Option<&str>) -> Vec<std::ffi::OsString> {
    let va = va.filter(|_| w * h >= LARGE);
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut add = |a: &[&str]| args.extend(a.iter().map(std::ffi::OsString::from));
    add(&["-loglevel", "quiet"]);
    match va {
        Some(d) => add(&bad_apple_server::vaapi::input_args(d).each_ref().map(String::as_str)),
        // Left to itself every player starts a thread per processor, and a page of them competes with drawing it.
        None if w * h < LARGE => add(&["-filter_threads", "1", "-threads", "1"]),
        None => add(&["-filter_threads", "4", "-threads", "2"]),
    }
    add(&["-re", "-stream_loop", "-1", "-i"]);
    args.push(file.into());
    let fill = format!("{w}:{h}:force_original_aspect_ratio=increase");
    let scale = match va {
        Some(_) => format!("{},scale_vaapi={fill}:format=nv12,hwdownload,format=nv12,crop={w}:{h},format=bgra", bad_apple_server::vaapi::TO_CHIP),
        None => format!("scale={fill}:flags=lanczos,crop={w}:{h},format=bgra"),
    };
    args.extend(["-an", "-vf", &scale, "-f", "rawvideo", "-"].map(std::ffi::OsString::from));
    args
}

fn spawn(file: &std::path::Path, w: u32, h: u32) -> Option<Child> {
    bad_apple_appdir::command(ffmpeg())
        .args(decoder_args(file, w, h, if cfg!(test) { None } else { bad_apple_server::vaapi::device() }))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// [`fetch`], tried again after a short and then a longer wait; `None` once nobody wants it or it keeps failing.
fn fetch_retrying(weak: &Weak<Inner>, url: &str, proxy: Option<(u32, u32)>) -> Option<PathBuf> {
    for wait in [2, 6, 20, 0] {
        if let Some(file) = fetch(url, proxy) {
            return Some(file);
        }
        for _ in 0..wait * 10 {
            weak.upgrade()?;
            std::thread::sleep(Duration::from_millis(100));
        }
        weak.upgrade()?;
    }
    None
}

fn run(weak: Weak<Inner>, url: &str, proxy: Option<(u32, u32)>) {
    let Some(file) = fetch_retrying(&weak, url, proxy) else { return };
    let mut child: Option<(Child, (u32, u32))> = None;
    let mut changed_at: Option<Instant> = None;
    // Decoders in a row that ended without one frame.
    let mut dead = 0;
    loop {
        let Some(inner) = weak.upgrade() else { break };
        let want = *inner.want.lock().unwrap();
        if want.0 == 0 {
            if let Some((mut c, _)) = child.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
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
            dead += 1;
            if dead >= GIVE_UP {
                // The copy itself is bad: dropped, so that a later card fetches it again.
                let _ = std::fs::remove_file(&file);
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        dead = 0;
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

    #[test]
    fn a_large_picture_takes_the_richest_stream_and_hevc_only_when_allowed() {
        let v = |n: &str| format!("https://mvod.itunes.apple.com/{n}");
        let line = |rate: u32, size: &str, codec: &str, n: &str| {
            format!("#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH=1,BANDWIDTH={rate},CODECS=\"{codec}\",RESOLUTION={size}\n{}\n", v(n))
        };
        let master = [
            line(3, "600x600", "avc1", "light"),
            line(9, "600x600", "avc1", "heavy"),
            line(4, "1920x1080", "avc1", "low"),
            line(10, "1920x1080", "avc1", "high"),
            line(12, "2560x1440", "hvc1", "hevc"),
        ]
        .concat();
        assert_eq!(rendition(&master, 300, 300, false), Some(v("light").as_str()));
        assert_eq!(rendition(&master, 1920, 1080, false), Some(v("high").as_str()));
        assert_eq!(rendition(&master, 2560, 1440, false), Some(v("high").as_str()));
        assert_eq!(rendition(&master, 2560, 1440, true), Some(v("hevc").as_str()));
    }

    #[test]
    fn only_large_pictures_go_to_the_video_chip() {
        let args = |w, h, va| {
            decoder_args(std::path::Path::new("l.mp4"), w, h, va).iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
        };
        let big = args(1520, 652, Some("/dev/dri/renderD128"));
        assert!(big.contains("-hwaccel vaapi") && big.contains("scale_vaapi=1520:652"), "{big}");
        let card = args(232, 232, Some("/dev/dri/renderD128"));
        assert!(!card.contains("vaapi") && card.contains("-threads 1"), "{card}");
        let without = args(1520, 652, None);
        assert!(!without.contains("vaapi") && without.contains("-filter_threads 4"), "{without}");
    }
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
    fn a_loop_that_cannot_be_decoded_is_given_up_and_dropped() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("adam-banner-dead-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (f, log) = (d.join("ffmpeg-dead"), d.join("starts"));
        // Fetches a file, and as a decoder ends at once with nothing.
        let body = format!(
            "#!/bin/sh\nfor last; do :; done\ncase \"$*\" in\n*rawvideo*) echo x >> {};;\n*) head -c 20000 /dev/zero > \"$last\";;\nesac\n",
            log.display()
        );
        std::fs::write(&f, body).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        *TEST_FFMPEG.lock().unwrap() = Some(f);
        let b = Banner::start("https://mvod.itunes.apple.com/dead.m3u8", None).unwrap();
        b.want(64., 32.);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), GIVE_UP as usize);
        *TEST_FFMPEG.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn two_fetches_of_one_loop_write_to_files_of_their_own() {
        let _t = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("adam-banner-two-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("outputs");
        let f = d.join("ffmpeg-log");
        // Writes nothing: each fetch then finds no file to rename and tries no more.
        std::fs::write(&f, format!("#!/bin/sh\nfor last; do :; done\necho \"$last\" >> {}\nexit 1\n", log.display())).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        *TEST_FFMPEG.lock().unwrap() = Some(f);
        for _ in 0..2 {
            assert!(fetch("https://mvod.itunes.apple.com/two.m3u8", None).is_none());
        }
        let outputs = std::fs::read_to_string(&log).unwrap();
        let outputs: Vec<&str> = outputs.lines().collect();
        assert_eq!(outputs.len(), 2);
        assert_ne!(outputs[0], outputs[1]);
        *TEST_FFMPEG.lock().unwrap() = None;
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_card_takes_the_smallest_h264_rendition_that_covers_it() {
        let v = |codec: &str, size: &str| {
            format!("#EXT-X-STREAM-INF:CODECS=\"{codec}\",RESOLUTION={size},X=1\nhttps://mvod.itunes.apple.com/{codec}-{size}\n")
        };
        let master = [v("avc1", "768x768"), v("hvc1", "600x600"), v("avc1", "360x360"), v("avc1", "1080x1080")].concat();
        let end = |w| rendition(&master, w, w, false).map(|u| u.rsplit('/').next().unwrap());
        assert_eq!(end(600), Some("avc1-768x768"));
        assert_eq!(end(300), Some("avc1-360x360"));
        assert_eq!(end(4000), Some("avc1-1080x1080"));
        assert_eq!(rendition("#EXTM3U\n#EXTINF:4,\nseg.mp4\n", 1, 1, false), None);
    }

    #[test]
    fn the_cards_on_screen_are_the_ones_drawn_lately_in_drawing_order() {
        // (The pages drawn by other tests report cards too: this one looks at its own.)
        drew();
        report("t-b", "https://mvod.itunes.apple.com/b", None, (10., 10.));
        report("t-a", "https://mvod.itunes.apple.com/a", Some((4, 4)), (20., 20.));
        report("t-b", "https://mvod.itunes.apple.com/b", None, (30., 30.));
        let v: Vec<Seen> = visible(Duration::from_secs(5))
            .unwrap()
            .into_iter()
            .filter(|s| s.key.starts_with("t-"))
            .collect();
        assert_eq!(v.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["t-a", "t-b"], "the last drawn comes last");
        assert_eq!(v[1].size, (30., 30.), "a card seen again has its newest size");
        assert_eq!(v[0].proxy, Some((4, 4)));
        SEEN.lock().unwrap().retain(|s| !s.key.starts_with("t-"));
    }
}

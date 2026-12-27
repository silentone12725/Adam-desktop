//! Music-video playback for a native client: the sound goes through the same direct player as a song (decoded AAC), and the
//! picture is decoded in software by FFmpeg into frames a UI polls with [`Mv::frame_at`] at the sound's position.
//!
//! ```text
//! session audio stream -> LiveBuffer -> AacStream -> direct player (the clock)
//! session video stream -> ffmpeg (H.264 -> yuv4mpeg, scaled) -> BGRA frames -> bounded queue <- frame_at(position)
//! ```

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use bad_apple_core::context::{Canceller, Context};
use bad_apple_core::pipeline::{self, StreamKind};
use bad_apple_playback::OpenRequest;
use bad_apple_streams::aacstream::radio::LiveBuffer;

use crate::captions::{Caption, Captions, Channel};
use crate::engine::Engine;
use crate::mvbuf::{Buffer, Filler, Progress, Times};

/// Frames kept ready ahead of the position (about two seconds at 30 fps).
const QUEUE_FRAMES: usize = 60;
/// Electron's thresholds for the picture downloaded ahead of the sound: what it takes to start (`MV_START_LEAD`), what is
/// too little to go on with (`BUF_LOW`), what it takes to go on again (`BUF_HIGH`), and after a seek (`SEEK_PRE_BUF`).
const START_LEAD_MS: i64 = 3_000;
const LOW_LEAD_MS: i64 = 2_000;
const HIGH_LEAD_MS: i64 = 10_000;
const SEEK_LEAD_MS: i64 = 400;
/// The decoded pictures past the sound it takes to go on from a wait. With only the present one, a decoder that is just
/// behind has the sound held and let go over and over.
const CUSHION_MS: i64 = 1_000;

/// One decoded picture, 8-bit BGRA, row after row.
#[derive(Clone)]
pub struct MvFrame {
    pub width: u32,
    pub height: u32,
    /// When it is to be shown, in ms from the start of the video.
    pub pts_ms: i64,
    pub bgra: Arc<Vec<u8>>,
}

/// What a started video is.
#[derive(Clone, Debug, PartialEq)]
pub struct MvInfo {
    pub session_id: String,
    pub duration_ms: i64,
    /// The picture heights the video is offered in; empty when it comes as one plain file.
    pub heights: Vec<i32>,
}

/// What to play.
#[derive(Clone, Debug, Default)]
pub struct MvRequest {
    pub asset_id: String,
    pub storefront: String,
    pub token: String,
    pub media_user_token: String,
    /// The tallest picture decoded (0: 720). The stream asked of Apple is capped the same.
    pub max_height: i32,
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<MvFrame>,
    done: bool,
    err: Option<String>,
    /// Bumped on each restart: a decoder of an older run must not write into the queue.
    run: u64,
}

pub(crate) struct Shared {
    q: Mutex<Queue>,
    cv: Condvar,
    progress: Progress,
    captions: Captions,
}

/// A running video. Dropping it stops everything.
pub struct Mv {
    engine: Arc<Engine>,
    info: MvInfo,
    max_height: i32,
    shared: Arc<Shared>,
    cancel: Arc<Canceller>,
    ctx: Context,
    video: Mutex<Option<VideoRun>>,
    hold: Arc<Hold>,
    /// An uploaded video's file: both streams come from it through FFmpeg and no session is open.
    /// An uploaded video: its file, and the picture track when it has one.
    url: Option<(
        Arc<crate::progressive::RangeFile>,
        Option<Arc<crate::progressive::Track>>,
    )>,
    /// A video file from disk, which FFmpeg reads itself.
    file: Mutex<Option<PictureCommand>>,
    /// The sound goes through this: its speed and its source can change as it plays. The pictures' times and every time
    /// asked of or given by this player are the video's own, at any speed.
    tape: Arc<bad_apple_player::TapeControl>,
}

/// The FFmpeg command that writes a file's picture as yuv4mpeg from `start_ms`, using the video chip when `hardware`.
/// `None` when the file has no picture.
/// How far ahead of what is heard a changed picture takes over.
const PICTURE_SWAP_MS: i64 = 700;

pub type PictureCommand = Arc<dyn Fn(i64, bool) -> Option<std::process::Command> + Send + Sync>;

/// Why the sound is paused: the viewer asked, or it waits for the picture.
#[derive(Default)]
struct Hold {
    user: AtomicBool,
    buffering: AtomicBool,
    stopped: AtomicBool,
    /// The lead it takes to go on from the wait there is now.
    want_ms: AtomicI64,
    /// The lead has reached the low mark since the sound last stopped, so falling below it counts. A seek goes on with
    /// much less than that, and must not be stopped again at once.
    armed: AtomicBool,
}

/// What to do with the sound: `Some(true)` hold it, `Some(false)` let it go. `lead_ms` is the download past the sound
/// (`None`: it is all here). A frame for the present moment is needed to play, and a cushion of them to go on again.
fn gate(q: &Queue, pos_ms: i64, lead_ms: Option<i64>, buffering: bool, want_ms: i64, armed: bool) -> Option<bool> {
    let low = if armed { LOW_LEAD_MS } else { SEEK_LEAD_MS / 2 };
    let last = q.frames.back().map(|f| f.pts_ms);
    let over = q.done || q.err.is_some();
    let drawn = over || last.is_some_and(|p| p >= pos_ms);
    if buffering {
        // A full queue is all the cushion there can be.
        let cushioned = q.frames.len() >= QUEUE_FRAMES || last.is_some_and(|p| p >= pos_ms + want_ms.min(CUSHION_MS));
        (over || (cushioned && lead_ms.is_none_or(|l| l >= want_ms))).then_some(false)
    } else {
        (!over && (!drawn || lead_ms.is_some_and(|l| l < low))).then_some(true)
    }
}

/// Keeps the sound with the picture, by Electron's rules.
fn run_gate(engine: &Engine, id: &str, shared: &Shared, hold: &Hold, tape: &bad_apple_player::TapeControl) {
    while !hold.stopped.load(Ordering::SeqCst) && engine.direct.owns(id) {
        if let Some(t) = engine.direct.time() {
            let pos = tape.media_ms(t["posMs"].as_i64().unwrap_or(0));
            let progress = &shared.progress;
            progress.pos_ms.store(pos, Ordering::SeqCst);
            let lead =
                (!progress.complete.load(Ordering::SeqCst)).then(|| progress.end_ms.load(Ordering::SeqCst) - pos);
            let buffering = hold.buffering.load(Ordering::SeqCst);
            let want = hold.want_ms.load(Ordering::SeqCst);
            if !buffering && lead.is_none_or(|l| l >= LOW_LEAD_MS) {
                hold.armed.store(true, Ordering::SeqCst);
            }
            let change = gate(
                &shared.q.lock().unwrap_or_else(|e| e.into_inner()),
                pos,
                lead,
                buffering,
                want,
                hold.armed.load(Ordering::SeqCst),
            );
            match change {
                Some(true) if !hold.user.load(Ordering::SeqCst) => {
                    hold.want_ms.store(HIGH_LEAD_MS, Ordering::SeqCst);
                    hold.armed.store(false, Ordering::SeqCst);
                    hold.buffering.store(true, Ordering::SeqCst);
                    engine.direct.pause();
                }
                Some(false) => {
                    hold.buffering.store(false, Ordering::SeqCst);
                    if !hold.user.load(Ordering::SeqCst) {
                        engine.direct.resume();
                    }
                }
                // A seek or a track still opening can start the sound again while it waits.
                None if buffering && t["state"] == "playing" => {
                    engine.direct.pause();
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct VideoRun {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
}

impl VideoRun {
    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(c) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = c.kill();
        }
    }
}

pub(crate) fn ffmpeg() -> String {
    std::env::var("ADAM_FFMPEG")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "ffmpeg".to_owned())
}

impl Mv {
    /// Opens the video's session, starts its sound on the direct player and its picture in the decoder.
    pub fn start(e: &Arc<Engine>, req: &MvRequest) -> Result<Mv, String> {
        if !(e.direct.supported() && e.direct.enabled()) {
            return Err("no direct audio output".into());
        }
        let pm = e.pm.clone().ok_or("playback unavailable")?;
        if req.token.is_empty() || req.media_user_token.is_empty() {
            return Err("not authenticated: a developer token and a Music-User-Token are needed".into());
        }
        e.set_token(&req.token);
        e.set_music_user_token(&req.media_user_token);
        let max_height = if req.max_height > 0 { req.max_height } else { 720 };
        let (ctx, cancel) = e.shutdown_ctx.with_cancel();
        let cancel = Arc::new(cancel);
        let sess = pm
            .open(
                &ctx,
                &OpenRequest {
                    asset_id: req.asset_id.clone(),
                    storefront: if req.storefront.is_empty() {
                        e.storefront()
                    } else {
                        req.storefront.clone()
                    },
                    token: req.token.clone(),
                    mut_: req.media_user_token.clone(),
                    language: "en-US".into(),
                    video: true,
                    mv_max_height: max_height,
                    ..Default::default()
                },
            )
            .map_err(|err| format!("opening the video: {err}"))?;
        if !sess.capabilities.video || !sess.capabilities.audio {
            pm.release(&sess.id);
            return Err("this video has no audio or no picture stream".into());
        }
        let id = sess.id.clone();

        // The sound: the audio stream is written into a buffer the player reads while it arrives.
        let buf = LiveBuffer::new(true);
        {
            let (pm, ctx, id, buf) = (pm.clone(), ctx.clone(), id.clone(), buf.clone());
            std::thread::Builder::new()
                .name("adam-mv-audio".into())
                .spawn(move || {
                    let mut w = buf.writer(ctx.clone());
                    let r = pm.stream(&ctx, &id, StreamKind::Audio, &mut w);
                    buf.finish(if ctx.err().is_some() {
                        None
                    } else {
                        r.err().map(|e| e.to_string())
                    });
                })
                .map_err(|e| e.to_string())?;
        }
        let abort: bad_apple_player::AbortFn = {
            let (buf, cancel) = (buf.clone(), cancel.clone());
            Arc::new(move || {
                buf.finish(None);
                cancel.cancel();
            })
        };
        let track = e.direct.prepare("aac", Box::new(buf.reader()), abort).map_err(|r| {
            cancel.cancel();
            pm.release(&id);
            format!("the video's sound: {r}")
        })?;
        let (track, tape) = bad_apple_player::tape(track, 100);
        e.direct.begin_shared(&id, track, 0, sess.duration_ms).map_err(|r| {
            cancel.cancel();
            pm.release(&id);
            format!("the audio output: {r}")
        })?;

        let mv = Mv {
            engine: e.clone(),
            info: MvInfo {
                session_id: id,
                duration_ms: sess.duration_ms,
                heights: sess.video_heights.clone(),
            },
            max_height,
            shared: Arc::new(Shared {
                q: Mutex::new(Queue::default()),
                cv: Condvar::new(),
                progress: Progress::default(),
                captions: Captions::default(),
            }),
            cancel,
            ctx,
            video: Mutex::new(None),
            hold: Arc::default(),
            url: None,
            file: Mutex::new(None),
            tape,
        };
        mv.restart_video(0);
        mv.hold.want_ms.store(START_LEAD_MS, Ordering::SeqCst);
        mv.start_gate()?;
        Ok(mv)
    }

    /// Plays an uploaded video (Apple serves these as plain files, no licence). The file's index gives where each sample lies, so
    /// the sound reaches the direct player and the picture the decoder as fragments read by range (`progressive`), with no FFmpeg
    /// copy between; seeking restarts the picture from the group of pictures at the time.
    pub fn start_url(e: &Arc<Engine>, url: &str, duration_ms: i64, max_height: i32) -> Result<Mv, String> {
        if !(e.direct.supported() && e.direct.enabled()) {
            return Err("no direct audio output".into());
        }
        if !url.starts_with("https://") {
            return Err("not a video address".into());
        }
        let max_height = if max_height > 0 { max_height } else { 720 };
        let (ctx, cancel) = e.shutdown_ctx.with_cancel();
        let cancel = Arc::new(cancel);
        let id = format!(
            "uv-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        // The file's own index says where every sample lies; the sound and the picture are read from it by range, no FFmpeg between.
        let file =
            crate::progressive::HttpRange::open(url, &ctx).map(|h| crate::progressive::RangeFile::new(Box::new(h)))?;
        let tracks = crate::progressive::open_tracks(&file)?;
        let pick = |k| tracks.iter().find(|t| t.kind == k).cloned();
        let audio = pick(crate::progressive::Kind::Audio).ok_or("the video has no sound")?;
        let video = pick(crate::progressive::Kind::Video);
        let abort: bad_apple_player::AbortFn = {
            let cancel = cancel.clone();
            Arc::new(move || cancel.cancel())
        };
        let reader = crate::progressive::FragReader::new(file.clone(), audio);
        let track = e.direct.prepare("aac", Box::new(reader), abort).map_err(|r| {
            cancel.cancel();
            format!("the video's sound: {r}")
        })?;
        let (track, tape) = bad_apple_player::tape(track, 100);
        e.direct.begin_shared(&id, track, 0, duration_ms).map_err(|r| {
            cancel.cancel();
            format!("the audio output: {r}")
        })?;
        let mv = Mv {
            engine: e.clone(),
            info: MvInfo {
                session_id: id,
                duration_ms,
                heights: Vec::new(),
            },
            max_height,
            shared: Arc::new(Shared {
                q: Mutex::new(Queue::default()),
                cv: Condvar::new(),
                progress: Progress::default(),
                captions: Captions::default(),
            }),
            cancel,
            ctx,
            video: Mutex::new(None),
            hold: Arc::default(),
            url: Some((file, video)),
            file: Mutex::new(None),
            tape,
        };
        mv.restart_video(0);
        mv.hold.want_ms.store(START_LEAD_MS, Ordering::SeqCst);
        mv.start_gate()?;
        Ok(mv)
    }

    /// Plays a video file from disk. `track` is its sound, as long as the whole video (silence where the file has none),
    /// which carries the clock; `picture` decodes its picture.
    pub fn start_file(
        e: &Arc<Engine>,
        id: String,
        track: bad_apple_player::Track,
        duration_ms: i64,
        picture: PictureCommand,
        speed: u32,
    ) -> Result<Mv, String> {
        let (ctx, cancel) = e.shutdown_ctx.with_cancel();
        let (track, tape) = bad_apple_player::tape(track, speed);
        e.direct
            .begin_shared(&id, track, 0, duration_ms)
            .map_err(|r| format!("the audio output: {r}"))?;
        let mv = Mv {
            engine: e.clone(),
            info: MvInfo {
                session_id: id,
                duration_ms,
                heights: Vec::new(),
            },
            max_height: 0,
            shared: Arc::new(Shared {
                q: Mutex::new(Queue::default()),
                cv: Condvar::new(),
                progress: Progress::default(),
                captions: Captions::default(),
            }),
            cancel: Arc::new(cancel),
            ctx,
            video: Mutex::new(None),
            hold: Arc::default(),
            url: None,
            file: Mutex::new(Some(picture)),
            tape,
        };
        mv.restart_video(0);
        mv.hold.want_ms.store(START_LEAD_MS, Ordering::SeqCst);
        mv.start_gate()?;
        Ok(mv)
    }

    fn start_gate(&self) -> Result<(), String> {
        let tape = self.tape.clone();
        let (engine, shared, hold, id) = (
            self.engine.clone(),
            self.shared.clone(),
            self.hold.clone(),
            self.info.session_id.clone(),
        );
        std::thread::Builder::new()
            .name("adam-mv-gate".into())
            .spawn(move || run_gate(&engine, &id, &shared, &hold, &tape))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The viewer's pause or play. While the picture is still being waited for, play only takes effect once it is there.
    pub fn set_paused(&self, paused: bool) {
        self.hold.user.store(paused, Ordering::SeqCst);
        if paused {
            self.engine.direct.pause();
        } else if !self.hold.buffering.load(Ordering::SeqCst) {
            self.engine.direct.resume();
        }
    }

    /// True while the sound is held for the picture (and the viewer has not paused).
    pub fn waiting(&self) -> bool {
        self.hold.buffering.load(Ordering::SeqCst) && !self.hold.user.load(Ordering::SeqCst)
    }

    pub fn info(&self) -> &MvInfo {
        &self.info
    }

    /// The picture to show at `pos_ms` of the sound: the latest one due, or the first one while none is due yet. Frames
    /// behind it are let go. `None` until the first frame has been decoded.
    pub fn frame_at(&self, pos_ms: i64) -> Option<MvFrame> {
        let mut q = self.shared.q.lock().unwrap_or_else(|e| e.into_inner());
        while q.frames.len() >= 2 && q.frames[1].pts_ms <= pos_ms {
            q.frames.pop_front();
            self.shared.cv.notify_all();
        }
        // While it waits, what is still catching up to the sound is not shown: the last picture stays up.
        let waiting = self.hold.buffering.load(Ordering::SeqCst);
        q.frames
            .front()
            .filter(|f| !waiting || f.pts_ms >= pos_ms - 100)
            .cloned()
    }

    /// Why the picture stopped, when it ended with a failure.
    /// The closed caption of `channel` on screen at `pos_ms`, in a video that carries them.
    pub fn caption(&self, channel: Channel, pos_ms: i64) -> Option<Caption> {
        self.shared.captions.at(channel, pos_ms)
    }

    /// The caption channels read so far.
    pub fn caption_channels(&self) -> Vec<Channel> {
        self.shared.captions.channels()
    }

    /// Reads the captions of a video from disk: `remux` writes its picture stream as fragmented MP4, the first picture
    /// being `base_ms` into the video. It ends by itself, or with the video.
    pub fn read_captions(&self, mut remux: std::process::Command, base_ms: i64) {
        let (shared, hold) = (self.shared.clone(), self.hold.clone());
        let _ = std::thread::Builder::new()
            .name("adam-file-captions".into())
            .spawn(move || {
                let Ok(mut child) = remux.spawn() else { return };
                let Some(mut out) = child.stdout.take() else { return };
                let (mut reader, mut piece) = (crate::captions::Reader::default(), vec![0; 256 << 10]);
                while !hold.stopped.load(Ordering::SeqCst) {
                    match std::io::Read::read(&mut out, &mut piece) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => reader.feed(&piece[..n], base_ms, &shared.captions),
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            });
    }

    pub fn error(&self) -> Option<String> {
        self.shared.q.lock().unwrap_or_else(|e| e.into_inner()).err.clone()
    }

    /// Moves the picture to `pos_ms` (the sound is moved through the player; see [`Direct::seek`](crate::direct::Direct::seek)).
    pub fn seek(&self, pos_ms: i64) {
        self.restart_video(pos_ms.max(0));
    }

    /// The video's time for a time of the sound's player.
    pub fn media_ms(&self, played_ms: i64) -> i64 {
        self.tape.media_ms(played_ms)
    }

    /// Plays on at `percent` of normal speed (50 to 200), without stopping.
    pub fn set_speed(&self, percent: u32) {
        self.tape.set_speed(percent);
    }

    /// Changes the sound's speed or source.
    pub fn tape(&self) -> Arc<bad_apple_player::TapeControl> {
        self.tape.clone()
    }

    fn picture(&self) -> Option<PictureCommand> {
        self.file.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Changes how a file's picture is decoded (subtitles drawn in, or not) while it plays at `pos_ms`: what is queued
    /// shortly ahead is still shown, and the new decoder carries on from there.
    pub fn set_picture(&self, picture: PictureCommand, pos_ms: i64) {
        *self.file.lock().unwrap_or_else(|e| e.into_inner()) = Some(picture.clone());
        let paused = self.hold.user.load(Ordering::SeqCst);
        // Long enough for the decoder to start; paused, nothing moves and the change shows at once.
        let from = if paused { pos_ms } else { pos_ms + PICTURE_SWAP_MS };
        let mut slot = self.video.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = slot.take() {
            v.stop();
        }
        let run = {
            let mut q = self.shared.q.lock().unwrap_or_else(|e| e.into_inner());
            q.run += 1;
            if paused {
                q.frames.clear();
            } else {
                q.frames.retain(|f| f.pts_ms < from - 100);
            }
            q.done = false;
            q.err = None;
            q.run
        };
        self.shared.cv.notify_all();
        self.shared.progress.from_ms.store(from, Ordering::SeqCst);
        let (stop, child) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        *slot = Some(VideoRun {
            stop: stop.clone(),
            child: child.clone(),
        });
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name("adam-file-video".into())
            .spawn(move || {
                let r = decode_file(&picture, from, &shared, run, &stop, &child);
                finish_decode(&shared, run, &stop, r);
            });
    }

    /// Stops the sound, the picture and the session.
    pub fn stop(&self) {
        self.hold.stopped.store(true, Ordering::SeqCst);
        if let Some(v) = self.video.lock().unwrap_or_else(|e| e.into_inner()).take() {
            v.stop();
        }
        self.cancel.cancel();
        self.engine.direct.stop();
        if self.url.is_none()
            && self.picture().is_none()
            && let Some(pm) = &self.engine.pm
        {
            pm.release(&self.info.session_id);
        }
    }

    fn restart_video(&self, start_ms: i64) {
        let mut slot = self.video.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = slot.take() {
            v.stop();
        }
        let run = {
            let mut q = self.shared.q.lock().unwrap_or_else(|e| e.into_inner());
            q.run += 1;
            q.frames.clear();
            q.done = false;
            q.err = None;
            q.run
        };
        self.shared.cv.notify_all();
        self.hold.want_ms.store(SEEK_LEAD_MS, Ordering::SeqCst);
        self.hold.armed.store(false, Ordering::SeqCst);
        self.hold.buffering.store(true, Ordering::SeqCst);
        self.engine.direct.pause();
        self.shared.progress.pos_ms.store(start_ms, Ordering::SeqCst);
        self.shared.progress.from_ms.store(start_ms, Ordering::SeqCst);
        self.shared.progress.end_ms.store(start_ms, Ordering::SeqCst);
        self.shared.progress.complete.store(false, Ordering::SeqCst);
        let (stop, child) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        *slot = Some(VideoRun {
            stop: stop.clone(),
            child: child.clone(),
        });
        if let Some(picture) = self.picture() {
            // All of the file is here: nothing to wait for but the decoder.
            self.shared.progress.complete.store(true, Ordering::SeqCst);
            let shared = self.shared.clone();
            let _ = std::thread::Builder::new()
                .name("adam-file-video".into())
                .spawn(move || {
                    let r = decode_file(&picture, start_ms, &shared, run, &stop, &child);
                    finish_decode(&shared, run, &stop, r);
                });
            return;
        }
        let url = self.url.clone();
        // An uploaded video has no session: its picture is read from its file.
        if let Some((file, video)) = url {
            if let Some(video) = video {
                self.restart_url_video(file, video, start_ms, run, stop, child);
            } else {
                // Sound only: there is no picture to wait for.
                self.shared.q.lock().unwrap_or_else(|e| e.into_inner()).done = true;
            }
            return;
        }
        let Some(pm) = self.engine.pm.clone() else { return };
        let (ctx, id, max_h, shared) = (
            self.ctx.clone(),
            self.info.session_id.clone(),
            self.max_height,
            self.shared.clone(),
        );
        let feed = move |w: &mut dyn Write, set_base: &dyn Fn(i64)| -> Result<(), String> {
            if start_ms <= 0 {
                return pm.stream(&ctx, &id, StreamKind::Video, w).map_err(|e| e.to_string());
            }
            let sec = start_ms as f64 / 1000.0;
            let mut c = ctx.clone();
            let mut actual = sec;
            if let Some(a) = pm.get_seek_start(&id, StreamKind::Video, sec) {
                actual = a;
                c = pipeline::context_with_actual_start(&c, a);
                c = pipeline::context_with_seek_target(&c, sec);
            }
            set_base((actual * 1000.0) as i64);
            pm.stream_from(&c, &id, StreamKind::Video, sec, w)
                .map(|_| ())
                .map_err(|e| e.to_string())
        };
        let _ = std::thread::Builder::new().name("adam-mv-video".into()).spawn(move || {
            let r = decode_video(feed, max_h, &shared, run, &stop, &child);
            finish_decode(&shared, run, &stop, r);
        });
    }
}

impl Mv {
    fn restart_url_video(
        &self,
        file: Arc<crate::progressive::RangeFile>,
        video: Arc<crate::progressive::Track>,
        start_ms: i64,
        run: u64,
        stop: Arc<AtomicBool>,
        child: Arc<Mutex<Option<std::process::Child>>>,
    ) {
        let (max_h, shared, flag) = (self.max_height, self.shared.clone(), stop.clone());
        // From the group of pictures at or before the time; the frames before it are let go as the sound catches up.
        let feed = move |w: &mut dyn Write, set_base: &dyn Fn(i64)| -> Result<(), String> {
            let mut r = crate::progressive::FragReader::new(file, video);
            let from = r.fragment_at(start_ms.max(0));
            set_base(r.fragment_ms(from));
            r.write_from(from, w, &|| flag.load(Ordering::SeqCst))
                .map_err(|e| e.to_string())
        };
        let _ = std::thread::Builder::new().name("adam-uv-video".into()).spawn(move || {
            let r = decode_video(feed, max_h, &shared, run, &stop, &child);
            finish_decode(&shared, run, &stop, r);
        });
    }
}

impl Drop for Mv {
    fn drop(&mut self) {
        self.hold.stopped.store(true, Ordering::SeqCst);
        if let Some(v) = self.video.lock().unwrap_or_else(|e| e.into_inner()).take() {
            v.stop();
        }
        self.cancel.cancel();
    }
}

/// The end of a decoder's run: no more pictures, and why if it failed.
fn finish_decode(shared: &Shared, run: u64, stop: &AtomicBool, r: Result<(), String>) {
    let mut q = shared.q.lock().unwrap_or_else(|e| e.into_inner());
    if q.run == run {
        q.done = true;
        if let Err(e) = r
            && !stop.load(Ordering::SeqCst)
        {
            q.err = Some(e);
        }
    }
    shared.cv.notify_all();
}

/// Decodes a file's picture from `start_ms`, on the video chip if there is one, in software if the chip gives nothing.
fn decode_file(
    picture: &PictureCommand,
    start_ms: i64,
    shared: &Arc<Shared>,
    run: u64,
    stop: &Arc<AtomicBool>,
    child_slot: &Arc<Mutex<Option<std::process::Child>>>,
) -> Result<(), String> {
    let base = Arc::new(Mutex::new(start_ms));
    let once = |hardware: bool| -> Result<(), String> {
        // No picture in the file: the sound alone.
        let Some(mut cmd) = picture(start_ms, hardware) else {
            return Ok(());
        };
        let mut child = cmd.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
        let stdout = child.stdout.take().ok_or("ffmpeg stdio")?;
        *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
        // A stop that came before the process was in the slot did not reach it.
        let r = if stop.load(Ordering::SeqCst) {
            Ok(())
        } else {
            read_frames(BufReader::with_capacity(1 << 20, stdout), shared, run, stop, &base)
        };
        let status = child_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|mut c| {
                let _ = c.kill();
                c.wait()
            });
        // Past the last picture FFmpeg ends well and writes nothing: the picture before stays up.
        match r {
            Err(_) if status.is_some_and(|s| s.is_ok_and(|s| s.success())) => Ok(()),
            r => r,
        }
    };
    if crate::vaapi::device().is_none() {
        return once(false);
    }
    once(true).or_else(|e| {
        if stop.load(Ordering::SeqCst) {
            Err(e)
        } else {
            once(false)
        }
    })
}

/// Runs FFmpeg over the bytes `feed` writes (an fMP4 with H.264) and queues the frames it decodes. `feed` returns the video
/// time (ms) its first frame belongs to through the second argument, before it writes.
pub(crate) fn decode_video(
    feed: impl FnOnce(&mut dyn Write, &dyn Fn(i64)) -> Result<(), String> + Send + 'static,
    max_height: i32,
    shared: &Arc<Shared>,
    run: u64,
    stop: &Arc<AtomicBool>,
    child_slot: &Arc<Mutex<Option<std::process::Child>>>,
) -> Result<(), String> {
    let va = crate::vaapi::device();
    let scale = match va {
        Some(_) => format!(
            "{},scale_vaapi=w=-2:h=min({max_height}\\,ih):format=nv12,hwdownload,format=nv12",
            crate::vaapi::TO_CHIP
        ),
        None => format!("scale=-2:min({max_height}\\,ih)"),
    };
    let mut child = bad_apple_appdir::command(ffmpeg())
        .args(["-hide_banner", "-loglevel", "error"])
        .args(va.iter().flat_map(|d| crate::vaapi::input_args(d)))
        .args(["-fflags", "+genpts", "-i", "pipe:0", "-map", "0:v:0"])
        .args([
            "-vf",
            &scale,
            "-pix_fmt",
            "yuv420p",
            "-fps_mode",
            "passthrough",
            "-f",
            "yuv4mpegpipe",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("ffmpeg stdio".into());
    };
    *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    let base = Arc::new(Mutex::new(0i64));
    // The download fills the buffer as fast as it arrives; the decoder is fed from it at its own pace.
    let buffer = Arc::new(Buffer::default());
    let pump = {
        let (buffer, stop) = (buffer.clone(), stop.clone());
        std::thread::spawn(move || {
            buffer.pump(&mut stdin, &stop);
            drop(stdin);
        })
    };
    let feeder = {
        let (base, buffer, shared, stop) = (base.clone(), buffer.clone(), shared.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut filler = Filler {
                buffer: &buffer,
                progress: &shared.progress,
                stop: &stop,
                base_ms: &base,
                times: Times::default(),
                captions: Default::default(),
                shown: &shared.captions,
            };
            let r = feed(&mut filler, &|b| {
                *base.lock().unwrap_or_else(|e| e.into_inner()) = b;
                shared.progress.end_ms.store(b, Ordering::SeqCst);
            });
            if r.is_ok() && !stop.load(Ordering::SeqCst) {
                shared.progress.complete.store(true, Ordering::SeqCst);
            }
            buffer.close();
            r
        })
    };
    let r = read_frames(BufReader::with_capacity(1 << 20, stdout), shared, run, stop, &base);
    if let Some(c) = child_slot.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let fed = feeder.join().unwrap_or_else(|_| Err("feeder panicked".into()));
    let _ = pump.join();
    r?;
    if !stop.load(Ordering::SeqCst) {
        fed?;
    }
    Ok(())
}

/// The frames of a yuv4mpeg stream, as BGRA, pushed on the queue while there is room.
fn read_frames(
    mut r: impl BufRead,
    shared: &Arc<Shared>,
    run: u64,
    stop: &AtomicBool,
    base_ms: &Arc<Mutex<i64>>,
) -> Result<(), String> {
    let mut head = String::new();
    r.read_line(&mut head).map_err(|e| e.to_string())?;
    if !head.starts_with("YUV4MPEG2") {
        return Err("the picture decoder produced no video".into());
    }
    let (mut w, mut h, mut num, mut den) = (0usize, 0usize, 25f64, 1f64);
    for t in head.split_whitespace().skip(1) {
        let (k, v) = t.split_at(1);
        match k {
            "W" => w = v.parse().unwrap_or(0),
            "H" => h = v.parse().unwrap_or(0),
            "F" => {
                if let Some((a, b)) = v.split_once(':') {
                    num = a.parse().unwrap_or(25.0);
                    den = b.parse().unwrap_or(1.0);
                }
            }
            _ => {}
        }
    }
    if w == 0 || h == 0 || num <= 0.0 {
        return Err("the picture decoder reported no size".into());
    }
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut yuv = vec![0u8; w * h + 2 * cw * ch];
    let mut n = 0u64;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(());
        }
        if !line.starts_with("FRAME") {
            return Err("the picture stream is damaged".into());
        }
        if r.read_exact(&mut yuv).is_err() {
            return Ok(());
        }
        let pts = *base_ms.lock().unwrap_or_else(|e| e.into_inner()) + (n as f64 * 1000.0 * den / num) as i64;
        n += 1;
        // The segment starts before the time asked for: those pictures are decoded but never shown, so not converted.
        if pts + 100 < shared.progress.from_ms.load(Ordering::SeqCst) {
            continue;
        }
        let frame = MvFrame {
            width: w as u32,
            height: h as u32,
            pts_ms: pts,
            bgra: Arc::new(i420_to_bgra(&yuv, w, h)),
        };
        let mut q = shared.q.lock().unwrap_or_else(|e| e.into_inner());
        while q.run == run && q.frames.len() >= QUEUE_FRAMES && !stop.load(Ordering::SeqCst) {
            q = shared
                .cv
                .wait_timeout(q, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if q.run != run || stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        q.frames.push_back(frame);
        shared.cv.notify_all();
    }
}

/// Planar 4:2:0 to BGRA, BT.709 for HD pictures and BT.601 below, limited range.
pub fn i420_to_bgra(yuv: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (yp, rest) = yuv.split_at(w * h);
    let (up, vp) = rest.split_at(cw * ch);
    // (V to R, U to G, V to G, U to B) in 8-bit fixed point
    let (rv, gu, gv, bu) = if h >= 720 {
        (459, 55, 136, 541)
    } else {
        (409, 100, 208, 516)
    };
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let c = 298 * (i32::from(yp[y * w + x]) - 16);
            let u = i32::from(up[(y / 2) * cw + x / 2]) - 128;
            let v = i32::from(vp[(y / 2) * cw + x / 2]) - 128;
            let o = (y * w + x) * 4;
            out[o] = ((c + bu * u + 128) >> 8).clamp(0, 255) as u8;
            out[o + 1] = ((c - gu * u - gv * v + 128) >> 8).clamp(0, 255) as u8;
            out[o + 2] = ((c + rv * v + 128) >> 8).clamp(0, 255) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// Sound for a player that is never heard.
    struct Silence;

    impl bad_apple_player::PcmSource for Silence {
        fn format(&self) -> bad_apple_player::TrackFormat {
            bad_apple_player::TrackFormat {
                rate: 48_000,
                channels: 2,
                bits: 16,
                total_frames: Some(0),
            }
        }

        fn read_block(&mut self, _: &mut Vec<i32>) -> Result<Option<(u64, usize)>, bad_apple_player::SourceError> {
            Ok(None)
        }

        fn seek(&mut self, _: u64) -> Result<(), bad_apple_player::SourceError> {
            Ok(())
        }
    }

    use super::*;
    use std::process::Command;

    #[test]
    fn colours_convert_with_the_limited_range_matrix() {
        // black, white, and a saturated red at 2x2 (SD matrix: height under 720)
        let px = |y: u8, u: u8, v: u8| i420_to_bgra(&[y, y, y, y, u, v], 2, 2)[..4].to_vec();
        assert_eq!(px(16, 128, 128), [0, 0, 0, 255]);
        assert_eq!(px(235, 128, 128), [255, 255, 255, 255]);
        let red = px(81, 90, 240);
        assert!(red[2] > 240 && red[0] < 16 && red[1] < 16, "{red:?}");
    }

    /// A real H.264 clip through FFmpeg: size, count and times of the frames (skipped without FFmpeg).
    #[test]
    fn a_clip_decodes_to_timed_frames_at_the_asked_height() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.mp4");
        let made = Command::new(ffmpeg())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=640x360:rate=25:duration=2",
                "-c:v",
                "libx264",
            ])
            .args([
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-y",
            ])
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("skipped: no ffmpeg with libx264");
            return;
        }
        let bytes = std::fs::read(&path).unwrap();
        let shared = Arc::new(Shared {
            q: Mutex::new(Queue::default()),
            cv: Condvar::new(),
            progress: Progress::default(),
            captions: Captions::default(),
        });
        let (stop, child) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        let s2 = shared.clone();
        let t = std::thread::spawn({
            let (stop, child) = (stop.clone(), child.clone());
            move || {
                decode_video(
                    move |w, base| {
                        base(1_000);
                        w.write_all(&bytes).map_err(|e| e.to_string())
                    },
                    180,
                    &s2,
                    0,
                    &stop,
                    &child,
                )
            }
        });
        t.join().unwrap().expect("decodes");
        let q = shared.q.lock().unwrap();
        assert_eq!(q.frames.len(), 50, "two seconds at 25 fps");
        let (f0, f1, last) = (&q.frames[0], &q.frames[1], q.frames.back().unwrap());
        assert_eq!((f0.width, f0.height), (320, 180), "scaled to the asked height");
        assert_eq!(f0.bgra.len(), 320 * 180 * 4);
        assert_eq!(
            (f0.pts_ms, f1.pts_ms, last.pts_ms),
            (1_000, 1_040, 2_960),
            "times start at the feed's base"
        );
        assert!(f0.bgra.iter().step_by(4).any(|b| *b > 0), "a picture, not black");
    }

    fn frame(pts: i64) -> MvFrame {
        MvFrame {
            width: 2,
            height: 2,
            pts_ms: pts,
            bgra: Arc::new(vec![0; 16]),
        }
    }

    fn mv_with(frames: &[i64]) -> Mv {
        let e = Arc::new(Engine::bare(0));
        let (ctx, cancel) = e.shutdown_ctx.with_cancel();
        let mut q = Queue::default();
        q.frames.extend(frames.iter().map(|p| frame(*p)));
        Mv {
            engine: e,
            info: MvInfo {
                session_id: "s".into(),
                duration_ms: 1000,
                heights: Vec::new(),
            },
            max_height: 720,
            shared: Arc::new(Shared {
                q: Mutex::new(q),
                cv: Condvar::new(),
                progress: Progress::default(),
                captions: Captions::default(),
            }),
            cancel: Arc::new(cancel),
            ctx,
            video: Mutex::new(None),
            hold: Arc::default(),
            url: None,
            file: Mutex::new(None),
            tape: bad_apple_player::tape(bad_apple_player::Track::new(Silence), 100).1,
        }
    }

    #[test]
    fn the_sound_follows_electrons_buffering_rules() {
        let mut q = Queue::default();
        // Nothing decoded: hold, whatever is downloaded.
        assert_eq!(gate(&q, 0, Some(5_000), false, 0, true), Some(true));
        assert_eq!(gate(&q, 0, Some(5_000), true, START_LEAD_MS, true), None);
        q.frames.push_back(frame(0));
        // The present picture alone is not enough to go on: a second of them is.
        assert_eq!(gate(&q, 0, Some(9_000), true, HIGH_LEAD_MS, true), None);
        q.frames.push_back(frame(CUSHION_MS));
        // A start needs its lead; then it plays until the lead runs low.
        assert_eq!(gate(&q, 0, Some(2_900), true, START_LEAD_MS, true), None);
        assert_eq!(gate(&q, 0, Some(3_000), true, START_LEAD_MS, true), Some(false));
        assert_eq!(gate(&q, 0, Some(LOW_LEAD_MS), false, 0, true), None);
        assert_eq!(gate(&q, 0, Some(LOW_LEAD_MS - 1), false, 0, true), Some(true));
        // After running low it takes the high mark, after a seek very little.
        assert_eq!(gate(&q, 0, Some(9_000), true, HIGH_LEAD_MS, true), None);
        assert_eq!(gate(&q, 0, Some(SEEK_LEAD_MS), true, SEEK_LEAD_MS, true), Some(false));
        // Just after a seek the lead is small and growing: only running dry stops it.
        assert_eq!(gate(&q, 0, Some(500), false, 0, false), None);
        assert_eq!(gate(&q, 0, Some(100), false, 0, false), Some(true));
        // All downloaded: no lead to wait for, only the frame.
        assert_eq!(gate(&q, 0, None, true, HIGH_LEAD_MS, true), Some(false));
        let past = CUSHION_MS + 40;
        assert_eq!(gate(&q, past, None, false, 0, true), Some(true));
        // The last frames of the video are not waited behind.
        q.done = true;
        assert_eq!(gate(&q, past, Some(0), false, 0, true), None);
    }

    #[test]
    fn the_picture_is_the_latest_one_due_and_older_ones_are_let_go() {
        let mv = mv_with(&[0, 40, 80, 120]);
        assert_eq!(mv.frame_at(-5).unwrap().pts_ms, 0, "none due yet: the first");
        assert_eq!(mv.frame_at(85).unwrap().pts_ms, 80);
        assert_eq!(mv.shared.q.lock().unwrap().frames.len(), 2, "0 and 40 were dropped");
        assert_eq!(mv.frame_at(10_000).unwrap().pts_ms, 120, "the last one stays");
        assert_eq!(mv.shared.q.lock().unwrap().frames.len(), 1);
    }

    #[test]
    fn no_frame_before_the_first_is_decoded_and_errors_are_reported() {
        let mv = mv_with(&[]);
        assert!(mv.frame_at(0).is_none());
        assert_eq!(mv.error(), None);
        mv.shared.q.lock().unwrap().err = Some("ffmpeg exited".into());
        assert_eq!(mv.error().as_deref(), Some("ffmpeg exited"));
    }

    #[test]
    fn a_seek_clears_the_queue_and_starts_a_new_run() {
        let mv = mv_with(&[0, 40]);
        mv.shared.q.lock().unwrap().err = Some("old".into());
        mv.seek(-50);
        let q = mv.shared.q.lock().unwrap();
        assert!(q.frames.is_empty());
        assert_eq!((q.run, q.err.clone(), q.done), (1, None, false));
        drop(q);
        mv.seek(90_000);
        assert_eq!(mv.shared.q.lock().unwrap().run, 2, "each seek is a new run");
    }

    #[test]
    fn a_picture_of_odd_size_converts_without_reading_past_the_planes() {
        // 3x3: chroma planes are 2x2
        let mut yuv = vec![16u8; 9];
        yuv.extend([128u8; 8]);
        let out = i420_to_bgra(&yuv, 3, 3);
        assert_eq!(out.len(), 36);
        assert!(out.chunks(4).all(|p| p == [0, 0, 0, 255]));
    }
}

//! Sound decoded by an FFmpeg process, read from its output pipe.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};

use bad_apple_player::{AbortFn, PcmSource, SourceError, TrackFormat};

use crate::Open;
use crate::probe::{MediaInfo, ffmpeg, input};

/// Frames asked of the pipe at a time.
const BLOCK: usize = 4096;
/// How far before the target the input seek aims: some containers land later than asked.
const PREROLL_US: i64 = 10_000_000;

/// The running process, shared with the abort handle.
#[derive(Default)]
struct Running {
    child: Option<Child>,
    aborted: bool,
}

impl Running {
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill();
    }
}

pub struct FfmpegSource {
    path: PathBuf,
    stream: u32,
    format: TrackFormat,
    speed: u32,
    /// Lossless in the file and untouched here.
    pub(crate) lossless: bool,
    /// Media time of frame 0, the origin of media time, and the container's start.
    start_us: i64,
    origin_us: i64,
    format_start_us: i64,
    out: Option<ChildStdout>,
    running: Arc<Mutex<Running>>,
    /// The frame the next block starts at.
    next: u64,
}

impl FfmpegSource {
    pub fn open(path: &Path, info: &MediaInfo, open: Open) -> Result<FfmpegSource, String> {
        let s = info.audio(open.stream).ok_or("the file has no such sound stream")?;
        if s.rate == 0 || s.channels == 0 {
            return Err("the sound stream has no rate or channels".into());
        }
        // A lossy stream has no depth of its own: 16 bits, as the AAC path plays it.
        let bits = match s.bits {
            0 => 16,
            b => b,
        };
        let left = u128::try_from(info.duration_us - open.start_us).unwrap_or(0);
        let mut src = FfmpegSource {
            path: path.to_owned(),
            stream: s.index,
            format: TrackFormat {
                rate: s.rate,
                channels: s.channels,
                bits,
                // A guess from the container's length; `None` when it does not say.
                total_frames: (info.duration_us > 0)
                    .then(|| (left * u128::from(s.rate) / (u128::from(open.speed) * 10_000)) as u64),
            },
            speed: open.speed,
            lossless: s.bits > 0 && open.speed == 100,
            start_us: open.start_us.max(0),
            origin_us: info.origin_us,
            format_start_us: info.format_start_us,
            out: None,
            running: Arc::default(),
            next: 0,
        };
        src.spawn(0)?;
        Ok(src)
    }

    /// Kills the process, which ends a blocked read.
    pub fn abort_fn(&self) -> AbortFn {
        let running = self.running.clone();
        Arc::new(move || {
            let mut r = running.lock().unwrap_or_else(|e| e.into_inner());
            r.aborted = true;
            r.kill();
        })
    }

    /// Starts decoding at output frame `frame`.
    fn spawn(&mut self, frame: u64) -> Result<(), String> {
        let at_media = crate::clock::media_us(self.start_us, frame, self.format.rate, self.speed);
        // The target as the file's own timestamp.
        let at = self.origin_us.saturating_add(at_media);
        let ss = (at - self.format_start_us - PREROLL_US).max(0);
        let secs = |us: i64| format!("{:.6}", us as f64 / 1e6);
        // `asetpts` makes the target 0; `aresample` fills the silence before a stream that starts after it.
        let mut filters = format!(
            "asetpts=PTS-{}/TB,atrim=start=0,aresample={}:async=1:first_pts=0",
            secs(at),
            self.format.rate
        );
        if self.speed != 100 {
            filters.push_str(&format!(",atempo={:.2}", f64::from(self.speed) / 100.0));
        }
        let map: OsString = format!("0:{}", self.stream).into();
        let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
        r.kill();
        if r.aborted {
            return Err("stopped".into());
        }
        let mut child = bad_apple_appdir::command(ffmpeg())
            .args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-copyts"])
            .args(["-ss", &secs(ss), "-i"])
            .arg(input(&self.path))
            .arg("-map")
            .arg(map)
            .args(["-af", &filters])
            .args(["-ac", &self.format.channels.to_string()])
            .args(["-f", "s32le", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        self.out = child.stdout.take();
        r.child = Some(child);
        self.next = frame;
        Ok(())
    }
}

impl PcmSource for FfmpegSource {
    fn format(&self) -> TrackFormat {
        self.format
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        let Some(pipe) = self.out.as_mut() else {
            return Ok(None);
        };
        let frame_bytes = usize::from(self.format.channels) * 4;
        let mut buf = vec![0u8; BLOCK * frame_bytes];
        let mut got = 0;
        while got < buf.len() {
            match pipe.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(SourceError(format!("ffmpeg: {e}"))),
            }
        }
        let frames = got / frame_bytes;
        if frames == 0 {
            self.out = None;
            let mut r = self.running.lock().unwrap_or_else(|e| e.into_inner());
            if r.aborted {
                return Err(SourceError("stopped".into()));
            }
            let status = r.child.take().map(|mut c| c.wait());
            return match status {
                Some(Ok(s)) if !s.success() => Err(SourceError(format!("ffmpeg could not decode the file ({s})"))),
                _ => Ok(None),
            };
        }
        out.extend(
            buf[..frames * frame_bytes]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes(*b)),
        );
        let start = self.next;
        self.next += frames as u64;
        Ok(Some((start, frames)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.spawn(frame).map_err(SourceError)
    }
}

/// Writes the file's embedded cover to `to` (a `.jpg` or `.png` name).
pub fn save_cover(path: &Path, to: &Path) -> Result<(), String> {
    let status = bad_apple_appdir::command(ffmpeg())
        .args(["-nostdin", "-v", "error", "-y", "-protocol_whitelist", "file,pipe"])
        .arg("-i")
        .arg(input(path))
        .args(["-map", "0:v:0", "-frames:v", "1", "-update", "1"])
        .arg(input(to))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("no cover could be read".into())
    }
}

/// Writes one picture of a video (or of a picture file) to `to`, at most 480 wide: the frame `at_us` into it, else the first.
pub fn save_frame(path: &Path, at_us: i64, to: &Path) -> Result<(), String> {
    for at in [at_us.max(0), 0] {
        let status = bad_apple_appdir::command(ffmpeg())
            .args(["-nostdin", "-v", "error", "-y", "-protocol_whitelist", "file,pipe"])
            .args(["-ss", &format!("{}.{:06}", at / 1_000_000, at % 1_000_000)])
            .arg("-i")
            .arg(input(path))
            .args([
                "-map",
                "0:V:0",
                "-frames:v",
                "1",
                "-vf",
                "scale='min(480,iw)':-2",
                "-update",
                "1",
            ])
            .arg(input(to))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("ffmpeg: {e}"))?;
        // A moment past the end ends well and writes nothing.
        if status.success() && to.is_file() {
            return Ok(());
        }
    }
    Err("no frame could be read".into())
}

/// Writes a copy of a picture with nothing to make out in it: cut to 12 dots wide, then spread and blurred.
pub fn save_blurred(from: &Path, to: &Path) -> Result<(), String> {
    let status = bad_apple_appdir::command(ffmpeg())
        .args(["-nostdin", "-v", "error", "-y", "-protocol_whitelist", "file,pipe"])
        .arg("-i")
        .arg(input(from))
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=12:-2,scale=240:-2:flags=bicubic,boxblur=6:2",
            "-update",
            "1",
        ])
        .arg(input(to))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if status.success() && to.is_file() {
        Ok(())
    } else {
        Err("the picture could not be blurred".into())
    }
}

//! A video file: the FFmpeg command that decodes its picture, and a sound source that lasts as long as the file does.
//!
//! Sound and picture share media time (0 is the earliest start of any stream), so both are lined up on it however the file
//! counts its own timestamps. Both run on media time at any speed: the player stretches the sound.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

use bad_apple_player::{AbortFn, PcmSource, SourceError, Track, TrackFormat};

use crate::Open;
use crate::ffmpeg::FfmpegSource;
use crate::probe::{Kind, MediaInfo, ffmpeg, input};
use crate::subtitles::Source;

/// Frames of silence handed out at a time.
const BLOCK: u64 = 4096;
/// Longer than a picture subtitle stays on the screen.
const SUBTITLE_LOOKBACK_US: i64 = 60_000_000;

/// How far before the target the input seek aims. Program and transport streams have no index and can land later than
/// asked, so they get much more; every second of it is decoded and thrown away.
fn preroll_us(path: &Path) -> i64 {
    let rough = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["ts", "m2ts", "mpg", "mpeg"].iter().any(|r| e.eq_ignore_ascii_case(r)));
    if rough { 10_000_000 } else { 1_000_000 }
}
/// The most pictures a second that are decoded.
const MAX_FPS: f64 = 60.0;

/// The sound of a video, padded with silence to the file's length, so that the sound's clock can carry the picture to the
/// end: a video whose sound stops early, or that has none, plays on.
struct Padded {
    inner: Option<FfmpegSource>,
    format: TrackFormat,
    next: u64,
    /// The sound has run out; silence from here.
    ended: bool,
}

impl PcmSource for Padded {
    fn format(&self) -> TrackFormat {
        self.format
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        if !self.ended
            && let Some(inner) = self.inner.as_mut()
        {
            match inner.read_block(out)? {
                Some((start, frames)) => {
                    self.next = start + frames as u64;
                    return Ok(Some((start, frames)));
                }
                None => self.ended = true,
            }
        }
        let left = self.format.total_frames.unwrap_or(0).saturating_sub(self.next);
        let frames = left.min(BLOCK) as usize;
        if frames == 0 {
            return Ok(None);
        }
        out.resize(out.len() + frames * usize::from(self.format.channels), 0);
        let start = self.next;
        self.next += frames as u64;
        Ok(Some((start, frames)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        if let Some(inner) = self.inner.as_mut() {
            inner.seek(frame)?;
        }
        self.next = frame;
        self.ended = false;
        Ok(())
    }
}

/// The player's track for a video's sound, from the start of the file. `open.start_us` is not used.
pub fn video_sound(path: &Path, info: &MediaInfo, open: Open) -> Result<Track, String> {
    let open = Open { start_us: 0, ..open };
    let inner = match info.audio(open.stream) {
        Some(_) => Some(FfmpegSource::open(path, info, open)?),
        None => None,
    };
    let format = inner.as_ref().map_or(
        TrackFormat {
            rate: open.like.map_or(48_000, |l| l.0),
            channels: open.like.map_or(2, |l| l.1),
            bits: 16,
            total_frames: None,
        },
        PcmSource::format,
    );
    let total = u128::try_from(info.duration_us).unwrap_or(0) * u128::from(format.rate) / 1_000_000;
    let abort: Option<AbortFn> = inner.as_ref().map(FfmpegSource::abort_fn);
    let track = Track::new(Padded {
        inner,
        format: TrackFormat {
            total_frames: Some(total as u64),
            ..format
        },
        next: 0,
        ended: false,
    });
    Ok(track.with_abort(abort.unwrap_or_else(|| Arc::new(|| {}))))
}

/// The size a video's picture is decoded to: as it is meant to be seen (pixel shape and rotation applied), no taller than
/// `max_height`, both sides even. `None` when the file has no picture.
pub fn picture_size(info: &MediaInfo, max_height: u32) -> Option<(u32, u32)> {
    let s = info.of(Kind::Video).next().filter(|s| s.width > 0 && s.height > 0)?;
    let (mut w, mut h) = (f64::from(s.width) * s.sar, f64::from(s.height));
    if s.rotation.rem_euclid(180) == 90 {
        std::mem::swap(&mut w, &mut h);
    }
    let shrink = (f64::from(max_height) / h).min(1.0);
    // A damaged file's pixel shape can be in the billions: no side is asked for beyond any screen's.
    let even = |v: f64| ((v / 2.0).round().min(8192.0) as u32 * 2).max(2);
    Some((even(w * shrink), even(h * shrink)))
}

/// How the video chip is used: the options before `-i`, and the filters that put a picture on it.
pub struct Hardware {
    pub input: Vec<String>,
    pub upload: String,
}

/// What to decode of a picture.
pub struct Picture<'a> {
    /// Media time of the first picture wanted.
    pub at_us: i64,
    pub max_height: u32,
    pub hardware: Option<&'a Hardware>,
    /// Subtitles drawn into the video.
    pub burn: Option<&'a Burn>,
}

/// Subtitles that are part of the picture.
#[derive(Debug, Clone, PartialEq)]
pub enum Burn {
    /// A stream of pictures (Blu-ray and DVD), by its index.
    Pictures(u32),
    /// Styled (ASS) text in the authored fonts, colours and places, shown `offset_ms` later than written.
    Styled { source: Source, offset_ms: i64 },
}

/// A file name as the value of a filter's option: escaped once for the option and once for the filter graph.
fn filter_path(path: &Path) -> String {
    let escape = |text: &str, special: &str| {
        text.chars()
            .flat_map(|c| special.contains(c).then_some('\\').into_iter().chain([c]))
            .collect::<String>()
    };
    escape(&escape(&path.to_string_lossy(), "\\':"), "\\'[],;")
}

/// The filter that draws styled text, on frames still carrying the file's own times.
fn styled(path: &Path, info: &MediaInfo, source: &Source, offset_ms: i64) -> String {
    let secs = |us: i64| format!("{:.6}", us as f64 / 1e6);
    // Where the subtitles' time 0 is on the file's clock: a file beside the video counts from the video's start.
    let (file, stream, zero) = match source {
        Source::Stream(index) => {
            let n = info.of(Kind::Subtitle).position(|s| s.index == *index).unwrap_or(0);
            (path, format!(":si={n}"), 0)
        }
        Source::File(file) => (file.as_path(), String::new(), info.origin_us),
    };
    let shift = zero.saturating_add(offset_ms.saturating_mul(1000));
    format!(
        "setpts=PTS-({})/TB,subtitles=filename={}{stream},setpts=PTS+({})/TB,",
        secs(shift),
        filter_path(file),
        secs(shift)
    )
}

/// FFmpeg copying the picture stream, undecoded, to its output as fragmented MP4, for the closed captions inside it;
/// with how far into the video the picture starts (ms). `None` for pictures that do not carry captions.
pub fn captions_command(path: &Path, info: &MediaInfo) -> Option<(Command, i64)> {
    let s = info.of(Kind::Video).next()?;
    if !matches!(s.codec.as_str(), "h264" | "hevc" | "mpeg2video" | "av1") {
        return None;
    }
    let mut cmd = bad_apple_appdir::command(ffmpeg());
    cmd.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-i"])
        .arg(input(path))
        .args(["-map", "0:v:0", "-c", "copy", "-f", "mp4"])
        .args(["-movflags", "frag_keyframe+empty_moov+default_base_moof", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Some((cmd, ((s.start_us - info.origin_us) / 1000).max(0)))
}

/// FFmpeg writing the picture to its output as yuv4mpeg at a constant rate, the first frame being the one for `at_us`.
/// `None` when the file has no picture.
pub fn picture_command(path: &Path, info: &MediaInfo, p: &Picture<'_>) -> Option<Command> {
    let s = info.of(Kind::Video).next()?;
    let (w, h) = picture_size(info, p.max_height)?;
    let secs = |us: i64| format!("{:.6}", us as f64 / 1e6);
    let at = info.origin_us.saturating_add(p.at_us.max(0));
    let ss = (at - info.format_start_us - preroll_us(path)).max(0);
    let fps = (if s.fps > 0.0 { s.fps } else { 25.0 }).min(MAX_FPS);
    // A picture that starts after the time wanted is preceded by black for the gap.
    let gap = s.start_us - at;
    let zero = if gap > 0 {
        "PTS-STARTPTS".to_owned()
    } else {
        format!("PTS-{}/TB", secs(at))
    };
    let mut filters = format!("setpts={zero},fps={fps:.6}:start_time=0");
    if let Some(Burn::Styled { source, offset_ms }) = p.burn {
        filters.insert_str(0, &styled(path, info, source, *offset_ms));
    }
    // The chip does not turn a picture round, FFmpeg's own step does; and it draws no subtitles.
    let hardware = p.hardware.filter(|_| s.rotation == 0 && p.burn.is_none());
    match hardware {
        Some(va) => filters.push_str(&format!(
            ",{},scale_vaapi=w={w}:h={h}:format=nv12,hwdownload,format=nv12",
            va.upload
        )),
        None => filters.push_str(&format!(",scale={w}:{h}")),
    }
    if gap > 0 {
        filters.push_str(&format!(",tpad=start_duration={}:color=black", secs(gap)));
    }
    let mut cmd = bad_apple_appdir::command(ffmpeg());
    cmd.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-copyts"]);
    if let Some(va) = hardware {
        cmd.args(&va.input);
    }
    cmd.args(["-ss", &secs(ss), "-i"]).arg(input(path));
    let overlay = match p.burn {
        Some(Burn::Pictures(sub)) => Some(*sub),
        _ => None,
    };
    match overlay {
        // Both still on the file's own clock here, which is what puts them together. A picture subtitle is one event
        // when it appears and one when it goes: seeking past the first loses it, so its stream is read from earlier
        // by a second input.
        Some(sub) => {
            cmd.args(["-ss", &secs((ss - SUBTITLE_LOOKBACK_US).max(0)), "-i"])
                .arg(input(path));
            let graph = format!("[0:{}][1:{sub}]overlay=eof_action=pass,{filters}[v]", s.index);
            cmd.args(["-filter_complex", &graph, "-map", "[v]"]);
        }
        None => {
            cmd.args(["-map", &format!("0:{}", s.index), "-vf", &filters]);
        }
    }
    cmd.args(["-an", "-sn", "-dn"])
        .args(["-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::Stream;

    #[test]
    fn an_absurd_pixel_shape_does_not_ask_for_an_absurd_picture() {
        let info = MediaInfo {
            streams: vec![Stream {
                index: 0,
                kind: Kind::Video,
                codec: "h264".into(),
                language: String::new(),
                title: String::new(),
                default: true,
                start_us: 0,
                rate: 0,
                channels: 0,
                bits: 0,
                width: 1920,
                height: 1080,
                fps: 25.0,
                sar: 2_000_000_000.0,
                rotation: 0,
            }],
            ..MediaInfo::default()
        };
        let (w, h) = picture_size(&info, 1080).unwrap();
        assert!(w <= 16_384 && h <= 16_384, "{w}x{h}");
    }
}

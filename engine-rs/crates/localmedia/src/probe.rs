//! What is in a file, read from `ffprobe`'s JSON.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Video,
    Subtitle,
}

/// One stream of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub index: u32,
    pub kind: Kind,
    pub codec: String,
    pub language: String,
    pub title: String,
    pub default: bool,
    /// The stream's own first timestamp, as the container counts.
    pub start_us: i64,
    pub rate: u32,
    pub channels: u16,
    /// Bits per sample of a lossless stream; 0 for a lossy one.
    pub bits: u8,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaInfo {
    /// Sound, picture and subtitle streams. Cover art is not a picture stream.
    pub streams: Vec<Stream>,
    pub has_cover: bool,
    /// The container's first timestamp: what FFmpeg's `-ss` counts from.
    pub format_start_us: i64,
    /// The earliest start of any sound or picture stream: media time 0.
    pub origin_us: i64,
    /// From the origin to the latest end of any stream.
    pub duration_us: i64,
    /// Container tags, keys in lower case (`title`, `artist`, `album`, `track`, `disc`).
    pub tags: BTreeMap<String, String>,
}

impl MediaInfo {
    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(move |s| s.kind == kind)
    }

    pub fn has_video(&self) -> bool {
        self.of(Kind::Video).next().is_some()
    }

    /// The audio stream `index`, or the default one.
    pub fn audio(&self, index: Option<u32>) -> Option<&Stream> {
        match index {
            Some(i) => self.of(Kind::Audio).find(|s| s.index == i),
            None => self
                .of(Kind::Audio)
                .find(|s| s.default)
                .or_else(|| self.of(Kind::Audio).next()),
        }
    }
}

/// `$ADAM_FFMPEG`, or `ffmpeg` on the path.
pub(crate) fn ffmpeg() -> OsString {
    std::env::var_os("ADAM_FFMPEG")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "ffmpeg".into())
}

/// `$ADAM_FFPROBE`, else the one beside `$ADAM_FFMPEG`, else `ffprobe` on the path.
fn ffprobe() -> OsString {
    if let Some(p) = std::env::var_os("ADAM_FFPROBE").filter(|v| !v.is_empty()) {
        return p;
    }
    let name = if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" };
    let beside = PathBuf::from(ffmpeg()).with_file_name(name);
    if beside.is_file() { beside.into() } else { name.into() }
}

/// A path as an FFmpeg input: the `file:` protocol, so that no name is taken for another protocol or an option.
pub(crate) fn input(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push(path);
    s
}

pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    let out = bad_apple_appdir::command(ffprobe())
        .args(["-v", "error", "-protocol_whitelist", "file,pipe"])
        .args(["-of", "json", "-show_streams", "-show_format"])
        .arg(input(path))
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let mut info = parse(&out.stdout)?;
    trim_priming(path, &mut info);
    Ok(info)
}

/// A WMA decoder gives nothing for its first packets, so the sound starts some 90 ms after the stream says. With no
/// picture to stay in step with, time starts at the first sound instead of at that silence.
fn trim_priming(path: &Path, info: &mut MediaInfo) {
    if info.has_video() || !info.of(Kind::Audio).all(|s| s.codec.starts_with("wma")) {
        return;
    }
    let out = bad_apple_appdir::command(ffprobe())
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-select_streams",
            "a:0",
        ])
        .args([
            "-read_intervals",
            "%+#4",
            "-show_entries",
            "frame=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(input(path))
        .stdin(Stdio::null())
        .output();
    let Ok(out) = out else { return };
    let first = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.trim_end_matches(',').parse::<f64>().ok());
    let Some(first) = first else { return };
    let gap = (first * 1e6).round() as i64 - info.origin_us;
    if (1..500_000).contains(&gap) {
        info.origin_us += gap;
        info.duration_us = (info.duration_us - gap).max(0);
    }
}

/// FFmpeg's seconds (a string such as `"-1.500000"`) as microseconds.
fn micros(v: &Value) -> Option<i64> {
    let s: f64 = v.as_str()?.parse().ok()?;
    s.is_finite().then(|| (s * 1e6).round() as i64)
}

fn number(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

fn parse(json: &[u8]) -> Result<MediaInfo, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| format!("ffprobe: {e}"))?;
    let format = &v["format"];
    let mut info = MediaInfo {
        format_start_us: micros(&format["start_time"]).unwrap_or(0),
        ..MediaInfo::default()
    };
    // The end of the latest stream, as the container counts.
    let mut end = micros(&format["duration"]).map_or(i64::MIN, |d| info.format_start_us.saturating_add(d));
    for s in v["streams"].as_array().into_iter().flatten() {
        let kind = match s["codec_type"].as_str() {
            Some("audio") => Kind::Audio,
            Some("video") => Kind::Video,
            Some("subtitle") => Kind::Subtitle,
            _ => continue,
        };
        if s["disposition"]["attached_pic"] == 1 {
            info.has_cover = true;
            continue;
        }
        let text = |x: &Value| x.as_str().unwrap_or_default().to_owned();
        let codec = text(&s["codec_name"]);
        let lossless = matches!(
            codec.as_str(),
            "flac" | "alac" | "wavpack" | "tta" | "ape" | "truehd" | "mlp"
        ) || codec.starts_with("pcm_") && !codec.ends_with("law");
        let bits = match (number(&s["bits_per_raw_sample"]), number(&s["bits_per_sample"])) {
            (0, 0) => match s["sample_fmt"].as_str() {
                Some("s16" | "s16p") => 16,
                _ => 32,
            },
            (0, b) | (b, _) => b,
        };
        let start_us = micros(&s["start_time"]).unwrap_or(info.format_start_us);
        if kind != Kind::Subtitle
            && let Some(d) = micros(&s["duration"])
        {
            end = end.max(start_us.saturating_add(d));
        }
        info.streams.push(Stream {
            index: number(&s["index"]) as u32,
            kind,
            codec,
            language: text(&s["tags"]["language"]),
            title: text(&s["tags"]["title"]),
            default: s["disposition"]["default"] == 1,
            start_us,
            rate: number(&s["sample_rate"]) as u32,
            channels: number(&s["channels"]) as u16,
            bits: if lossless { bits.min(32) as u8 } else { 0 },
            width: number(&s["width"]) as u32,
            height: number(&s["height"]) as u32,
        });
    }
    for tags in
        std::iter::once(&format["tags"]).chain(v["streams"].as_array().into_iter().flatten().map(|s| &s["tags"]))
    {
        for (k, val) in tags.as_object().into_iter().flatten() {
            if let Some(t) = val.as_str() {
                info.tags.entry(k.to_lowercase()).or_insert_with(|| t.to_owned());
            }
        }
    }
    info.origin_us = info
        .streams
        .iter()
        .filter(|s| s.kind != Kind::Subtitle)
        .map(|s| s.start_us)
        .min()
        .unwrap_or(info.format_start_us);
    info.duration_us = end.saturating_sub(info.origin_us).max(0);
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_art_is_not_a_picture_and_the_origin_is_the_earliest_stream() {
        let i = parse(
            br#"{"format":{"start_time":"1.000000","duration":"10.000000","tags":{"TITLE":"T"}},
            "streams":[{"index":0,"codec_type":"audio","codec_name":"flac","start_time":"2.500000","sample_rate":"96000",
                        "channels":2,"bits_per_raw_sample":"24","disposition":{"default":1}},
                       {"index":1,"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}},
                       {"index":2,"codec_type":"audio","codec_name":"aac","start_time":"1.000000","sample_rate":"48000",
                        "channels":6,"disposition":{}}]}"#,
        )
        .unwrap();
        assert!(i.has_cover && !i.has_video());
        assert_eq!((i.origin_us, i.duration_us), (1_000_000, 10_000_000));
        assert_eq!(i.audio(None).map(|s| (s.index, s.bits)), Some((0, 24)));
        assert_eq!(i.audio(Some(2)).map(|s| s.bits), Some(0), "lossy");
        assert_eq!(i.tags["title"], "T");
    }
}

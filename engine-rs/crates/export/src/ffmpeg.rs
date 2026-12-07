//! `ffmpeg.go` and `ffmpeg_probe.go`: the commands the exporter runs (FFmpeg to re-encode, tag and mux, VLC to decode
//! lossless to FLAC) and the probe that tells the UI whether FFmpeg works.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use anyhow::{Result, anyhow};
use bad_apple_core::context::Context;
use serde::Serialize;

use crate::manager::ERR_FFMPEG_UNAVAILABLE;
use crate::tagger::TrackMeta;
use crate::tools::{Tool, check_tool_executable, look_path, look_path_in, valid_tool_path};

/// `errFFmpegUnavailable`, as a type so callers can tell it from a failed run.
#[derive(Debug)]
pub struct FFmpegUnavailable;

impl fmt::Display for FFmpegUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(ERR_FFMPEG_UNAVAILABLE)
    }
}

impl std::error::Error for FFmpegUnavailable {}

/// `lookFFmpeg`.
pub fn look_ffmpeg(p: &str) -> Result<()> {
    look_path(p)
        .map(|_| ())
        .ok_or_else(|| anyhow::Error::new(FFmpegUnavailable))
}

/// `sanitizeMeta`: line breaks and NULs in a tag value become spaces.
pub fn sanitize_meta(v: &str) -> String {
    v.chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\0') { ' ' } else { c })
        .collect()
}

/// `findVLC`: the explicit path, then `cvlc` (headless), then `vlc`, whichever is found first.
pub fn find_vlc(explicit: &str) -> Option<String> {
    find_vlc_in(explicit, std::env::var_os("PATH").as_deref())
}

/// [`find_vlc`] with the search path given (tests).
pub fn find_vlc_in(explicit: &str, path: Option<&std::ffi::OsStr>) -> Option<String> {
    [explicit, "cvlc", "vlc"]
        .into_iter()
        .filter(|c| !c.is_empty())
        .find(|c| look_path_in(c, path).is_some())
        .map(str::to_owned)
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

fn run_tool(ctx: &Context, path: &str, args: &[String]) -> std::io::Result<()> {
    Tool::new(ctx, path, args).inherit_output().run()
}

/// `runVLCToFLAC`: VLC's own MP4 demuxer reads Apple's identical-tfdt fMP4 without dropping fragments, unlike FFmpeg's.
/// The FLAC it writes has `STREAMINFO.total_samples` 0, which [`tag_flac`] fixes by re-encoding.
pub fn run_vlc_to_flac(ctx: &Context, vlc_path: &str, src: &str, dst: &str) -> Result<()> {
    // Escape the sout special characters in the destination: the backslash itself first, ',' which separates options,
    // '{' and '}' which delimit the block, ':' and '#' which separate modules, and the quotes.
    let mut escaped = String::with_capacity(dst.len());
    for c in dst.chars() {
        if matches!(c, '\\' | ',' | '{' | '}' | ':' | '#' | '"' | '\'') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    let sout = format!("#transcode{{acodec=flac,channels=2}}:std{{access=file,mux=raw,dst={escaped}}}");
    let a = args(&[
        "--intf",
        "dummy",
        "--no-video",
        "--sout",
        &sout,
        "--play-and-exit",
        "-q",
        src,
    ]);
    run_tool(ctx, vlc_path, &a).map_err(|e| anyhow!("vlc transcode: {e}"))
}

/// The `-metadata` flags both FLAC encoders add, in Go's order.
fn meta_args(meta: &TrackMeta) -> Vec<String> {
    let mut a = Vec::new();
    let mut tag = |key: &str, value: String| {
        a.push("-metadata".to_owned());
        a.push(format!("{key}={value}"));
    };
    if !meta.title.is_empty() {
        tag("title", sanitize_meta(&meta.title));
    }
    if !meta.artist_name.is_empty() {
        tag("artist", sanitize_meta(&meta.artist_name));
    }
    if !meta.album_artist.is_empty() {
        tag("album_artist", sanitize_meta(&meta.album_artist));
    }
    if !meta.album_name.is_empty() {
        tag("album", sanitize_meta(&meta.album_name));
    }
    if meta.track_number > 0 {
        let mut t = meta.track_number.to_string();
        if meta.track_total > 0 {
            t += &format!("/{}", meta.track_total);
        }
        tag("track", t);
    }
    if meta.disc_number > 0 {
        let mut d = meta.disc_number.to_string();
        if meta.disc_total > 0 {
            d += &format!("/{}", meta.disc_total);
        }
        tag("disc", d);
    }
    if !meta.release_date.is_empty() {
        tag("date", sanitize_meta(&meta.release_date));
    }
    if !meta.genre.is_empty() {
        tag("genre", sanitize_meta(&meta.genre));
    }
    if !meta.composer.is_empty() {
        tag("composer", sanitize_meta(&meta.composer));
    }
    if !meta.copyright.is_empty() {
        tag("copyright", sanitize_meta(&meta.copyright));
    }
    if !meta.record_label.is_empty() {
        tag("publisher", sanitize_meta(&meta.record_label));
    }
    if !meta.isrc.is_empty() {
        tag("isrc", sanitize_meta(&meta.isrc));
    }
    if !meta.upc.is_empty() {
        tag("barcode", sanitize_meta(&meta.upc));
    }
    a
}

/// `tagFLAC`: encodes `src` (WAV or the raw FLAC from VLC) to FLAC with the tags and an optional cover. Re-encoding, not
/// a copy, is what makes FFmpeg write a correct `STREAMINFO.total_samples`.
pub fn tag_flac(ctx: &Context, ffmpeg: &str, src: &str, art: &str, dst: &str, meta: &TrackMeta) -> Result<()> {
    look_ffmpeg(ffmpeg)?;
    let mut a = args(&["-i", src]);
    if art.is_empty() {
        a.extend(args(&["-map", "0:a", "-c:a", "flac", "-compression_level", "8"]));
    } else {
        a.extend(args(&[
            "-i",
            art,
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:a",
            "flac",
            "-compression_level",
            "8",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]));
    }
    a.extend(args(&["-map_metadata", "-1"]));
    a.extend(meta_args(meta));
    a.extend(args(&["-f", "flac", "-y", dst]));
    run_tool(ctx, ffmpeg, &a).map_err(|e| anyhow!("ffmpeg tag flac: {e}"))
}

/// `muxVideoAudio`: a video-only and an audio-only fMP4 into one MP4 with `-c copy`.
pub fn mux_video_audio(ctx: &Context, ffmpeg: &str, video: &str, audio: &str, out: &str) -> Result<()> {
    look_ffmpeg(ffmpeg)?;
    let a = args(&[
        "-i",
        video,
        "-i",
        audio,
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "copy",
        "-c:a",
        "copy",
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
        "-y",
        out,
    ]);
    run_tool(ctx, ffmpeg, &a).map_err(|e| anyhow!("ffmpeg mux: {e}"))
}

/// `addSubtitleTrack`: a second pass that adds an SRT track and replaces `in_path` when it succeeds.
pub fn add_subtitle_track(ctx: &Context, ffmpeg: &str, in_path: &str, srt: &str) -> Result<()> {
    look_ffmpeg(ffmpeg)?;
    let tmp = format!("{in_path}.sub.mp4");
    let a = args(&[
        "-i",
        in_path,
        "-i",
        srt,
        "-map",
        "0:v",
        "-map",
        "0:a",
        "-map",
        "1:s",
        "-c:v",
        "copy",
        "-c:a",
        "copy",
        "-c:s",
        "mov_text",
        "-metadata:s:s:0",
        "language=eng",
        "-movflags",
        "+faststart",
        "-f",
        "mp4",
        "-y",
        &tmp,
    ]);
    if let Err(e) = run_tool(ctx, ffmpeg, &a) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow!("ffmpeg add subtitles: {e}"));
    }
    if let Err(e) = std::fs::rename(&tmp, in_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(anyhow!("rename subtitle output: {e}"));
    }
    Ok(())
}

/// `runFFmpeg`: transcodes `src` (ALAC `.m4a`) to FLAC. With `art` set the cover is a second input, which is more reliable
/// than copying the `covr` box across formats; without it any cover already in the source is copied when there is one.
/// The caller cleans up `dst` on failure.
pub fn run_ffmpeg(ctx: &Context, ffmpeg: &str, src: &str, art: &str, dst: &str, meta: &TrackMeta) -> Result<()> {
    look_ffmpeg(ffmpeg)?;
    let mut a = args(&["-i", src]);
    if art.is_empty() {
        a.extend(args(&[
            "-map",
            "0:a",
            "-map",
            "0:v?",
            "-c:a",
            "flac",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]));
    } else {
        a.extend(args(&[
            "-i",
            art,
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:a",
            "flac",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]));
    }
    a.extend(args(&["-compression_level", "8", "-map_metadata", "-1"]));
    a.extend(meta_args(meta));
    a.extend(args(&["-y", dst]));
    run_tool(ctx, ffmpeg, &a).map_err(|e| anyhow!("ffmpeg exited: {e}"))
}

// ── the probe ──

/// What the engine can truthfully say about the FFmpeg that exports would run: that it was found and runs, with its
/// version and the encoders the app uses.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FFmpegInfo {
    pub available: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encoders: Option<BTreeMap<String, bool>>,
}

/// The encoders the app can ask FFmpeg for.
const PROBED_ENCODERS: [&str; 3] = ["aac", "flac", "libx264"];

const PROBE_TIMEOUT: Duration = Duration::from_secs(4);

/// `ProbeFFmpeg`: resolves FFmpeg the way exports do (the custom path when it is given and acceptable, else the one on
/// `PATH`) and runs it.
pub fn probe_ffmpeg(ctx: &Context, custom: &str) -> FFmpegInfo {
    let fail = |error: String| FFmpegInfo {
        error,
        ..Default::default()
    };
    if !valid_tool_path(custom, &["ffmpeg"]) {
        return fail("the path must name an ffmpeg binary".into());
    }
    if let Err(e) = check_tool_executable(custom, &["ffmpeg"]) {
        return fail(if e.kind() == std::io::ErrorKind::NotFound {
            "not found".into()
        } else {
            e.to_string()
        });
    }
    let name = if custom.is_empty() { "ffmpeg" } else { custom };
    let Some(path) = look_path(name) else {
        return fail("not found".into());
    };
    let path = path.to_string_lossy().into_owned();
    let mut info = FFmpegInfo {
        path: path.clone(),
        ..Default::default()
    };
    let (ctx, _stop) = ctx.with_timeout(PROBE_TIMEOUT);
    let out = match Tool::new(&ctx, &path, &args(&["-hide_banner", "-version"])).output() {
        Ok(o) => o,
        Err(e) => {
            info.error = format!("found, but it would not run: {e}");
            return info;
        }
    };
    info.version = ffmpeg_version(&String::from_utf8_lossy(&out));
    if info.version.is_empty() {
        info.error = "found, but it did not identify itself as ffmpeg".into();
        return info;
    }
    info.available = true;
    if let Ok(enc) = Tool::new(&ctx, &path, &args(&["-hide_banner", "-encoders"])).output() {
        info.encoders = Some(ffmpeg_encoders(&String::from_utf8_lossy(&enc)));
    }
    info
}

/// `ffmpegVersion`: reads "ffmpeg version 9.0.2 Copyright ..." (also the `n7.1-4-g...` style builds).
pub fn ffmpeg_version(out: &str) -> String {
    let line = out.split('\n').next().unwrap_or("");
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() >= 3 && parts[0] == "ffmpeg" && parts[1] == "version" {
        return parts[2].to_owned();
    }
    String::new()
}

/// `ffmpegEncoders`: after a `------` line, each row of `ffmpeg -encoders` is "<flags> <name> <description>".
pub fn ffmpeg_encoders(out: &str) -> BTreeMap<String, bool> {
    let mut have = std::collections::HashSet::new();
    let mut listing = false;
    for line in out.split('\n') {
        if line.trim().starts_with("------") {
            listing = true;
            continue;
        }
        if !listing {
            continue;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 2 {
            have.insert(f[1]);
        }
    }
    PROBED_ENCODERS
        .iter()
        .map(|e| ((*e).to_owned(), have.contains(e)))
        .collect()
}

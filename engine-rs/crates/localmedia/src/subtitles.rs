//! Subtitles of a video: the streams inside it and the files beside it, and their lines as timed text.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::probe::{Kind, MediaInfo, Stream, ffmpeg, input};
use crate::rich::{self, Block};

/// File endings of subtitles kept beside a video, the preferred first.
pub const SIDECARS: [&str; 4] = ["ass", "srt", "vtt", "scc"];

/// Where subtitles come from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A stream of the video file, by its index.
    Stream(u32),
    File(PathBuf),
}

/// A line of text and when it is shown, in media time.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    /// The same with its looks and place.
    pub block: Block,
}

/// Subtitles that are pictures (Blu-ray, DVD): they can only be drawn into the video.
pub fn is_picture(s: &Stream) -> bool {
    matches!(
        s.codec.as_str(),
        "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub"
    )
}

/// The subtitle streams of the file.
pub fn embedded(info: &MediaInfo) -> impl Iterator<Item = &Stream> {
    info.of(Kind::Subtitle)
}

/// The subtitle files beside `video` (`name.srt`, `name.en.srt`), the one to take first: the exact name, then the
/// system's `language`, then English, then by name.
pub fn sidecars(video: &Path, language: &str) -> Vec<PathBuf> {
    let (Some(folder), Some(stem)) = (video.parent(), video.file_stem().and_then(|s| s.to_str())) else {
        return Vec::new();
    };
    let language = language
        .split(['-', '_', '.'])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let mut found: Vec<(u8, usize, String, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter_map(|p| {
            let kind = p.extension()?.to_str()?.to_lowercase();
            let kind = SIDECARS.iter().position(|k| *k == kind)?;
            let name = p.file_stem()?.to_str()?.to_owned();
            let tag = match name.strip_prefix(stem)? {
                "" => String::new(),
                rest => rest.strip_prefix('.')?.to_lowercase(),
            };
            let first = tag.split(['-', '_', '.']).next().unwrap_or_default();
            // Two-letter and three-letter codes of the same language start alike often enough ("en", "eng").
            let of = |l: &str| l.len() >= 2 && first.starts_with(l) && first.len() <= 3;
            let rank = if tag.is_empty() {
                0
            } else if of(&language) {
                1
            } else if of("en") {
                2
            } else {
                3
            };
            p.is_file().then_some((rank, kind, name, p))
        })
        .collect();
    found.sort();
    found.into_iter().map(|f| f.3).collect()
}

/// The lines of a text source. The file's own times are turned into media time; a file beside the video counts from the
/// video's start already.
pub fn cues(video: &Path, info: &MediaInfo, source: &Source) -> Result<Vec<Cue>, String> {
    // FFmpeg drops a WebVTT cue's placing and colours, so a file of them is read as it is.
    if let Source::File(path) = source
        && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("vtt"))
    {
        let text = std::fs::read(path).map_err(|e| format!("the subtitles could not be read: {e}"))?;
        return Ok(parse_srt(&String::from_utf8_lossy(&text)));
    }
    let mut cmd = bad_apple_appdir::command(ffmpeg());
    cmd.args(["-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe"]);
    let shift_ms = match source {
        Source::Stream(index) => {
            cmd.args(["-copyts", "-i"])
                .arg(input(video))
                .args(["-map", &format!("0:{index}")]);
            info.origin_us / 1000
        }
        Source::File(path) => {
            cmd.arg("-i").arg(input(path));
            0
        }
    };
    let out = cmd
        .args(["-f", "srt", "pipe:1"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !out.status.success() {
        return Err("the subtitles could not be read".into());
    }
    let mut cues = parse_srt(&String::from_utf8_lossy(&out.stdout));
    for c in &mut cues {
        c.start_ms -= shift_ms;
        c.end_ms -= shift_ms;
    }
    Ok(cues)
}

/// `00:01:02,500` as milliseconds.
fn stamp(s: &str) -> Option<i64> {
    let (clock, ms) = s.trim().split_once([',', '.'])?;
    let mut total = 0i64;
    for part in clock.split(':') {
        total = total.checked_mul(60)?.checked_add(part.parse::<i64>().ok()?)?;
    }
    total
        .checked_mul(1000)?
        .checked_add(ms.get(..3).unwrap_or(ms).parse::<i64>().ok()?)
}

/// SubRip and WebVTT cues.
fn parse_srt(text: &str) -> Vec<Cue> {
    let mut cues = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else { continue };
        let (b, settings) = b.trim_start().split_once([' ', '\t']).unwrap_or((b.trim(), ""));
        let (Some(start_ms), Some(end_ms)) = (stamp(a), stamp(b)) else {
            continue;
        };
        let body: Vec<&str> = lines.by_ref().take_while(|l| !l.trim().is_empty()).collect();
        let mut block = rich::markup(body);
        rich::vtt_settings(&mut block, settings);
        if !block.lines.is_empty() {
            cues.push(Cue {
                start_ms,
                end_ms,
                text: block.text().trim().to_owned(),
                block,
            });
        }
    }
    cues
}

/// What is on screen at `ms`, with its looks.
pub fn blocks_at(cues: &[Cue], ms: i64) -> Vec<Block> {
    cues.iter()
        .filter(|c| c.start_ms <= ms && ms < c.end_ms)
        .map(|c| c.block.clone())
        .collect()
}

/// The text to show at `ms`: every line whose time it is.
pub fn at(cues: &[Cue], ms: i64) -> Option<String> {
    let shown: Vec<&str> = cues
        .iter()
        .filter(|c| c.start_ms <= ms && ms < c.end_ms)
        .map(|c| c.text.as_str())
        .collect();
    (!shown.is_empty()).then(|| shown.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_too_large_to_count_drops_its_cue() {
        let cues = parse_srt("99999999999999999:00:00,000 --> 00:00:01,000\nx\n\n00:00:01,000 --> 00:00:02,000\ny\n");
        assert_eq!(cues.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["y"]);
    }

    #[test]
    fn srt_lines_are_timed_and_stripped_of_their_styling() {
        let cues = parse_srt(
            "1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i>\r\n{\\an8}<font color=\"red\">there</font>\r\n\r\n\
             2\r\n01:00:00,040 --> 01:00:01,000 X1:0\r\na < b\r\n\r\n",
        );
        assert_eq!(cues.len(), 2);
        assert_eq!(
            (cues[0].start_ms, cues[0].end_ms, cues[0].text.as_str()),
            (1000, 2500, "Hello\nthere")
        );
        assert_eq!((cues[1].start_ms, cues[1].text.as_str()), (3_600_040, "a < b"));
        assert_eq!(at(&cues, 999), None);
        assert_eq!(at(&cues, 1000).as_deref(), Some("Hello\nthere"));
        assert_eq!(at(&cues, 2500), None);
    }

    #[test]
    fn the_exact_name_comes_first_then_the_systems_language_then_english() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("Film.mkv");
        for name in [
            "Film.fr.srt",
            "Film.de.srt",
            "Film.eng.srt",
            "Film.srt",
            "Film.ass",
            "Filmed.srt",
            "Film.txt",
        ] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let names: Vec<String> = sidecars(&video, "de_DE.UTF-8")
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["Film.ass", "Film.srt", "Film.de.srt", "Film.eng.srt", "Film.fr.srt"]
        );
    }
}

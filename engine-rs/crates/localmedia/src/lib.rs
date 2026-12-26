//! Local media files: [`probe`](probe::probe) says what is in one, [`open_audio`] gives the player a source for its sound,
//! and [`clock`] turns the player's position back into a time in the file.
//!
//! Sound comes from the native decoders where they can do the job (they need nothing installed), from FFmpeg otherwise.
//! AAC at 24 kHz or less (most likely HE-AAC, which the native decoder plays at half its bandwidth) goes to FFmpeg when
//! there is one.
//! Times are microseconds of **media time**: 0 is the earliest start of any sound or picture stream in the file.

pub mod clock;
mod ffmpeg;
mod mp4gap;
mod native;
pub mod probe;

use std::path::Path;

use bad_apple_player::Track;

pub use ffmpeg::{FfmpegSource, save_cover, save_blurred, save_frame};
pub use native::NativeSource;
pub use probe::{Kind, MediaInfo, Stream};

/// What to play of a file.
#[derive(Debug, Clone, Copy)]
pub struct Open {
    /// Media time the source starts at. Its frame 0 is this moment.
    pub start_us: i64,
    /// 50 to 200; 100 is untouched, bit for bit.
    pub speed: u32,
    /// The audio stream to play, by its index in the file; `None` takes the default one.
    pub stream: Option<u32>,
}

impl Default for Open {
    fn default() -> Self {
        Open {
            start_us: 0,
            speed: 100,
            stream: None,
        }
    }
}

/// Containers the native reader is tried on. A file with a picture is played through [`FfmpegSource`] by the video side,
/// so that sound and picture share one timeline.
const NATIVE: [&str; 11] = [
    "flac", "mp3", "m4a", "m4b", "aac", "ogg", "oga", "wav", "aif", "aiff", "caf",
];

/// A file's sound, ready for the player.
pub struct Opened {
    pub track: Track,
    /// The native decoders are reading it.
    pub native: bool,
    /// Lossless in the file and untouched here (speed 1).
    pub lossless: bool,
    /// From the start asked for, at the speed asked for; 0 when the file does not say.
    pub length_ms: i64,
}

fn opened(track: Track, native: bool, lossless: bool) -> Opened {
    let f = track.source.format();
    let length_ms = f
        .total_frames
        .map_or(0, |n| clock::media_us(0, n, f.rate, 100) / 1000);
    Opened {
        track,
        native,
        lossless,
        length_ms,
    }
}

/// The player's track for a file's sound.
pub fn open_audio(path: &Path, open: Open) -> Result<Opened, String> {
    if !(50..=200).contains(&open.speed) {
        return Err(format!("speed {}% is out of range", open.speed));
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default();
    let mut native_error = None;
    // Native, but second best: used only if FFmpeg cannot.
    let mut spare = None;
    if open.speed == 100 && open.stream.is_none() && NATIVE.iter().any(|n| n.eq_ignore_ascii_case(ext)) {
        match NativeSource::open(path, open.start_us) {
            Ok(s) if s.half_band => spare = Some(s),
            Ok(s) => {
                let lossless = s.lossless;
                return Ok(opened(Track::new(s), true, lossless));
            }
            Err(e) => native_error = Some(e),
        }
    }
    let ffmpeg = probe::probe(path).and_then(|info| FfmpegSource::open(path, &info, open));
    match ffmpeg {
        Ok(s) => {
            let abort = s.abort_fn();
            let lossless = s.lossless;
            Ok(opened(Track::new(s).with_abort(abort), false, lossless))
        }
        Err(e) => match (spare, native_error) {
            (Some(s), _) => Ok(opened(Track::new(s), true, false)),
            (None, Some(n)) => Err(format!("{n}; {e}")),
            (None, None) => Err(e),
        },
    }
}

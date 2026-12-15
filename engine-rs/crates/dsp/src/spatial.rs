//! Choosing and building the binaural renderer for an Atmos stream (CLAUDE.md, "Atmos binaural rendering has two paths").
//!
//! 1. CavernPipeServer (`$ADAM_CAVERN` or `PATH`): real JOC object rendering, lossless float32 stereo (`binaural-lossless`).
//! 2. FFmpeg: the 7.1 bed through HRTF convolution (or `bs2b` crossfeed) to AAC fMP4 (`binaural`), which the AAC/MSE path
//!    plays unchanged.
//!
//! With neither, there is nothing to render with and the stream stays EC-3.

use std::sync::Arc;

use bad_apple_core::pipeline::Source;

use crate::cavern::{self, CavernSource};
use crate::ffmpeg::{BinauralSource, Env};

/// Which renderer an Atmos stream gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Cavern JOC, lossless PCM (a streaming WAV).
    Lossless,
    /// FFmpeg HRTF or crossfeed, AAC.
    Lossy,
}

impl Mode {
    /// What the session reports as `spatialAudio`.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Lossless => "binaural-lossless",
            Mode::Lossy => "binaural",
        }
    }
}

/// The renderer that is available now: Cavern first, then FFmpeg.
pub fn mode() -> Option<Mode> {
    mode_in(cavern::is_available(), Env::system().has_ffmpeg())
}

/// [`mode`] for given availability.
pub fn mode_in(cavern: bool, ffmpeg: bool) -> Option<Mode> {
    if cavern {
        Some(Mode::Lossless)
    } else if ffmpeg {
        Some(Mode::Lossy)
    } else {
        None
    }
}

/// The EC-3 source rendered the way `mode` says.
pub fn wrap(mode: Mode, inner: Arc<dyn Source>) -> Arc<dyn Source> {
    match mode {
        Mode::Lossless => Arc::new(CavernSource::new(inner)),
        Mode::Lossy => Arc::new(BinauralSource::new(inner)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cavern_wins_then_ffmpeg_then_nothing() {
        assert_eq!(mode_in(true, true), Some(Mode::Lossless));
        assert_eq!(mode_in(true, false), Some(Mode::Lossless));
        assert_eq!(mode_in(false, true), Some(Mode::Lossy));
        assert_eq!(mode_in(false, false), None);
        assert_eq!(Mode::Lossless.label(), "binaural-lossless");
        assert_eq!(Mode::Lossy.label(), "binaural");
    }
}

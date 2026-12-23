//! Choosing and building the binaural renderer for an Atmos stream (CLAUDE.md, "Atmos binaural rendering has two paths").
//!
//! 1. CavernPipeServer (`$ADAM_CAVERN` or `PATH`): real JOC object rendering, lossless float32 stereo (`binaural-lossless`).
//! 2. FFmpeg: the 7.1 bed through HRTF convolution (or `bs2b` crossfeed) to AAC fMP4 (`binaural`), which the AAC/MSE path
//!    plays unchanged.
//!
//! With neither, there is nothing to render with and the stream stays EC-3.

use std::sync::Arc;

use bad_apple_core::pipeline::Source;

use std::path::Path;

use crate::cavern::{self, CavernSource, Layout};
use crate::ffmpeg::{BedSource, BinauralSource, Env};

/// Which renderer an Atmos stream gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Cavern JOC, lossless PCM (a streaming WAV).
    Lossless,
    /// FFmpeg HRTF or crossfeed, AAC.
    Lossy,
    /// Cavern JOC rendered to a speaker layout: lossless multichannel PCM for a receiver or speakers, not for headphones.
    Speakers(Layout),
    /// FFmpeg decode of the bed, placed around the head by the player itself.
    Bed,
}

impl Mode {
    /// What the session reports as `spatialAudio`.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Lossless => "binaural-lossless",
            Mode::Lossy => "binaural",
            Mode::Bed => "binaural-player",
            Mode::Speakers(Layout::S51) => "speakers-5.1",
            Mode::Speakers(Layout::S71) => "speakers-7.1",
            Mode::Speakers(Layout::S712) => "speakers-7.1.2",
            Mode::Speakers(Layout::S714) => "speakers-7.1.4",
            Mode::Speakers(Layout::Binaural) => "binaural-lossless",
        }
    }
}

/// The renderer that is available now: the chosen layout through Cavern, else Cavern binaural, else FFmpeg.
pub fn mode() -> Option<Mode> {
    mode_in(cavern::is_available(), Env::system().has_ffmpeg(), load_layout())
}

/// [`mode`] for given availability and layout. A speaker layout needs Cavern (FFmpeg cannot place JOC objects on speakers);
/// without it the headphone render is the answer.
pub fn mode_in(cavern: bool, ffmpeg: bool, layout: Layout) -> Option<Mode> {
    if cavern {
        Some(match layout {
            Layout::Binaural => Mode::Lossless,
            l => Mode::Speakers(l),
        })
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
        Mode::Speakers(l) => Arc::new(CavernSource::new(inner).with_layout(l)),
        Mode::Lossy => Arc::new(BinauralSource::new(inner)),
        Mode::Bed => Arc::new(BedSource::new(inner)),
    }
}

const SETTINGS_FILE: &str = "spatial.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct Stored {
    layout: String,
}

/// The chosen output layout (`~/.config/adam/spatial.json`); binaural when nothing is saved or the file is unreadable.
pub fn load_layout() -> Layout {
    load_layout_in(&bad_apple_appdir::config())
}

pub fn load_layout_in(dir: &Path) -> Layout {
    std::fs::read(dir.join(SETTINGS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Stored>(&b).ok())
        .and_then(|s| Layout::parse(&s.layout))
        .unwrap_or_default()
}

pub fn save_layout(layout: Layout) -> std::io::Result<()> {
    save_layout_in(&bad_apple_appdir::config(), layout)
}

pub fn save_layout_in(dir: &Path, layout: Layout) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let body = serde_json::to_vec(&Stored {
        layout: layout.name().to_owned(),
    })
    .map_err(std::io::Error::other)?;
    let tmp = dir.join(format!("{SETTINGS_FILE}.tmp"));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, dir.join(SETTINGS_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cavern_wins_then_ffmpeg_then_nothing() {
        let b = Layout::Binaural;
        assert_eq!(mode_in(true, true, b), Some(Mode::Lossless));
        assert_eq!(mode_in(true, false, b), Some(Mode::Lossless));
        assert_eq!(mode_in(false, true, b), Some(Mode::Lossy));
        assert_eq!(mode_in(false, false, b), None);
        assert_eq!(Mode::Lossless.label(), "binaural-lossless");
        assert_eq!(Mode::Lossy.label(), "binaural");
    }

    #[test]
    fn a_speaker_layout_needs_cavern_and_otherwise_falls_back_to_headphones() {
        assert_eq!(mode_in(true, true, Layout::S714), Some(Mode::Speakers(Layout::S714)));
        assert_eq!(Mode::Speakers(Layout::S714).label(), "speakers-7.1.4");
        assert_eq!(mode_in(false, true, Layout::S714), Some(Mode::Lossy));
        assert_eq!(mode_in(false, false, Layout::S714), None);
    }

    #[test]
    fn the_layout_is_saved_and_read_back_and_a_bad_file_is_binaural() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load_layout_in(d.path()), Layout::Binaural);
        for l in Layout::ALL {
            save_layout_in(d.path(), l).unwrap();
            assert_eq!(load_layout_in(d.path()), l);
        }
        std::fs::write(d.path().join(SETTINGS_FILE), r#"{"layout":"9.1.6"}"#).unwrap();
        assert_eq!(load_layout_in(d.path()), Layout::Binaural);
        std::fs::write(d.path().join(SETTINGS_FILE), "nope").unwrap();
        assert_eq!(load_layout_in(d.path()), Layout::Binaural);
    }
}

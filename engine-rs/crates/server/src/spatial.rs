//! Binaural rendering of Atmos tracks, over `bad-apple-dsp`: Cavern JOC when `CavernPipeServer` is installed, FFmpeg otherwise.

use std::sync::Arc;

use bad_apple_apple::{SpatialKind, SpatialRenderer};
use bad_apple_core::pipeline::Source;
use bad_apple_dsp::spatial::{self, Mode};

/// The renderer the provider uses.
pub struct DspSpatial;

impl SpatialRenderer for DspSpatial {
    fn kind(&self) -> Option<SpatialKind> {
        spatial::mode().map(|m| match m {
            Mode::Lossless => SpatialKind::Lossless,
            Mode::Lossy => SpatialKind::Lossy,
            Mode::Bed => SpatialKind::Bed,
            Mode::Speakers(l) => SpatialKind::Speakers {
                channels: u32::from(l.channels()),
                label: Mode::Speakers(l).label(),
            },
        })
    }

    fn kind_for_player(&self) -> Option<SpatialKind> {
        // FFmpeg's own binaural render is replaced by the player's: it only has to decode.
        self.kind().map(|k| match k {
            SpatialKind::Lossy => SpatialKind::Bed,
            k => k,
        })
    }

    fn wrap(&self, kind: SpatialKind, inner: Arc<dyn Source>) -> Arc<dyn Source> {
        // The layout is read again here, not carried in `kind`: a session built a moment ago renders with the layout it
        // described, which is what `label` names.
        let mode = match kind {
            SpatialKind::Lossless => Mode::Lossless,
            SpatialKind::Lossy => Mode::Lossy,
            SpatialKind::Bed => Mode::Bed,
            SpatialKind::Speakers { label, .. } => bad_apple_dsp::cavern::Layout::ALL
                .into_iter()
                .map(Mode::Speakers)
                .find(|m| m.label() == label)
                .unwrap_or(Mode::Lossless),
        };
        spatial::wrap(mode, inner)
    }
}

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
        })
    }

    fn wrap(&self, kind: SpatialKind, inner: Arc<dyn Source>) -> Arc<dyn Source> {
        spatial::wrap(
            match kind {
                SpatialKind::Lossless => Mode::Lossless,
                SpatialKind::Lossy => Mode::Lossy,
            },
            inner,
        )
    }
}

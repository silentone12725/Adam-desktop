//! The hook through which an Atmos track is rendered to binaural stereo. The provider does not know how (Cavern JOC or an
//! FFmpeg HRTF; see `bad-apple-dsp`): it asks which renderer exists, describes the track accordingly and wraps the stream's source.

use std::sync::Arc;

use bad_apple_core::pipeline::Source;

/// The renderer an Atmos track gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialKind {
    /// Lossless PCM from Cavern (`spatialAudio: "binaural-lossless"`), a streaming WAV.
    Lossless,
    /// AAC fMP4 from FFmpeg (`spatialAudio: "binaural"`), which the AAC path plays as it is.
    Lossy,
    /// Multichannel lossless PCM from Cavern for a speaker layout, in a streaming WAV with `channels` channels.
    Speakers { channels: u32, label: &'static str },
    /// The bed as FFmpeg decodes it, in a streaming WAV, for a player that renders it (`spatialAudio: "binaural-player"`).
    Bed,
}

impl SpatialKind {
    pub fn label(self) -> &'static str {
        match self {
            SpatialKind::Lossless => "binaural-lossless",
            SpatialKind::Lossy => "binaural",
            SpatialKind::Bed => "binaural-player",
            SpatialKind::Speakers { label, .. } => label,
        }
    }
}

/// Renders an EC-3 source to stereo.
pub trait SpatialRenderer: Send + Sync {
    /// The renderer available now, or `None`: the track then stays EC-3.
    fn kind(&self) -> Option<SpatialKind>;
    /// The renderer for a session the engine's own player will play, which can place a bed's speakers itself.
    fn kind_for_player(&self) -> Option<SpatialKind> {
        self.kind()
    }
    /// The source rendered the `kind` way.
    fn wrap(&self, kind: SpatialKind, inner: Arc<dyn Source>) -> Arc<dyn Source>;
}

//! The direct-output player core (custom-player-spec.md sections 5 and 8): a decode thread feeds a bounded ring, a sink
//! thread drains it into an [`bad_apple_sink::AudioOutputSink`], and the position is read from what the sink has been given
//! and has not yet played, never from wall-clock time.
//!
//! ```text
//! PcmSource -> decode thread -> ring (200-500 ms) -> sink thread (volume, mono duplication) -> AudioOutputSink
//! ```
//!
//! Nothing here touches a device: the sink is a trait, and the tests drive the whole thing with `FakeSink`.

mod core;
mod decode;
mod dsp;
mod player;
mod sinkthread;
mod source;
mod spatial;
mod state;
mod tape;

pub use dsp::{
    BandKind, DspConfig, EqBand, EqConfig, LoudnessMeter, Processor, SOUND_CHECK_TARGET_LUFS, normalisation_gain,
};
pub use player::{Player, PlayerConfig, Position, Status};
pub use source::{AbortFn, PcmSource, SourceError, Track, TrackFormat};
pub use spatial::{Binaural, Hrirs, Speaker};
pub use state::{PlayerError, PlayerEvent, PlayerState};
pub use tape::{TapeControl, tape};

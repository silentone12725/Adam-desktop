use std::fmt;

use bad_apple_sink::{SinkError, StreamFormat};

/// Spec section 5: `Stopped -> Opening -> Playing <-> Paused -> Draining -> Stopped`, and `Failed` from anywhere, which the
/// route layer turns into a fall back to VLC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerState {
    Stopped,
    Opening,
    Playing,
    Paused,
    Draining,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerEvent {
    StateChanged(PlayerState),
    /// The next track's rate or format differs from the open device's: the player is about to drain, pause, reopen and
    /// resume (decision D6), so a UI can show "switching to 24-bit/96 kHz" instead of a bare stall.
    FormatChanging {
        from: StreamFormat,
        to: StreamFormat,
    },
    /// The device started playing this track (counting from 0 in the order tracks were given).
    TrackStarted(u64),
    /// The queue ran out and was played to the end.
    Finished,
}

#[derive(Debug)]
pub enum PlayerError {
    Sink(SinkError),
    Source(String),
    /// The call needs a track that is playing or paused.
    NotPlaying,
    /// `queue_next` after the last track was already draining.
    TooLate,
    /// The sink gave a channel count the player cannot adapt to (only mono to stereo is).
    ChannelMismatch {
        wanted: u16,
        got: u16,
    },
    /// The player was dropped or shut down.
    Shutdown,
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerError::Sink(e) => e.fmt(f),
            PlayerError::Source(m) => write!(f, "source: {m}"),
            PlayerError::NotPlaying => f.write_str("nothing is playing"),
            PlayerError::TooLate => f.write_str("the last track has already finished"),
            PlayerError::ChannelMismatch { wanted, got } => {
                write!(f, "the device has {got} channels, the track {wanted}")
            }
            PlayerError::Shutdown => f.write_str("the player has shut down"),
        }
    }
}

impl std::error::Error for PlayerError {}

impl From<SinkError> for PlayerError {
    fn from(e: SinkError) -> Self {
        PlayerError::Sink(e)
    }
}

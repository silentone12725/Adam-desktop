//! The ALSA backend of the audio output sink (custom-player-spec.md section 7.1).
//!
//! * `hw:` devices only: a `plughw:`, `default`, `pulse` or `dmix` name could convert or mix, which is what this backend exists
//!   to avoid, so [`AlsaSink::open`] refuses them.
//! * The exact rate, channel count and sample format are requested, and what the device grants is read back: any difference is
//!   [`SinkError::Unsupported`](bad_apple_sink::SinkError), never a quiet downgrade. Resampling is switched off.
//! * The device is the clock master: nothing here corrects drift.
//! * A busy card (errno 16) is [`SinkError::Busy`](bad_apple_sink::SinkError), after one attempt to have PipeWire release it for this
//!   process only ([`pipewire`]).
//!
//! The device calls sit behind the [`pcm::PcmOpener`] / [`pcm::Pcm`] traits so everything but the C calls is tested without
//! hardware; [`libasound`] holds the real implementation, loaded with `dlopen` so nothing is linked at build time.

pub mod libasound;
pub mod pcm;
pub mod pipewire;
mod sink;

pub use sink::{AlsaConfig, AlsaSink, default_device, list_cards, playback_devices, stable_name};

//! The decoder wrapper (spec section 3). The rest of the player sees only [`AlacDecoder`]; which implementation sits
//! behind it was settled by the decode-equality gate (spec section 3.1, decision D1; the numbers are in the module docs of `tests/gate.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use symphonia_core::audio::{Audio, GenericAudioBufferRef};
use symphonia_core::codecs::audio::well_known::CODEC_ID_ALAC;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

use crate::cookie::AlacCookie;
use crate::error::DecodeError;

/// One ALAC packet in, interleaved samples out. Samples are `i32`, MSB-aligned: a 16-bit sample is shifted left 16, a
/// 24-bit one 8, so full scale is full scale of `i32` whatever the bit depth. Channels follow
/// [`CHANNEL_ORDER_NOTE`].
pub trait AlacDecoder {
    fn configure(&mut self, cookie: &AlacCookie) -> Result<(), DecodeError>;
    /// Decodes `packet` into `out` and returns the number of *frames* (samples per channel) written; `out` must hold at
    /// least `frame_length * channels` samples.
    fn decode(&mut self, packet: &[u8], out: &mut [i32]) -> Result<usize, DecodeError>;
    /// Forgets any state. ALAC packets are independent, so this is the state a decoder keeps for its own bookkeeping.
    fn reset(&mut self);
}

/// The order of the output channels, by channel count (what FFmpeg decodes to; the gate compares every layout with it):
///
/// | channels | order |
/// |---|---|
/// | 1 | C |
/// | 2 | FL FR |
/// | 3 | FL FR FC |
/// | 4 | FL FR FC BC |
/// | 5 | FL FR FC BL BR |
/// | 6 | FL FR FC LFE BL BR |
/// | 7 | FL FR FC LFE BL BR BC |
/// | 8 | FL FR FC LFE BL BR FLC FRC |
///
/// The ALAC surround pair (Ls Rs) is taken as the back pair, so a sink maps 6.1 and 7.1 with the back-variant speaker
/// masks. Symphonia's own order differs from this for 7 and 8 channels only; the wrapper permutes those.
pub const CHANNEL_ORDER_NOTE: &str = "FL FR FC LFE BL BR (BC | FLC FRC)";

/// `out[i] = symphonia[perm[i]]`, for the layouts where Symphonia's plane order is not the canonical one.
fn symphonia_to_canonical(channels: usize) -> Option<&'static [usize]> {
    match channels {
        7 => Some(&[0, 1, 2, 3, 5, 6, 4]),
        8 => Some(&[0, 1, 2, 3, 6, 7, 4, 5]),
        _ => None,
    }
}

/// `symphonia-codec-alac`, behind `catch_unwind`. Pure Rust, no `unsafe` on our side.
#[derive(Default)]
pub struct SymphoniaDecoder {
    cookie: Option<AlacCookie>,
    inner: Option<symphonia_codec_alac::AlacDecoder>,
}

impl SymphoniaDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    fn build(cookie: &AlacCookie) -> Result<symphonia_codec_alac::AlacDecoder, DecodeError> {
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_ALAC)
            .with_extra_data(cookie.extra_data().into_boxed_slice());
        symphonia_codec_alac::AlacDecoder::try_new(&params, &AudioDecoderOptions::default())
            .map_err(|e| DecodeError::Unsupported(e.to_string()))
    }
}

impl AlacDecoder for SymphoniaDecoder {
    fn configure(&mut self, cookie: &AlacCookie) -> Result<(), DecodeError> {
        let inner = Self::build(cookie)?;
        self.cookie = Some(*cookie);
        self.inner = Some(inner);
        Ok(())
    }

    fn decode(&mut self, packet: &[u8], out: &mut [i32]) -> Result<usize, DecodeError> {
        let cookie = self.cookie.ok_or(DecodeError::NotConfigured)?;
        let channels = usize::from(cookie.num_channels);
        let needed = cookie.frame_length as usize * channels;
        if out.len() < needed {
            return Err(DecodeError::OutputTooSmall { needed, got: out.len() });
        }
        let inner = self.inner.as_mut().ok_or(DecodeError::NotConfigured)?;
        let r = catch_unwind(AssertUnwindSafe(|| {
            let pkt = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, packet);
            match inner.decode_ref(&pkt) {
                Ok(GenericAudioBufferRef::S32(buf)) => {
                    let frames = buf.frames();
                    if frames == 0 {
                        // A packet that is only an end marker: no real stream has one, and dropping it would leave a hole.
                        return Err(DecodeError::Corrupt("packet holds no samples".into()));
                    }
                    if buf.num_planes() != channels || frames > cookie.frame_length as usize {
                        return Err(DecodeError::Corrupt(format!(
                            "decoded {frames} frames in {} planes",
                            buf.num_planes()
                        )));
                    }
                    buf.copy_to_slice_interleaved(&mut out[..frames * channels]);
                    if let Some(perm) = symphonia_to_canonical(channels) {
                        let mut tmp = [0i32; 8];
                        for f in out[..frames * channels].chunks_exact_mut(channels) {
                            tmp[..channels].copy_from_slice(f);
                            for (o, &i) in f.iter_mut().zip(perm) {
                                *o = tmp[i];
                            }
                        }
                    }
                    Ok(frames)
                }
                Ok(_) => Err(DecodeError::Corrupt(
                    "decoder produced a sample format other than i32".into(),
                )),
                Err(e) => Err(DecodeError::Corrupt(e.to_string())),
            }
        }));
        match r {
            Ok(r) => r,
            Err(_) => {
                // The decoder's state is unknown after a panic: rebuild it.
                self.inner = Self::build(&cookie).ok();
                Err(DecodeError::Panicked)
            }
        }
    }

    fn reset(&mut self) {
        if let Some(i) = self.inner.as_mut() {
            i.reset();
        }
    }
}

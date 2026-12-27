//! What the sink needs of a PCM device, as traits, so the negotiation and error handling are testable without ALSA.

use bad_apple_sink::{Container, SinkError};

pub const EBUSY: i32 = 16;
pub const ENODEV: i32 = 19;
pub const EINVAL: i32 = 22;
pub const EPIPE: i32 = 32;
pub const ESTRPIPE: i32 = 86;

/// The sample formats a hardware device is asked for. `snd_pcm_format_t` values in [`AlsaFormat::code`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlsaFormat {
    S16Le,
    /// 24 bits in the low three bytes of a 32-bit word (HDA devices).
    S24Le,
    /// 24 bits in three bytes (USB DACs).
    S243Le,
    S32Le,
}

impl AlsaFormat {
    /// `SND_PCM_FORMAT_*`.
    pub fn code(self) -> i32 {
        match self {
            AlsaFormat::S16Le => 2,
            AlsaFormat::S24Le => 6,
            AlsaFormat::S32Le => 10,
            AlsaFormat::S243Le => 32,
        }
    }

    pub fn from_code(c: i32) -> Option<AlsaFormat> {
        [
            AlsaFormat::S16Le,
            AlsaFormat::S24Le,
            AlsaFormat::S32Le,
            AlsaFormat::S243Le,
        ]
        .into_iter()
        .find(|f| f.code() == c)
    }

    pub fn bytes_per_sample(self) -> usize {
        match self {
            AlsaFormat::S16Le => 2,
            AlsaFormat::S243Le => 3,
            AlsaFormat::S24Le | AlsaFormat::S32Le => 4,
        }
    }

    /// The container the sink reports for it. `S24_LE` keeps its 24 bits in the low bytes, which [`pack`] arranges.
    pub fn container(self) -> Container {
        match self {
            AlsaFormat::S16Le => Container::I16,
            AlsaFormat::S24Le => Container::I24In32,
            AlsaFormat::S243Le => Container::I24Packed,
            AlsaFormat::S32Le => Container::I32,
        }
    }

    pub fn sample_bits(self) -> u8 {
        match self {
            AlsaFormat::S16Le => 16,
            AlsaFormat::S24Le | AlsaFormat::S243Le => 24,
            AlsaFormat::S32Le => 32,
        }
    }
}

/// The formats to try, best first, for material of `bits` valid bits. A format that would drop bits of the material is never
/// among them: 16-bit material is not widened into a lossy path, and 24-bit material never goes to `S16_LE` (the spec lists it
/// as a last resort, but a sink that "never silently converts" cannot take it). USB DACs expose `S24_3LE` or `S32_LE`, never
/// `S24_LE`; HDA exposes `S24_LE` and `S32_LE`.
pub fn candidate_formats(bits: u8) -> Vec<AlsaFormat> {
    match bits {
        0..=16 => vec![AlsaFormat::S16Le, AlsaFormat::S32Le],
        17..=24 => vec![AlsaFormat::S32Le, AlsaFormat::S243Le, AlsaFormat::S24Le],
        _ => vec![AlsaFormat::S32Le],
    }
}

/// MSB-aligned `i32` samples as the bytes of `fmt`, little endian. Narrower formats drop only low bits, never dithered.
pub fn pack(fmt: AlsaFormat, samples: &[i32], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(samples.len() * fmt.bytes_per_sample());
    match fmt {
        AlsaFormat::S32Le => samples.iter().for_each(|s| out.extend(s.to_le_bytes())),
        AlsaFormat::S16Le => samples
            .iter()
            .for_each(|s| out.extend(((s >> 16) as i16).to_le_bytes())),
        AlsaFormat::S243Le => samples.iter().for_each(|s| out.extend(&(s >> 8).to_le_bytes()[..3])),
        // The low three bytes hold the sample, sign-extended in the fourth.
        AlsaFormat::S24Le => samples.iter().for_each(|s| out.extend((s >> 8).to_le_bytes())),
    }
}

/// What the sink asks the device for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HwRequest {
    pub rate: u32,
    pub channels: u16,
    pub format: AlsaFormat,
    pub buffer_us: u32,
    pub period_us: u32,
    /// Let the device layer resample (a shared device such as `default`); exact-rate otherwise.
    pub resample: bool,
}

/// What the device granted, read back from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted {
    pub rate: u32,
    /// Effective resolution from ALSA, which may be narrower than the PCM sample format.
    pub significant_bits: Option<u8>,
    pub channels: u16,
    pub format: AlsaFormat,
    pub buffer_frames: u64,
    pub period_frames: u64,
}

/// The buffer and period sizes to ask for: a hundred milliseconds of buffer in four periods. A blocking write can wait for
/// about one buffer at most, which bounds how long pause and seek can be held up (spec 7.1).
pub fn buffer_plan() -> (u32, u32) {
    (100_000, 25_000)
}

/// One open PCM device. Errors are `-errno` values as libasound returns them (`Err(-32)` is an underrun).
pub trait Pcm: Send {
    /// Writes `frames` frames from `bytes`; returns how many were taken.
    fn writei(&mut self, bytes: &[u8], frames: usize) -> Result<usize, i32>;
    fn delay(&self) -> Result<i64, i32>;
    fn pause(&mut self, on: bool) -> Result<(), i32>;
    /// Drops queued audio at once.
    fn drop_queued(&mut self) -> Result<(), i32>;
    fn prepare(&mut self) -> Result<(), i32>;
    /// Plays out what is queued.
    fn drain(&mut self) -> Result<(), i32>;
    /// `snd_pcm_recover`: gets the device going again after an underrun or a suspend.
    fn recover(&mut self, err: i32) -> Result<(), i32>;
}

/// Opens a device with the hardware parameters of a [`HwRequest`]; `Err(-errno)` when ALSA refuses.
pub trait PcmOpener: Send {
    fn open(&mut self, device: &str, req: &HwRequest) -> Result<(Box<dyn Pcm>, Granted), i32>;
}

/// How an errno from opening or setting up a device maps to the sink's errors.
pub fn map_open_errno(err: i32) -> SinkError {
    match err.abs() {
        EBUSY => SinkError::Busy,
        // The device is gone, or this one cannot do the parameters.
        ENODEV => SinkError::Invalidated,
        EINVAL => SinkError::Unsupported,
        e => SinkError::Io(std::io::Error::from_raw_os_error(e)),
    }
}

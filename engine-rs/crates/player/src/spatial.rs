//! Binaural rendering of a 5.1 or 7.1 bed for headphones: each speaker is convolved with the two impulse responses that
//! carry it to the ears (its HRTF), and the results are summed. [`Binaural`] wraps a multichannel source and is a stereo
//! one, so everything after it (equalizer, volume, the device) is the ordinary path.
//!
//! Only the bed is placed: the moving objects of an Atmos (JOC) stream are not reconstructed here.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::Arc;

use crate::source::{PcmSource, SourceError, TrackFormat};

/// The speakers a bed can carry, in the order [`Hrirs`] holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    FrontLeft,
    FrontRight,
    Centre,
    Lfe,
    BackLeft,
    BackRight,
    SideLeft,
    SideRight,
}

impl Speaker {
    pub const ALL: [Speaker; 8] = [
        Speaker::FrontLeft,
        Speaker::FrontRight,
        Speaker::Centre,
        Speaker::Lfe,
        Speaker::BackLeft,
        Speaker::BackRight,
        Speaker::SideLeft,
        Speaker::SideRight,
    ];

    /// Degrees from straight ahead, positive to the right.
    fn azimuth(self) -> f32 {
        match self {
            Speaker::FrontLeft => -30.0,
            Speaker::FrontRight => 30.0,
            Speaker::Centre | Speaker::Lfe => 0.0,
            Speaker::BackLeft => -145.0,
            Speaker::BackRight => 145.0,
            Speaker::SideLeft => -90.0,
            Speaker::SideRight => 90.0,
        }
    }
}

/// The speakers of a WAV stream with this many channels, in channel order.
pub fn layout(channels: u16) -> Option<&'static [Speaker]> {
    use Speaker::*;
    match channels {
        6 => Some(&[FrontLeft, FrontRight, Centre, Lfe, SideLeft, SideRight]),
        8 => Some(&[
            FrontLeft, FrontRight, Centre, Lfe, BackLeft, BackRight, SideLeft, SideRight,
        ]),
        _ => None,
    }
}

/// The longest impulse response used.
const MAX_TAPS: usize = 4096;
/// Frames convolved at a time.
const HOP: usize = 4096;
/// Headroom under the sum of the speakers.
const GAIN: f32 = 0.5;

/// The impulse responses `(left ear, right ear)` of every [`Speaker`], at one sample rate.
pub struct Hrirs {
    pairs: Vec<(Vec<f32>, Vec<f32>)>,
}

impl Hrirs {
    /// From measured responses, one pair for each of [`Speaker::ALL`]. They are brought to a common loudness.
    pub fn measured(mut pairs: Vec<(Vec<f32>, Vec<f32>)>) -> Option<Hrirs> {
        if pairs.len() != Speaker::ALL.len() || pairs.iter().all(|p| p.0.is_empty() && p.1.is_empty()) {
            return None;
        }
        for (l, r) in &mut pairs {
            l.truncate(MAX_TAPS);
            r.truncate(MAX_TAPS);
        }
        let power = |p: &(Vec<f32>, Vec<f32>)| p.0.iter().chain(&p.1).map(|x| x * x).sum::<f32>().sqrt();
        let loud: Vec<f32> = pairs.iter().map(power).filter(|p| *p > 0.0).collect();
        let scale = loud.len() as f32 / loud.iter().sum::<f32>();
        if !scale.is_finite() {
            return None;
        }
        for (l, r) in &mut pairs {
            l.iter_mut().chain(r).for_each(|x| *x *= scale);
        }
        Some(Hrirs { pairs })
    }

    /// A spherical head when nothing was measured: the far ear hears later, quieter and duller, and what is behind a
    /// little duller to both.
    pub fn model(rate: u32) -> Hrirs {
        const TAPS: usize = 96;
        const HEAD_RADIUS_M: f32 = 0.0875;
        const SOUND_M_S: f32 = 343.0;
        let ir = |delay: usize, gain: f32, cutoff: f32| {
            let mut v = vec![0.0f32; TAPS];
            // A one-pole low-pass, delayed: its impulse response is a decaying exponential.
            let a = 1.0 - (-2.0 * PI * cutoff.min(rate as f32 * 0.45) / rate as f32).exp();
            let mut x = a * gain;
            for s in v.iter_mut().skip(delay) {
                *s = x;
                x *= 1.0 - a;
            }
            v
        };
        let pairs = Speaker::ALL
            .iter()
            .map(|&s| {
                if s == Speaker::Lfe {
                    return (ir(0, 0.6, 20_000.0), ir(0, 0.6, 20_000.0));
                }
                let az = s.azimuth().to_radians();
                // The angle from the median plane, the same in front and behind.
                let side = az.sin().abs().clamp(0.0, 1.0).asin().min(FRAC_PI_2);
                let delay = (HEAD_RADIUS_M / SOUND_M_S * (side + side.sin()) * rate as f32).round() as usize;
                let behind = az.cos() < 0.0;
                let near = ir(0, 0.7 + 0.25 * side.sin(), if behind { 9_000.0 } else { 20_000.0 });
                let far = ir(delay, 0.7 - 0.35 * side.sin(), 20_000.0 - 17_000.0 * side.sin());
                if az <= 0.0 { (near, far) } else { (far, near) }
            })
            .collect();
        Hrirs { pairs }
    }

    fn taps(&self) -> usize {
        self.pairs
            .iter()
            .map(|p| p.0.len().max(p.1.len()))
            .max()
            .unwrap_or(1)
            .max(1)
    }
}

type C = (f32, f32);

fn mul(a: C, b: C) -> C {
    (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0)
}

/// A radix-2 transform of one power-of-two size.
struct Fft {
    n: usize,
    twiddles: Vec<C>,
}

impl Fft {
    fn new(n: usize) -> Fft {
        let twiddles = (0..n / 2)
            .map(|k| {
                let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .collect();
        Fft { n, twiddles }
    }

    fn forward(&self, v: &mut [C]) {
        let mut j = 0;
        for i in 1..self.n {
            let mut bit = self.n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                v.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let step = self.n / len;
            for block in v.chunks_exact_mut(len) {
                let (a, b) = block.split_at_mut(len / 2);
                for (k, (x, y)) in a.iter_mut().zip(b).enumerate() {
                    let t = mul(*y, self.twiddles[k * step]);
                    *y = (x.0 - t.0, x.1 - t.1);
                    *x = (x.0 + t.0, x.1 + t.1);
                }
            }
            len <<= 1;
        }
    }

    fn inverse(&self, v: &mut [C]) {
        v.iter_mut().for_each(|x| x.1 = -x.1);
        self.forward(v);
        let n = self.n as f32;
        v.iter_mut().for_each(|x| *x = (x.0 / n, -x.1 / n));
    }
}

/// Overlap-add convolution of a whole bed into two ears.
struct Convolver {
    fft: Fft,
    /// For each input channel, the transforms of its two responses.
    filters: Vec<(Vec<C>, Vec<C>)>,
    /// What earlier blocks still owe each ear.
    tail: [Vec<f32>; 2],
    taps: usize,
}

impl Convolver {
    fn new(hrirs: &Hrirs, speakers: &[Speaker]) -> Convolver {
        let taps = hrirs.taps();
        let fft = Fft::new((HOP + taps - 1).next_power_of_two());
        let transform = |ir: &[f32]| {
            let mut v = vec![(0.0, 0.0); fft.n];
            for (d, s) in v.iter_mut().zip(ir) {
                d.0 = *s;
            }
            fft.forward(&mut v);
            v
        };
        let filters = speakers
            .iter()
            .map(|s| {
                let p = &hrirs.pairs[*s as usize];
                (transform(&p.0), transform(&p.1))
            })
            .collect();
        Convolver {
            fft,
            filters,
            tail: [vec![0.0; taps - 1], vec![0.0; taps - 1]],
            taps,
        }
    }

    fn reset(&mut self) {
        self.tail.iter_mut().for_each(|t| t.fill(0.0));
    }

    /// Renders at most [`HOP`] frames of interleaved bed into interleaved stereo, appended to `out`.
    fn render(&mut self, bed: &[i32], out: &mut Vec<i32>) {
        let ch = self.filters.len();
        let frames = bed.len() / ch;
        let mut ears = [vec![(0.0f32, 0.0f32); self.fft.n], vec![(0.0f32, 0.0f32); self.fft.n]];
        let mut x = vec![(0.0f32, 0.0f32); self.fft.n];
        for (c, filter) in self.filters.iter().enumerate() {
            x.fill((0.0, 0.0));
            for (d, frame) in x.iter_mut().zip(bed.chunks_exact(ch)) {
                d.0 = frame[c] as f32 / 2_147_483_648.0;
            }
            self.fft.forward(&mut x);
            for (ear, h) in ears.iter_mut().zip([&filter.0, &filter.1]) {
                for ((sum, a), b) in ear.iter_mut().zip(&x).zip(h) {
                    let p = mul(*a, *b);
                    sum.0 += p.0;
                    sum.1 += p.1;
                }
            }
        }
        for (ear, tail) in ears.iter_mut().zip(&mut self.tail) {
            self.fft.inverse(ear);
            for (s, t) in ear.iter_mut().zip(tail.iter()) {
                s.0 += *t;
            }
            for (i, t) in tail.iter_mut().enumerate() {
                *t = ear[frames + i].0;
            }
        }
        debug_assert!(frames + self.taps - 1 <= self.fft.n);
        for i in 0..frames {
            for ear in &ears {
                out.push((f64::from(limit(ear[i].0 * GAIN)) * 2_147_483_647.0) as i32);
            }
        }
    }
}

/// Leaves what is under 0.9 alone and bends the rest so it never passes full scale.
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 {
        x
    } else {
        x.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh())
    }
}

/// A multichannel source heard over headphones.
pub struct Binaural<S> {
    bed: S,
    convolver: Convolver,
    channels: usize,
    raw: Vec<i32>,
}

impl<S: PcmSource> Binaural<S> {
    /// Gives the source back when it is not a 5.1 or 7.1 bed.
    pub fn new(bed: S, hrirs: &Arc<Hrirs>) -> Result<Binaural<S>, S> {
        let channels = bed.format().channels;
        match layout(channels) {
            Some(speakers) => Ok(Binaural {
                convolver: Convolver::new(hrirs, speakers),
                channels: usize::from(channels),
                raw: Vec::new(),
                bed,
            }),
            None => Err(bed),
        }
    }
}

impl<S: PcmSource> PcmSource for Binaural<S> {
    fn format(&self) -> TrackFormat {
        TrackFormat {
            channels: 2,
            ..self.bed.format()
        }
    }

    fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
        self.raw.clear();
        let Some((start, frames)) = self.bed.read_block(&mut self.raw)? else {
            return Ok(None);
        };
        for part in self.raw[..frames * self.channels].chunks(HOP * self.channels) {
            self.convolver.render(part, out);
        }
        Ok(Some((start, frames)))
    }

    fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
        self.convolver.reset();
        self.bed.seek(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bed {
        channels: u16,
        samples: Vec<i32>,
        at: usize,
        block: usize,
    }

    impl PcmSource for Bed {
        fn format(&self) -> TrackFormat {
            TrackFormat {
                rate: 48_000,
                channels: self.channels,
                bits: 24,
                total_frames: Some((self.samples.len() / usize::from(self.channels)) as u64),
            }
        }

        fn read_block(&mut self, out: &mut Vec<i32>) -> Result<Option<(u64, usize)>, SourceError> {
            let ch = usize::from(self.channels);
            let total = self.samples.len() / ch;
            let n = self.block.min(total - self.at);
            if n == 0 {
                return Ok(None);
            }
            out.extend_from_slice(&self.samples[self.at * ch..(self.at + n) * ch]);
            self.at += n;
            Ok(Some(((self.at - n) as u64, n)))
        }

        fn seek(&mut self, frame: u64) -> Result<(), SourceError> {
            self.at = frame as usize;
            Ok(())
        }
    }

    fn render(bed: Bed, hrirs: Hrirs) -> Vec<i32> {
        let mut b = Binaural::new(bed, &Arc::new(hrirs)).ok().expect("a bed");
        let mut out = Vec::new();
        while b.read_block(&mut out).unwrap().is_some() {}
        out
    }

    /// An impulse on one channel of a 7.1 bed.
    fn click(speaker: usize, frames: usize, block: usize) -> Bed {
        let mut samples = vec![0; frames * 8];
        samples[speaker] = 1 << 29;
        Bed {
            channels: 8,
            samples,
            at: 0,
            block,
        }
    }

    #[test]
    fn a_left_speaker_reaches_the_left_ear_first_and_louder() {
        let out = render(click(0, 512, 512), Hrirs::model(48_000));
        assert_eq!(out.len(), 512 * 2, "stereo, as long as the bed");
        let ear = |e: usize| {
            out.iter()
                .skip(e)
                .step_by(2)
                .map(|s| s.unsigned_abs())
                .collect::<Vec<_>>()
        };
        let first = |v: &[u32]| v.iter().position(|s| *s > 10_000).unwrap();
        assert!(first(&ear(0)) < first(&ear(1)));
        assert!(ear(0).iter().max() > ear(1).iter().max());
    }

    #[test]
    fn convolution_is_the_same_however_the_bed_is_cut_into_blocks() {
        let taps: Vec<f32> = (0..300).map(|i| ((i * 37 % 101) as f32 - 50.0) / 2000.0).collect();
        let hrirs = || Hrirs::measured((0..8).map(|_| (taps.clone(), taps.clone())).collect()).unwrap();
        let whole = render(click(2, 9_000, 9_000), hrirs());
        let cut = render(click(2, 9_000, 100), hrirs());
        assert!(whole.iter().zip(&cut).all(|(a, b)| a.abs_diff(*b) < 4_000));
        // An impulse comes out as the response itself.
        let scale = 1.0 / (2.0 * taps.iter().map(|x| x * x).sum::<f32>()).sqrt();
        for (i, t) in taps.iter().enumerate() {
            let want = f64::from(t * scale * GAIN) * 0.25;
            assert!((f64::from(cut[i * 2]) / 2_147_483_647.0 - want).abs() < 1e-4, "tap {i}");
        }
    }

    #[test]
    fn a_seek_forgets_what_the_earlier_audio_still_owed() {
        let mut b = Binaural::new(click(0, 256, 1), &Arc::new(Hrirs::model(48_000)))
            .ok()
            .unwrap();
        let mut out = Vec::new();
        b.read_block(&mut out).unwrap();
        b.seek(100).unwrap();
        out.clear();
        assert_eq!(b.read_block(&mut out).unwrap(), Some((100, 1)));
        assert!(out.iter().all(|s| s.unsigned_abs() < 100), "{out:?}");
    }

    #[test]
    fn only_a_bed_is_taken_and_full_scale_is_never_passed() {
        let stereo = Bed {
            channels: 2,
            samples: vec![0; 4],
            at: 0,
            block: 2,
        };
        assert!(Binaural::new(stereo, &Arc::new(Hrirs::model(48_000))).is_err());
        assert!(limit(40.0) <= 1.0 && limit(-40.0) >= -1.0 && limit(0.5) == 0.5);
    }
}

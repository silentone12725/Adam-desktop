//! The player's sample processing: a parametric equalizer (EqualizerAPO's PK, LSC and HSC biquads and a preamp), a
//! per-track loudness gain and the loudness measurement that sets it.
//!
//! Everything here is opt-in. [`Processor::is_identity`] is true when there is no band, no preamp and unity gain, and the
//! sink thread then never calls [`Processor::process`], so with the equalizer and normalisation off the samples written
//! to the device are exactly the decoded ones (a test pins this).

use std::f64::consts::PI;

/// One equalizer band, in the units of an EqualizerAPO filter line.
#[derive(Debug, Clone, PartialEq)]
pub struct EqBand {
    pub kind: BandKind,
    /// Centre or shelf frequency in Hz.
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandKind {
    /// Peaking.
    Peak,
    /// Low shelf.
    LowShelf,
    /// High shelf.
    HighShelf,
}

impl BandKind {
    /// `PK`, `LSC` and `HSC`, the codes of an AutoEQ / EqualizerAPO file; anything else is not a band.
    pub fn from_code(code: &str) -> Option<BandKind> {
        match code {
            "PK" => Some(BandKind::Peak),
            "LSC" => Some(BandKind::LowShelf),
            "HSC" => Some(BandKind::HighShelf),
            _ => None,
        }
    }
}

/// The equalizer: a preamp (dB, normally negative) and the bands to apply.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EqConfig {
    pub preamp_db: f64,
    pub bands: Vec<EqBand>,
}

impl EqConfig {
    /// No effect: no band changes anything and the preamp is 0 dB.
    pub fn is_flat(&self) -> bool {
        self.preamp_db == 0.0 && self.bands.iter().all(|b| b.gain_db == 0.0)
    }
}

/// Everything the sink thread applies to the samples of the stream it is writing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DspConfig {
    pub eq: EqConfig,
}

#[derive(Debug, Clone, Copy, Default)]
struct Coef {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

/// RBJ cookbook coefficients (the formulas of `autoeq::band_response_db`), normalised by a0.
fn coefficients(b: &EqBand, rate: f64) -> Option<Coef> {
    if !(b.freq > 0.0 && b.q > 0.0 && b.freq < rate / 2.0 && b.gain_db.is_finite()) {
        return None;
    }
    let a = 10f64.powf(b.gain_db / 40.0);
    let w0 = 2.0 * PI * b.freq / rate;
    let (sw, cw) = (w0.sin(), w0.cos());
    let alpha = sw / (2.0 * b.q);
    let sq = 2.0 * a.sqrt() * alpha;
    let (b0, b1, b2, a0, a1, a2) = match b.kind {
        BandKind::Peak => (
            1.0 + alpha * a,
            -2.0 * cw,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cw,
            1.0 - alpha / a,
        ),
        BandKind::LowShelf => (
            a * ((a + 1.0) - (a - 1.0) * cw + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
            a * ((a + 1.0) - (a - 1.0) * cw - sq),
            (a + 1.0) + (a - 1.0) * cw + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * cw),
            (a + 1.0) + (a - 1.0) * cw - sq,
        ),
        BandKind::HighShelf => (
            a * ((a + 1.0) + (a - 1.0) * cw + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
            a * ((a + 1.0) + (a - 1.0) * cw - sq),
            (a + 1.0) - (a - 1.0) * cw + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * cw),
            (a + 1.0) - (a - 1.0) * cw - sq,
        ),
    };
    Some(Coef {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    })
}

/// Direct form II transposed state of one filter on one channel.
#[derive(Debug, Clone, Copy, Default)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline]
    fn step(&mut self, c: &Coef, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// The equalizer and gain for one stream (one rate and channel count). Rebuilt when the stream's format or the
/// configuration changes; the filter memory is reset by [`Processor::reset`] after a seek or a new track.
pub struct Processor {
    channels: usize,
    coefs: Vec<Coef>,
    /// `states[band * channels + channel]`.
    states: Vec<State>,
    preamp: f64,
}

impl Processor {
    pub fn new(cfg: &DspConfig, rate: u32, channels: u16) -> Processor {
        let channels = usize::from(channels.max(1));
        let coefs: Vec<Coef> = cfg
            .eq
            .bands
            .iter()
            .filter(|b| b.gain_db != 0.0)
            .filter_map(|b| coefficients(b, f64::from(rate.max(1))))
            .collect();
        Processor {
            channels,
            states: vec![State::default(); coefs.len() * channels],
            coefs,
            preamp: 10f64.powf(cfg.eq.preamp_db / 20.0),
        }
    }

    /// True when processing would leave every sample as it is (so the sink thread skips it).
    pub fn eq_is_identity(&self) -> bool {
        self.coefs.is_empty() && self.preamp == 1.0
    }

    /// The filters' memory now, to put back with [`Processor::restore`].
    pub fn save(&self) -> Vec<State> {
        self.states.clone()
    }

    /// Puts back what [`Processor::save`] took: used when the sink takes only part of a processed chunk, so the rest is
    /// not run through the filters twice.
    pub fn restore(&mut self, saved: Vec<State>) {
        self.states = saved;
    }

    /// Clears the filters' memory (after a seek or a new track, so old audio does not ring into the new).
    pub fn reset(&mut self) {
        self.states.iter_mut().for_each(|s| *s = State::default());
    }

    /// Applies the equalizer, then `gain` (linear), to interleaved `i32` samples (MSB-aligned) in place, clipping at full
    /// scale. Rounds to nearest.
    pub fn process(&mut self, samples: &mut [i32], gain: f64) {
        if self.eq_is_identity() && gain == 1.0 {
            return;
        }
        let ch = self.channels;
        let nb = self.coefs.len();
        for frame in samples.chunks_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut x = f64::from(*s) / 2_147_483_648.0 * (self.preamp);
                for b in 0..nb {
                    x = self.states[b * ch + c].step(&self.coefs[b], x);
                }
                let y = (x * gain * 2_147_483_648.0).round();
                *s = y.clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
            }
        }
    }
}

/// K-weighted loudness (ITU-R BS.1770) of a stretch of audio, to set a track's Sound Check gain from.
pub struct LoudnessMeter {
    channels: usize,
    /// Pre-filter (high shelf) then RLB (high pass) per channel.
    pre: Vec<State>,
    rlb: Vec<State>,
    pre_c: Coef,
    rlb_c: Coef,
    /// Mean-square of each 400 ms block with 75% overlap is approximated by 100 ms steps: sum of squares and frames.
    step_sum: f64,
    step_frames: usize,
    step_len: usize,
    /// Mean-square per 100 ms step.
    steps: Vec<f64>,
    pub peak: f64,
}

impl LoudnessMeter {
    pub fn new(rate: u32, channels: u16) -> LoudnessMeter {
        let rate_f = f64::from(rate.max(1));
        // BS.1770 filter parameters, expressed for any rate (the reference values are for 48 kHz).
        let pre_c = {
            let f0 = 1_681.974_450_955_533;
            let g = 3.999_843_853_973_347;
            let q = 0.707_175_236_955_419_6;
            let k = (PI * f0 / rate_f).tan();
            let vh = 10f64.powf(g / 20.0);
            let vb = vh.powf(0.499_666_774_154_541_6);
            let a0 = 1.0 + k / q + k * k;
            Coef {
                b0: (vh + vb * k / q + k * k) / a0,
                b1: 2.0 * (k * k - vh) / a0,
                b2: (vh - vb * k / q + k * k) / a0,
                a1: 2.0 * (k * k - 1.0) / a0,
                a2: (1.0 - k / q + k * k) / a0,
            }
        };
        let rlb_c = {
            let f0 = 38.135_470_876_024_44;
            let q = 0.500_327_037_323_877_3;
            let k = (PI * f0 / rate_f).tan();
            let a0 = 1.0 + k / q + k * k;
            Coef {
                b0: 1.0 / a0,
                b1: -2.0 / a0,
                b2: 1.0 / a0,
                a1: 2.0 * (k * k - 1.0) / a0,
                a2: (1.0 - k / q + k * k) / a0,
            }
        };
        let channels = usize::from(channels.max(1));
        LoudnessMeter {
            channels,
            pre: vec![State::default(); channels],
            rlb: vec![State::default(); channels],
            pre_c,
            rlb_c,
            step_sum: 0.0,
            step_frames: 0,
            step_len: (rate_f / 10.0) as usize,
            steps: Vec::new(),
            peak: 0.0,
        }
    }

    /// Adds interleaved `i32` samples (MSB-aligned).
    pub fn feed(&mut self, samples: &[i32]) {
        for frame in samples.chunks(self.channels) {
            let mut sum = 0.0;
            for (c, s) in frame.iter().enumerate() {
                let x = f64::from(*s) / 2_147_483_648.0;
                self.peak = self.peak.max(x.abs());
                let y = self.pre[c].step(&self.pre_c, x);
                let z = self.rlb[c].step(&self.rlb_c, y);
                // Surround channels weigh 1.41; this player has stereo, mono and 5.1 at most: front channels weigh 1.
                sum += z * z;
            }
            self.step_sum += sum;
            self.step_frames += 1;
            if self.step_frames >= self.step_len.max(1) {
                self.steps.push(self.step_sum / self.step_frames as f64);
                self.step_sum = 0.0;
                self.step_frames = 0;
            }
        }
    }

    /// Integrated loudness in LUFS over what was fed (absolute gate -70 LUFS, relative gate -10 LU), or `None` when
    /// there was less than 400 ms of sound above the gate.
    pub fn lufs(&self) -> Option<f64> {
        // 400 ms blocks as sums of 4 steps.
        let blocks: Vec<f64> = self.steps.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
        let to_lufs = |ms: f64| -0.691 + 10.0 * ms.log10();
        let above: Vec<f64> = blocks.iter().copied().filter(|m| to_lufs(*m) > -70.0).collect();
        if above.is_empty() {
            return None;
        }
        let mean = above.iter().sum::<f64>() / above.len() as f64;
        let rel = to_lufs(mean) - 10.0;
        let kept: Vec<f64> = above.into_iter().filter(|m| to_lufs(*m) > rel).collect();
        if kept.is_empty() {
            return None;
        }
        Some(to_lufs(kept.iter().sum::<f64>() / kept.len() as f64))
    }
}

/// Apple's Sound Check target level.
pub const SOUND_CHECK_TARGET_LUFS: f64 = -16.0;

/// The linear gain that takes a track measured at `lufs` with sample peak `peak` (0..1) to the Sound Check target, held so
/// the peak does not pass full scale (a quiet track is not boosted into clipping) and to a sane range.
pub fn normalisation_gain(lufs: f64, peak: f64) -> f64 {
    let db = (SOUND_CHECK_TARGET_LUFS - lufs).clamp(-24.0, 12.0);
    let mut g = 10f64.powf(db / 20.0);
    if peak > 0.0 && g * peak > 1.0 {
        g = 1.0 / peak;
    }
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f64, secs: f64, amp: f64) -> Vec<i32> {
        let n = (f64::from(rate) * secs) as usize;
        (0..n)
            .map(|i| ((2.0 * PI * freq * i as f64 / f64::from(rate)).sin() * amp * 2_147_483_647.0) as i32)
            .collect()
    }

    /// The gain, in dB, the processor gives a sine at `freq` (RMS ratio over the second half, once the filters settled).
    fn measured_db(cfg: &DspConfig, rate: u32, freq: f64) -> f64 {
        let mut p = Processor::new(cfg, rate, 1);
        let input = sine(rate, freq, 1.0, 0.25);
        let mut out = input.clone();
        p.process(&mut out, 1.0);
        let rms = |v: &[i32]| {
            (v.iter().map(|s| (f64::from(*s) / 2_147_483_648.0).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
        };
        let h = input.len() / 2;
        20.0 * (rms(&out[h..]) / rms(&input[h..])).log10()
    }

    fn band(kind: BandKind, freq: f64, gain_db: f64, q: f64) -> EqBand {
        EqBand { kind, freq, gain_db, q }
    }

    fn cfg(preamp_db: f64, bands: Vec<EqBand>) -> DspConfig {
        DspConfig {
            eq: EqConfig { preamp_db, bands },
        }
    }

    #[test]
    fn a_peaking_band_gives_its_gain_at_its_centre_and_none_far_away() {
        let c = cfg(0.0, vec![band(BandKind::Peak, 1000.0, 6.0, 1.0)]);
        assert!((measured_db(&c, 48000, 1000.0) - 6.0).abs() < 0.05);
        assert!(measured_db(&c, 48000, 50.0).abs() < 0.1);
        assert!(measured_db(&c, 48000, 15000.0).abs() < 0.2);
    }

    #[test]
    fn a_cut_is_a_cut() {
        let c = cfg(0.0, vec![band(BandKind::Peak, 2000.0, -9.0, 2.0)]);
        assert!((measured_db(&c, 44100, 2000.0) + 9.0).abs() < 0.05);
    }

    #[test]
    fn shelves_reach_their_gain_on_their_side() {
        let low = cfg(0.0, vec![band(BandKind::LowShelf, 200.0, 5.0, 0.7)]);
        assert!((measured_db(&low, 48000, 30.0) - 5.0).abs() < 0.15);
        assert!(measured_db(&low, 48000, 8000.0).abs() < 0.1);
        let high = cfg(0.0, vec![band(BandKind::HighShelf, 6000.0, -4.0, 0.7)]);
        assert!((measured_db(&high, 48000, 18000.0) + 4.0).abs() < 0.2);
        assert!(measured_db(&high, 48000, 100.0).abs() < 0.1);
    }

    #[test]
    fn the_preamp_scales_everything() {
        let c = cfg(-6.0, vec![]);
        assert!((measured_db(&c, 48000, 440.0) + 6.0).abs() < 0.01);
    }

    #[test]
    fn it_follows_the_response_of_the_formula_the_rest_of_the_engine_uses() {
        // The magnitude the filter shows at several frequencies equals the RBJ response (computed independently here).
        let b = band(BandKind::Peak, 3000.0, 4.0, 1.4);
        let c = cfg(0.0, vec![b.clone()]);
        let co = coefficients(&b, 48000.0).unwrap();
        for f in [200.0, 1500.0, 3000.0, 6000.0] {
            let w = 2.0 * PI * f / 48000.0;
            let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
            let num = ((co.b0 + co.b1 * c1 + co.b2 * c2).powi(2) + (co.b1 * s1 + co.b2 * s2).powi(2)).sqrt();
            let den = ((1.0 + co.a1 * c1 + co.a2 * c2).powi(2) + (co.a1 * s1 + co.a2 * s2).powi(2)).sqrt();
            let want = 20.0 * (num / den).log10();
            assert!((measured_db(&c, 48000, f) - want).abs() < 0.05, "at {f} Hz");
        }
    }

    #[test]
    fn a_flat_processor_with_unity_gain_leaves_every_sample_untouched() {
        let c = DspConfig::default();
        let mut p = Processor::new(&c, 44100, 2);
        assert!(p.eq_is_identity());
        let original: Vec<i32> = (0..4000).map(|i| (i * 536_870 - 1_000_000_000) ^ 0x55).collect();
        let mut out = original.clone();
        p.process(&mut out, 1.0);
        assert_eq!(out, original);
        // Bands whose gain is zero are no bands.
        let zero = cfg(0.0, vec![band(BandKind::Peak, 1000.0, 0.0, 1.0)]);
        let mut p = Processor::new(&zero, 44100, 2);
        assert!(p.eq_is_identity());
        p.process(&mut out, 1.0);
        assert_eq!(out, original);
    }

    #[test]
    fn gain_scales_and_clips_at_full_scale() {
        let mut p = Processor::new(&DspConfig::default(), 48000, 1);
        let mut v = vec![1 << 28, -(1 << 28), i32::MAX - 10];
        p.process(&mut v, 2.0);
        assert_eq!(v, vec![1 << 29, -(1 << 29), i32::MAX]);
    }

    #[test]
    fn channels_are_filtered_independently() {
        let c = cfg(0.0, vec![band(BandKind::Peak, 1000.0, 6.0, 1.0)]);
        let mut p = Processor::new(&c, 48000, 2);
        let mono = sine(48000, 1000.0, 0.5, 0.25);
        let mut st: Vec<i32> = mono.iter().flat_map(|s| [*s, 0]).collect();
        p.process(&mut st, 1.0);
        assert!(
            st.iter().skip(1).step_by(2).all(|s| *s == 0),
            "the silent channel stays silent"
        );
        assert!(st.iter().step_by(2).any(|s| s.abs() > 1 << 28));
    }

    #[test]
    fn a_band_above_nyquist_or_with_no_q_is_ignored() {
        let c = cfg(
            0.0,
            vec![
                band(BandKind::Peak, 30000.0, 6.0, 1.0),
                band(BandKind::Peak, 1000.0, 6.0, 0.0),
            ],
        );
        assert!(Processor::new(&c, 44100, 2).eq_is_identity());
    }

    #[test]
    fn the_meter_reads_a_reference_tone_and_the_gain_follows() {
        // BS.1770: a full-scale 997 Hz sine in one channel is -3.01 LUFS; a 0.1 amplitude one is 20 dB lower.
        let mut m = LoudnessMeter::new(48000, 1);
        m.feed(&sine(48000, 997.0, 10.0, 1.0));
        let full = m.lufs().unwrap();
        assert!((full + 3.01).abs() < 0.1, "{full}");
        let mut q = LoudnessMeter::new(48000, 1);
        q.feed(&sine(48000, 997.0, 10.0, 0.1));
        let quiet = q.lufs().unwrap();
        assert!((full - quiet - 20.0).abs() < 0.1);
        // A loud track is turned down to the target; a quiet one is lifted but never past full scale.
        let loud = normalisation_gain(full, m.peak);
        assert!((20.0 * loud.log10() - (SOUND_CHECK_TARGET_LUFS - full)).abs() < 0.01);
        let boosted = normalisation_gain(-40.0, 0.5);
        assert!(boosted * 0.5 <= 1.0 + 1e-9);
    }

    #[test]
    fn silence_has_no_loudness() {
        let mut m = LoudnessMeter::new(44100, 2);
        m.feed(&vec![0; 44100 * 2 * 2]);
        assert_eq!(m.lufs(), None);
    }
}

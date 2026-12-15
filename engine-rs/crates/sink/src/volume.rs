/// Software volume (decision D4): a dB-linear taper applied just before `write`, so every backend gets it and none has to
/// implement it. 1 is -59.4 dB and 100 is unity; 0 is silence (the spec's code returns 0.0 there, although its comment
/// says -60 dB: the code is followed, so a slider at 0 is a mute). 100 is the only value that
/// does not touch the samples at all: [`VolumeCurve::apply`] returns before the multiply, so the untouched-at-maximum
/// claim holds at the integer level, not only numerically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeCurve {
    percent: u8,
}

impl VolumeCurve {
    pub const UNITY: VolumeCurve = VolumeCurve { percent: 100 };

    /// Values above 100 are 100.
    pub fn new(percent: u8) -> VolumeCurve {
        VolumeCurve {
            percent: percent.min(100),
        }
    }

    pub fn percent(&self) -> u8 {
        self.percent
    }

    pub fn is_unity(&self) -> bool {
        self.percent == 100
    }

    /// Linear gain; `percent == 0` is 0.0, the only discontinuity.
    pub fn gain(&self) -> f64 {
        if self.percent == 0 {
            return 0.0;
        }
        let db = -60.0 * f64::from(100 - i32::from(self.percent)) / 100.0;
        10f64.powf(db / 20.0)
    }

    /// Scales `samples` in place, rounding to nearest (never truncating). A no-op at 100%.
    pub fn apply(&self, samples: &mut [i32]) {
        if self.percent == 100 {
            return;
        }
        let g = self.gain();
        for s in samples.iter_mut() {
            *s = (f64::from(*s) * g).round() as i32;
        }
    }
}

impl Default for VolumeCurve {
    fn default() -> Self {
        VolumeCurve::UNITY
    }
}

//! Headphone EQ transitions and stereo-linked level control. Calculate
//! coefficients when settings change. Keep the two ears in balance.
use super::{Pair, Plan, Tone};

pub(in crate::catalog::levels::surround::dsp) struct Equalizer {
    active: [Tone; 12],
    previous: [Tone; 12],
    requested: [Tone; 12],
    pending: bool,
    fade: f32,
}
impl Equalizer {
    pub fn new(rate: u32, plan: Plan) -> Self {
        let mut eq = Self {
            active: [Tone::new(); 12],
            previous: [Tone::new(); 12],
            requested: [Tone::new(); 12],
            pending: false,
            fade: 0.,
        };
        eq.set(rate, plan);
        eq.active = eq.requested;
        eq.pending = false;
        eq
    }
    pub fn set(&mut self, rate: u32, p: Plan) {
        let rate = rate as f32;
        for (i, hz) in [
            31., 63., 125., 250., 500., 1000., 2000., 4000., 8000., 16000.,
        ]
        .into_iter()
        .enumerate()
        {
            self.requested[i].set(rate, hz, f32::from(p.eq[i]), 1.4);
        }
        self.requested[10].set(rate, 90., 0.08 * f32::from(p.bass), 0.7);
        self.requested[11].set(rate, 2400., 0.06 * f32::from(p.voice), 0.8);
        self.pending = true;
    }
    /// Steady-state power gain of the same biquads used for playback.
    /// Evaluate in f64 to avoid cancellation near the first bass band.
    pub(super) fn power(&self, cos: f64, sin: f64) -> f64 {
        let energy = |[x, y, z]: [f32; 3]| {
            let (x, y, z) = (f64::from(x), f64::from(y), f64::from(z));
            // Multiplying by a unit phase centres the polynomial on y.
            (y + (x + z) * cos).powi(2) + ((x - z) * sin).powi(2)
        };
        self.active
            .iter()
            .filter(|tone| tone.gain != 0.)
            .map(|tone| {
                let [a, b] = tone.band.a;
                energy(tone.band.b) / energy([1., a, b])
            })
            .product()
    }
    pub fn apply(&mut self, sample: Pair, step: f32) -> Pair {
        if self.pending && self.fade == 0. {
            // Coalesce edits made during a transition. Copy the filter
            // state for unchanged bands instead of restarting their tails.
            self.pending = false;
            self.previous = self.active;
            for (band, requested) in self.active.iter_mut().zip(&self.requested) {
                if band.gain != requested.gain {
                    *band = *requested;
                    self.fade = 1.;
                }
            }
        }
        let mut out = sample;
        for band in &mut self.active {
            out = band.apply(out);
        }
        if self.fade > 0. {
            let mut old = sample;
            for band in &mut self.previous {
                old = band.apply(old);
            }
            out = std::array::from_fn(|i| out[i] + (old[i] - out[i]) * self.fade);
            self.fade = (self.fade - step).max(0.);
        }
        out
    }
}

pub(in crate::catalog::levels::surround::dsp) struct Limiter {
    gain: f32,
    hold: u32,
    hold_frames: u32,
    release: f32,
}
impl Limiter {
    pub fn new(rate: u32) -> Self {
        Self {
            gain: 1.,
            hold: 0,
            hold_frames: rate / 100,
            release: 1. - (-1. / (rate as f32 * 0.1)).exp(),
        }
    }
    pub fn apply(&mut self, sample: Pair, ceiling: f32) -> Pair {
        if self.hold != 0 {
            self.hold -= 1;
        } else {
            self.gain += (1. - self.gain) * self.release;
        }
        // Respond to a peak on this sample. Hold across successive bass
        // transients, then ease back up without buffering a lookahead.
        let peak = sample[0].abs().max(sample[1].abs());
        if peak * self.gain > ceiling {
            self.gain = ceiling / peak;
            self.hold = self.hold_frames;
        }
        sample.map(|v| (v * self.gain).clamp(-ceiling, ceiling))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transient_protection_keeps_the_stereo_ratio_and_recovers_without_boost() {
        let mut limiter = Limiter::new(48_000);
        let quiet = [0.2, -0.05];
        assert_eq!(limiter.apply(quiet, 0.98), quiet);
        assert_eq!(limiter.apply([4., -1.], 0.98), [0.98, -0.245]);
        let mut last = 0.;
        for _ in 0..48_000 {
            let [l, r] = limiter.apply(quiet, 0.98);
            assert!(l >= last && l <= quiet[0]);
            assert_eq!(l, -4. * r);
            last = l;
        }
        assert!(last > 0.199);
    }
}

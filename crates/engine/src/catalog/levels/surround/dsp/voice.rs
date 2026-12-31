//! Low-latency preview. No audio leaves the input/output stream pair.
//! Smooth the gate and compressor gains rather than hard-switching samples.
use super::super::voice::Plan;
use super::{
    Band, Pair, clean,
    headphones::{Limiter, Tone},
};

/// Trip after ten consecutive loud 20 ms windows. A brief consonant or
/// device click should not stop monitoring. No endpoint queries here.
pub(super) struct Feedback {
    window: u32,
    count: u32,
    energy: f32,
    loud: u8,
}
impl Feedback {
    pub(super) fn new(rate: u32) -> Self {
        Self {
            window: (rate / 50).max(1),
            count: 0,
            energy: 0.,
            loud: 0,
        }
    }

    pub(super) fn tripped(&mut self, sample: f32) -> bool {
        self.energy += sample * sample;
        self.count += 1;
        if self.count >= self.window {
            if self.energy >= 0.25 * 0.25 * self.window as f32 {
                self.loud = self.loud.saturating_add(1);
            } else {
                self.loud = 0;
            }
            self.count = 0;
            self.energy = 0.;
        }
        self.loud >= 10
    }
}

// Local 80 Hz Butterworth, independent of any filter before the ADC.
// Ramp between dry and filtered audio to avoid a click when comparing.
struct HighPass {
    band: Band,
    wet: f32,
    step: f32,
}
impl HighPass {
    fn new(rate: f32) -> Self {
        let (s, c) = (std::f32::consts::TAU * 80. / rate).sin_cos();
        let alpha = s * std::f32::consts::FRAC_1_SQRT_2;
        let a0 = 1. + alpha;
        let b = (1. + c) / (2. * a0);
        Self {
            band: Band {
                b: [b, -2. * b, b],
                a: [-2. * c / a0, (1. - alpha) / a0],
                ..Default::default()
            },
            wet: 0.,
            step: 200. / rate,
        }
    }
    fn apply(&mut self, frame: Pair, enabled: bool) -> Pair {
        if self.wet == 0. && !enabled {
            return frame;
        }
        self.wet = (self.wet + if enabled { self.step } else { -self.step }).clamp(0., 1.);
        if self.wet == 0. {
            self.band.z = [[0.; 2]; 2];
            return frame;
        }
        let filtered = self.band.apply(frame);
        std::array::from_fn(|i| frame[i] + (filtered[i] - frame[i]) * self.wet)
    }
}

pub(super) struct Monitor {
    rate: f32,
    plan: Plan,
    tone: [Tone; 12],
    high_pass: HighPass,
    limiter: Limiter,
    level: f32,
    gain: f32,
    decay: f32,
    release: f32,
    attack: f32,
    threshold: f32,
    noise: f32,
}
impl Monitor {
    pub(super) fn new(rate: u32, plan: Plan) -> Self {
        let rate = rate as f32;
        let coeff = |seconds: f32| 1. - (-1. / (rate * seconds)).exp();
        let mut m = Self {
            rate,
            plan: Plan::default(),
            tone: std::array::from_fn(|_| Tone::new()),
            high_pass: HighPass::new(rate),
            limiter: Limiter::new(rate as u32),
            level: 0.,
            gain: 0.,
            decay: coeff(0.12),
            release: coeff(0.035),
            attack: coeff(0.002),
            threshold: 0.,
            noise: 0.,
        };
        m.update(plan);
        m
    }
    pub(super) fn update(&mut self, p: Plan) {
        for (i, &hz) in p.hz.iter().enumerate() {
            if self.plan.hz[i] != hz {
                self.tone[i] = Tone::new();
            }
            self.tone[i].set(self.rate, f32::from(hz), f32::from(p.eq[i]), 1.41);
        }
        self.tone[10].set(self.rate, 2500., f32::from(p.clarity) * 0.06, 0.86);
        self.tone[11].set(self.rate, 120., -f32::from(p.denoise) * 0.09, 0.75);
        self.threshold = if let Some(gate) = p.gate {
            10_f32.powf((-60. + f32::from(gate) * 0.4) / 20.)
        } else {
            0.
        };
        self.noise = f32::from(p.denoise) / 100.;
        if self.plan.limiter && !p.limiter {
            self.limiter = Limiter::new(self.rate as u32);
        }
        self.plan = p;
    }
    pub(super) fn process(&mut self, mut frame: Pair) -> Pair {
        frame = self.high_pass.apply(frame, self.plan.high_pass);
        for t in &mut self.tone {
            frame = t.apply(frame);
        }
        let peak = frame[0].abs().max(frame[1].abs());
        self.level = peak.max(self.level * (1. - self.decay));
        let mut target = 1.;
        if self.level < self.threshold {
            target = (self.level / self.threshold).powi(3)
        }
        // Reduce steady low-level noise and bring louder consonants through.
        if self.noise > 0. {
            target *= 1. - self.noise * (1. - self.level / (0.004 + 0.026 * self.noise)).max(0.);
        }
        if self.plan.normalize > 0 {
            let compression = (0.24 / self.level.max(0.08)).clamp(0.25, 3.);
            target *= 1. + (compression - 1.) * (f32::from(self.plan.normalize) / 100.);
        }
        self.gain += (target - self.gain)
            * if target > self.gain || peak > 0.35 {
                self.attack
            } else {
                self.release
            };
        if self.plan.limiter {
            frame = self.limiter.apply(frame, 0.8);
        }
        frame.map(|v| clean(v * self.gain))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn response(p: Plan, hz: f32, amp: f32) -> f32 {
        let mut m = Monitor::new(48000, p);
        let mut peak = 0_f32;
        for n in 0..9600 {
            let f = (std::f32::consts::TAU * hz * n as f32 / 48000.).sin() * amp;
            let v = m.process([f; 2]);
            assert!(v[0].abs() <= 1. && v[0] == v[1]);
            if n >= 4800 {
                peak = peak.max(v[0].abs())
            }
        }
        peak
    }
    #[test]
    fn seiren_digital_filters_preserve_voice_and_can_be_bypassed() {
        let dry = Plan::default();
        let filters = Plan {
            high_pass: true,
            limiter: true,
            ..dry
        };
        assert!(response(filters, 20., 0.2) < 0.015);
        assert!((response(filters, 80., 0.2) - 0.1414).abs() < 0.004);
        assert!((response(filters, 1000., 0.2) - 0.2).abs() < 0.001);
        for rate in [44_100, 48_000, 96_000] {
            let mut mic = Monitor::new(rate, filters);
            for n in 0..rate / 2 {
                let s = (std::f32::consts::TAU * 450. * n as f32 / rate as f32).sin();
                let [l, r] = mic.process([s, -s * 0.5]);
                assert!(l.abs() <= 0.8 && l == -2. * r);
            }
            mic.update(dry);
            for _ in 0..rate / 100 {
                mic.process([0.99; 2]);
            }
            assert!((mic.process([0.99; 2])[0] - 0.99).abs() < 0.001);
            mic.update(Plan {
                limiter: true,
                ..dry
            });
            assert!((mic.process([0.99; 2])[0] - 0.8).abs() < 0.001);
        }
    }
    #[test]
    fn gate_denoise_clarity_normalization_and_eq_change_the_preview() {
        let raw = Plan::default();
        assert!((response(raw, 1000., 0.2) - 0.2).abs() < 0.001);
        assert!(
            response(
                Plan {
                    gate: Some(75),
                    ..raw
                },
                1000.,
                0.002
            ) < 0.0001
        );
        let floor = response(
            Plan {
                gate: Some(0),
                ..raw
            },
            1000.,
            0.0005,
        );
        assert!(floor < 0.25 * response(raw, 1000., 0.0005));
        assert!(
            response(
                Plan {
                    gate: Some(100),
                    ..raw
                },
                1000.,
                0.02
            ) < 0.1
                * response(
                    Plan {
                        gate: Some(50),
                        ..raw
                    },
                    1000.,
                    0.02
                )
        );
        assert!(
            response(
                Plan {
                    denoise: 100,
                    ..raw
                },
                120.,
                0.005
            ) < 0.001
        );
        assert!(
            response(
                Plan {
                    clarity: 100,
                    ..raw
                },
                2500.,
                0.2
            ) > 0.35
        );
        assert!(
            response(
                Plan {
                    normalize: 100,
                    ..raw
                },
                500.,
                0.7
            ) < 0.35
        );
        let mut eq = raw;
        eq.hz[3] = 750;
        eq.eq[3] = 6;
        assert!(response(eq, 750., 0.2) > 0.35);
        assert!(response(eq, 750., 1.) <= 1.);
    }
}

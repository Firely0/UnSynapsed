//! Headphone rendering using the diffuse-field MIT KEMAR measurements
//! by Bill Gardner and Keith Martin. See assets/audio/README.md.
use super::{Band, Frame, Mode, Pair, TAU, spatial::Plan};

mod dynamics;
mod hrtf;
use dynamics::{Equalizer, Limiter};
use hrtf::{Filter, Responses};

#[derive(Clone, Copy)]
pub(super) struct Tone {
    band: Band,
    gain: f32,
}
impl Tone {
    pub(super) fn new() -> Self {
        Self {
            band: Band::default(),
            gain: 0.,
        }
    }
    pub(super) fn set(&mut self, rate: f32, hz: f32, db: f32, q: f32) {
        if self.gain == db {
            return;
        }
        self.gain = db;
        if db == 0. {
            return;
        }
        let (s, c) = (TAU * hz.min(rate * 0.46) / rate).sin_cos();
        let a = 10_f32.powf(db / 40.);
        let alpha = s / (2. * q);
        let norm = 1. + alpha / a;
        self.band = Band {
            b: [
                (1. + alpha * a) / norm,
                -2. * c / norm,
                (1. - alpha * a) / norm,
            ],
            a: [-2. * c / norm, (1. - alpha / a) / norm],
            z: [[0.; 2]; 2],
        };
    }
    pub(super) fn apply(&mut self, v: Pair) -> Pair {
        if self.gain == 0. {
            v
        } else {
            self.band.apply(v)
        }
    }
}
pub(super) struct Renderer {
    pub(super) preserve_stereo: bool,
    responses: Responses,
    speakers: [Filter; 11],
    eq: Equalizer,
    limiter: Limiter,
    blend: f32,
    gains: [f32; 8],
    distance: f32,
    competitive: f32,
    normalize: f32,
    step: f32,
    plan: Plan,
    order: [usize; 11],
    envelope: f32,
    attack: f32,
    release: f32,
    noise: u32,
    rate: u32,
}
impl Renderer {
    pub fn new(rate: u32, p: Plan) -> Self {
        let responses = Responses::new(rate);
        let mut r = Self {
            preserve_stereo: false,
            speakers: std::array::from_fn(|_| Filter::new(&responses)),
            responses,
            eq: Equalizer::new(rate, p),
            limiter: Limiter::new(rate),
            blend: f32::from(p.enabled),
            gains: p.levels.map(|v| f32::from(v) * 0.01),
            distance: f32::from(p.distance) * 0.01,
            competitive: f32::from(p.competitive),
            normalize: f32::from(p.normalize) * 0.01,
            step: 200. / rate as f32,
            plan: p,
            order: p.order(),
            envelope: 0.25,
            attack: 1. - (-1. / (rate as f32 * 0.006)).exp(),
            release: 1. - (-1. / (rate as f32 * 0.45)).exp(),
            noise: 75,
            rate,
        };
        r.update(p);
        r
    }
    pub fn update(&mut self, p: Plan) {
        if self.plan.eq != p.eq || self.plan.bass != p.bass || self.plan.voice != p.voice {
            self.eq.set(self.rate, p);
        }
        self.order = p.order();
        self.plan = p;
        for (i, s) in self.speakers.iter_mut().enumerate() {
            s.set(&self.responses, p.angles[i], i >= 7);
        }
    }
    /// Apply only after master gain and the endpoint EQ so turning down the
    /// volume creates headroom for correlated channels and boosted bands.
    pub fn output(&mut self, sample: Pair) -> Pair {
        self.limiter.apply(sample, 0.98)
    }
    pub fn channel(&self, frame: u64, mode: Mode) -> Option<usize> {
        if let Mode::Audition { height, channel } = mode {
            let n = (frame / u64::from(self.rate)) as usize;
            if let Some(index) = channel {
                return (n == 0).then_some(usize::from(index));
            }
            self.order
                .iter()
                .copied()
                .filter(|&i| height || i < 7)
                .nth(n)
        } else {
            None
        }
    }
    fn test_sound(&mut self, frame: u64) -> f32 {
        let local = (frame % u64::from(self.rate)) as f32 / self.rate as f32;
        if local > 0.74 {
            return 0.;
        }
        // A quiet, gently gated broadband pulse makes ear-to-ear timing and
        // the pinna's frequency response audible even at low volume.
        self.noise = self.noise.wrapping_mul(1664525).wrapping_add(1013904223);
        let noise = self.noise as i32 as f32 / i32::MAX as f32;
        let note = (TAU * (410. + local * 750.) * local).sin();
        (noise * 0.044 + note * 0.022) * (local * 30.).min(1.) * ((0.74 - local) * 12.).min(1.)
    }

    pub fn stereo(&mut self, mut input: Frame, frame: u64, mode: Mode) -> Pair {
        let mut x = [0.; 11];
        let test = matches!(mode, Mode::Audition { .. });
        if test {
            if let Some(i) = self.channel(frame, mode) {
                x[i] = self.test_sound(frame);
            }
        } else {
            // Slew in 5 ms at every endpoint rate. This is after the source
            // meters and any stereo expansion, before HRTF or downmix.
            for ((sample, gain), percent) in input
                .surround
                .iter_mut()
                .zip(&mut self.gains)
                .zip(self.plan.levels)
            {
                let goal = f32::from(percent) * 0.01;
                *gain += (goal - *gain).clamp(-self.step, self.step);
                *sample *= *gain;
            }
            x[..7].copy_from_slice(
                &super::super::system::SPEAKER_CHANNELS.map(|i| input.surround[i]),
            );
        }
        let low = if !test { input.surround[3] * 0.32 } else { 0. };
        // Keep subwoofer content centred in both paths. Take 5 ms to switch
        // between the virtual speakers and the conventional stereo mix.
        let ramp = |v: &mut f32, target: f32| {
            *v += (target - *v).clamp(-self.step, self.step);
        };
        ramp(&mut self.distance, f32::from(self.plan.distance) * 0.01);
        ramp(&mut self.competitive, f32::from(self.plan.competitive));
        ramp(&mut self.normalize, f32::from(self.plan.normalize) * 0.01);
        let mut y = [low; 2];
        if self.plan.enabled || self.blend > 0. {
            for (s, sample) in self.speakers.iter_mut().zip(x) {
                s.add(sample, &mut y);
            }
            let normal = 1. - self.distance * 0.18;
            let width = normal + (1.18 - normal) * self.competitive;
            let centre = (y[0] + y[1]) * 0.5;
            let level = 0.54 - self.distance * 0.16;
            y = y.map(|v| (centre + (v - centre) * width) * level);
            ramp(&mut self.blend, f32::from(self.plan.enabled));
            if self.blend == 0. {
                for s in &mut self.speakers {
                    s.clear();
                }
            }
        }
        if self.blend < 1. {
            let k = std::f32::consts::FRAC_1_SQRT_2;
            // A stereo Blade EQ at 0 dB preserves the front channels.
            // Surround contributions still use the downmix headroom.
            let front = if self.preserve_stereo { 1. } else { 0.6 };
            let dry = [
                low + x[6] * front + (x[0] + x[4] + x[5] + x[9] + x[10]) * k * 0.6,
                low + x[1] * front + (x[0] + x[2] + x[3] + x[7] + x[8]) * k * 0.6,
            ];
            y = std::array::from_fn(|i| dry[i] + (y[i] - dry[i]) * self.blend);
        }
        y = self.eq.apply(y, self.step);
        // Track even while normalization is off. Enabling it in the middle
        // of a loud passage must not apply a stale quiet-passage gain.
        let peak = y[0].abs().max(y[1].abs());
        self.envelope += (peak - self.envelope)
            * if peak > self.envelope {
                self.attack
            } else {
                self.release
            };
        if self.normalize > 0. {
            let level = (0.22 / self.envelope.max(0.005)).sqrt().clamp(0.15, 2.);
            let gain = 1. + (level - 1.) * self.normalize;
            for sample in &mut y {
                *sample *= gain;
            }
        }
        if test || mode == Mode::Test {
            self.limiter.apply(y, 0.08)
        } else {
            y
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surround_voice_locations_stay_bounded_and_feedback_follows_the_audition() {
        let mut p = Plan {
            normalize: 100,
            eq: [12; 10],
            bass: 100,
            voice: 100,
            ..Default::default()
        };
        p.angles[0] = -15;
        let mut r = Renderer::new(48000, p);
        let mode = Mode::Audition {
            height: true,
            channel: None,
        };
        let order = p.order();
        assert_eq!(order[0], 1);
        for (i, &n) in order.iter().enumerate() {
            let start = i as u64 * 48000;
            assert_eq!(r.channel(start, mode), Some(n));
            let mut max = 0f32;
            for t in start..start + 1024 {
                for out in r.stereo(Frame::default(), t, mode) {
                    max = max.max(out.abs());
                    assert!(out.is_finite() && out.abs() <= 0.08);
                }
            }
            assert!(max > 0.001);
        }
        assert!(r.channel(11 * 48000, mode).is_none());
        assert!(r.channel(0, Mode::Live).is_none());
    }
    #[test]
    fn seven_channel_monitor_does_not_drop_the_centre_or_low_frequency_channel() {
        for channel in 0..8 {
            let mut r = Renderer::new(48000, Plan::default());
            let mut power = 0.;
            for i in 0..256 {
                let a = Frame::from(8, |c| if c == channel && i == 0 { 0.5 } else { 0. });
                let v = r.stereo(a, i, Mode::Live);
                power += v.iter().map(|x| x * x).sum::<f32>();
            }
            assert!(power > 0.001);
        }
    }
}

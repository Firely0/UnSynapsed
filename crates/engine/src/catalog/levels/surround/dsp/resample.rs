//! Band-limited conversion for the two independent clocks in a headphone
//! session. Build the phase table before opening playback. The render path
//! only appends to a fixed history and interpolates adjacent rows.
use super::Frame;
use std::f64::consts::PI;

const PHASES: usize = 256;
const RADIUS: usize = 24;

/// Low-pass impulse with a Blackman window. The transition band has to
/// fit below the lower Nyquist frequency, including clock correction.
pub(super) fn kernel(x: f64, cutoff: f64, radius: f64) -> f64 {
    if x.abs() >= radius {
        return 0.;
    }
    if x == 0. {
        return cutoff;
    }
    let phase = PI * x;
    let window = (phase / radius).cos();
    (phase * cutoff).sin() / phase * (0.34 + 0.5 * window + 0.16 * window * window)
}

pub(super) struct Converter {
    phases: Box<[f32]>,
    history: Box<[Frame]>,
    oldest: usize,
    taps: usize,
}

impl Converter {
    pub fn new(source: u32, rate: u32) -> Self {
        // Playback devices accept 32–192 kHz. Stretch the filter when
        // decimating so the group delay stays below 0.75 ms at all rates.
        let ratio = (f64::from(source) / f64::from(rate.max(1))).clamp(1., 6.);
        let radius = (RADIUS as f64 * ratio).ceil() as usize;
        let taps = 2 * radius;
        let mut phases = vec![0.; (PHASES + 1) * taps].into_boxed_slice();
        for (n, row) in phases.chunks_exact_mut(taps).enumerate() {
            let center = (radius - 1) as f64 + n as f64 / PHASES as f64;
            let mut total = 0.;
            for (i, v) in row.iter_mut().enumerate() {
                let weight = kernel(i as f64 - center, 0.93 / ratio, radius as f64);
                *v = weight as f32;
                total += weight;
            }
            for v in row {
                *v /= total as f32;
            }
        }
        Self {
            phases,
            history: vec![Frame::default(); 2 * taps].into_boxed_slice(),
            oldest: 0,
            taps,
        }
    }

    pub fn reset(&mut self, a: Frame, b: Frame) {
        self.history.fill(Frame::default());
        self.oldest = 0;
        self.push(a);
        self.push(b);
    }

    pub fn tail_frames(&self) -> usize {
        self.taps - 1
    }

    pub fn push(&mut self, frame: Frame) {
        self.history[self.oldest] = frame;
        self.history[self.oldest + self.taps] = frame;
        self.oldest = (self.oldest + 1) % self.taps;
    }

    pub fn sample(&self, position: f64) -> Frame {
        let phase = PHASES as f64 * position;
        let row = (phase as usize).min(PHASES - 1);
        let fraction = (phase - row as f64) as f32;
        let (a, b) = self.phases[row * self.taps..].split_at(self.taps);
        let mut out = Frame::default();
        for ((x, &begin), &end) in self.history[self.oldest..].iter().zip(a).zip(b) {
            let w = begin + (end - begin) * fraction;
            for i in 0..out.surround.len() {
                out.surround[i] += w * x.surround[i];
            }
            for i in 0..2 {
                out.front[i] += w * x.front[i];
                out.rear[i] += w * x.rear[i];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Input, Tap};
    use super::*;

    fn gain(source: u32, rate: u32, hz: f64) -> f32 {
        let tap = Tap::new(source);
        let mut input = Input::headphones(tap.clone(), rate);
        let mut frames = [Frame::default(); 256];
        let mut energy = 0.;
        let mut n = 0;
        let mut sent = 0;
        for block in 0..10 {
            let count = source as usize / 25
                + ((block + 1) * frames.len() * source as usize / rate as usize);
            tap.feed((count - sent) * 2, 2, |i| {
                if i % 2 == 0 {
                    let time = (sent + i / 2) as f64 / f64::from(source);
                    (2. * PI * hz * time).sin() as f32
                } else {
                    0.25
                }
            });
            sent = count;
            input.read(&mut frames, rate);
            if block > 0 {
                for frame in frames {
                    energy += frame.surround[0].powi(2);
                    assert!((frame.surround[1] - 0.25).abs() < 0.00001);
                    assert_eq!(frame.surround[2..], [0.; 10]);
                    n += 1;
                }
            }
        }
        (2. * energy / n as f32).sqrt()
    }

    #[test]
    fn headphone_conversion_retains_treble_and_rejects_aliases_at_mismatched_rates() {
        for (source, output) in [(44_100, 48_000), (48_000, 44_100), (48_000, 48_000)] {
            assert!((gain(source, output, 18_000.) - 1.).abs() < 0.005);
        }
        // A linear interpolator aliases these signals into the audible band.
        assert!(gain(96_000, 48_000, 32_000.) < 0.001);
        assert!(gain(192_000, 32_000, 66_000.) < 0.001);
    }

    #[test]
    fn large_capture_bursts_do_not_restart_the_resampler_each_callback() {
        let tap = Tap::new(48_000);
        let mut input = Input::headphones(tap.clone(), 48_000);
        let mut block = [Frame::default(); 256];
        for i in 0..8 {
            // The capture clock loses one frame per 85 ms output block.
            tap.feed(4095, 1, |_| 0.25);
            for part in 0..16 {
                input.read(&mut block, 48_000);
                if i != 0 || part != 0 {
                    assert!(block.iter().all(|x| (x.front[0] - 0.25).abs() < 1e-5));
                }
            }
            assert!(tap.data.len() < 1920);
        }
    }

    #[test]
    fn converter_adds_less_than_one_millisecond_and_clears_on_discontinuity() {
        for (source, rate) in [(32_000, 192_000), (48_000, 48_000), (192_000, 32_000)] {
            let tap = Tap::new(source);
            let mut input = Input::headphones(tap.clone(), rate);
            let mut block = [Frame::default(); 256];
            tap.feed(source as usize / 25, 1, |i| f32::from(i == 0));
            input.read(&mut block, rate);
            let (peak, f) = block
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.front[0].abs().total_cmp(&b.front[0].abs()))
                .unwrap();
            assert!(f.front[0].abs() > 0.08 && peak < rate as usize / 1000);
            tap.feed(source as usize / 4, 1, |_| 0.25);
            input.read(&mut block, rate);
            tap.feed(source as usize / 4, 1, |_| 0.);
            input.read(&mut block, rate);
            assert!(block.iter().all(|f| f.surround == [0.; 12]));
        }
    }
}

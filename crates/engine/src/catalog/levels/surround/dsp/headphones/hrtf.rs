//! Resample the 66 KEMAR responses once before playback, then interpolate
//! speaker positions without allocating or rebuilding a filter bank.
use super::super::resample::kernel;
use super::Pair;

const DATA: &[u8; 66 * 512] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/audio/kemar-diffuse.pcm"
));
const UPPER: [u16; 29] = [
    0, 6, 13, 19, 26, 32, 39, 45, 51, 58, 64, 71, 77, 84, 90, 96, 103, 109, 116, 122, 129, 135,
    141, 148, 154, 161, 167, 174, 180,
];

fn response(direction: usize, sample: usize, ear: usize) -> f32 {
    let offset = direction * 512 + 4 * sample + ear * 2;
    f32::from(i16::from_le_bytes([DATA[offset], DATA[offset + 1]])) / 32768.
}

pub(super) struct Responses {
    data: Box<[Pair]>,
    len: usize,
    step: f32,
}
impl Responses {
    pub fn new(rate: u32) -> Self {
        let len = (rate as usize * 128).div_ceil(44_100);
        let mut data = vec![[0.; 2]; 66 * len].into_boxed_slice();
        let ratio = f64::from(rate) / 44_100.;
        let cutoff = if ratio < 1. { 0.93 * ratio } else { 1. };
        // An impulse response is a sequence of filter coefficients.
        // Preserve its integral when changing the sample spacing.
        for i in 0..len {
            let x = i as f64 / ratio;
            for j in 0..128 {
                let w = kernel(j as f64 - x, cutoff, 24. / ratio.min(1.)) / ratio;
                if w.abs() < 1e-10 {
                    continue;
                }
                for (direction, row) in data.chunks_exact_mut(len).enumerate() {
                    for (ear, sample) in row[i].iter_mut().enumerate() {
                        *sample += response(direction, j, ear) * w as f32;
                    }
                }
            }
        }
        Self {
            data,
            len,
            step: 200. / rate as f32,
        }
    }

    fn get(&self, index: usize) -> &[Pair] {
        &self.data[index * self.len..(index + 1) * self.len]
    }
}

pub(super) struct Filter {
    kernel: Vec<Pair>,
    previous: Vec<Pair>,
    fade: f32,
    step: f32,
    history: Vec<f32>,
    pos: usize,
    left: usize,
    angle: i16,
}
impl Filter {
    pub fn new(bank: &Responses) -> Self {
        let n = bank.len;
        Self {
            kernel: vec![[0.; 2]; n],
            previous: vec![[0.; 2]; n],
            fade: 0.,
            step: bank.step,
            history: vec![0.; 2 * n],
            pos: 0,
            left: 0,
            angle: i16::MAX,
        }
    }
    pub fn set(&mut self, bank: &Responses, angle: i16, overhead: bool) {
        if self.angle == angle {
            return;
        }
        self.angle = angle;
        // Interpolate the two closest measured azimuths and mirror the ears.
        let az = angle.unsigned_abs().min(180);
        let (a, b, t) = if overhead {
            let hi = UPPER.partition_point(|v| *v < az).max(1);
            (
                37 + hi - 1,
                37 + hi,
                f32::from(az - UPPER[hi - 1]) / f32::from(UPPER[hi] - UPPER[hi - 1]),
            )
        } else {
            (
                usize::from(az / 5),
                usize::from((az / 5 + 1).min(36)),
                f32::from(az % 5) / 5.,
            )
        };
        if self.left != 0 {
            // A drag can change direction again before the last 5 ms
            // crossfade finishes. Resume from the active response.
            for (old, current) in self.previous.iter_mut().zip(&self.kernel) {
                for i in 0..2 {
                    old[i] = current[i] + (old[i] - current[i]) * self.fade;
                }
            }
            self.fade = 1.;
        } else {
            self.fade = 0.;
        }
        for ((out, a), b) in self.kernel.iter_mut().zip(bank.get(a)).zip(bank.get(b)) {
            *out = std::array::from_fn(|ear| {
                let side = ear ^ usize::from(angle < 0);
                a[side] * (1. - t) + b[side] * t
            });
        }
    }
    /// Selected FIR coefficients, without a live stream or crossfade.
    pub(super) fn coefficients(&self) -> &[Pair] {
        &self.kernel
    }
    pub fn clear(&mut self) {
        if self.left != 0 {
            self.history.fill(0.);
            self.left = 0;
        }
        self.fade = 0.;
    }
    fn dot(samples: &[f32], kernel: &[Pair]) -> Pair {
        // Independent accumulators let the compiler vectorize the long
        // responses at 96/192 kHz without architecture-specific intrinsics.
        let (groups, tail) = samples.as_chunks::<8>();
        let (taps, last) = kernel.as_chunks::<8>();
        let mut partial = [[0.; 2]; 8];
        for (x, c) in groups.iter().zip(taps) {
            for i in 0..8 {
                partial[i][0] += x[i] * c[i][0];
                partial[i][1] += x[i] * c[i][1];
            }
        }
        let mut v = std::array::from_fn(|i| partial.iter().map(|row| row[i]).sum::<f32>());
        for (&sample, coeff) in tail.iter().zip(last) {
            v[0] += sample * coeff[0];
            v[1] += sample * coeff[1];
        }
        v
    }
    pub fn add(&mut self, input: f32, out: &mut Pair) {
        let n = self.kernel.len();
        if input != 0. {
            self.left = n;
        }
        if self.left == 0 {
            return;
        }
        self.left -= 1;
        self.pos = if self.pos == 0 { n - 1 } else { self.pos - 1 };
        self.history[self.pos] = input;
        self.history[self.pos + n] = input;
        let window = &self.history[self.pos..self.pos + n];
        let mut v = Self::dot(window, &self.kernel);
        if self.fade > 0. {
            let old = Self::dot(window, &self.previous);
            v = std::array::from_fn(|i| v[i] + (old[i] - v[i]) * self.fade);
            self.fade = (self.fade - self.step).max(0.);
        }
        out[0] += v[0];
        out[1] += v[1];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_at_playback_rate_tracks_the_measured_treble() {
        fn magnitude(bank: &Responses, rate: u32, hz: u32) -> f64 {
            let mut re = 0.;
            let mut im = 0.;
            for (i, sample) in bank.get(0).iter().enumerate() {
                let phase = std::f64::consts::TAU * f64::from(hz) * i as f64 / f64::from(rate);
                re += phase.cos() * f64::from(sample[0]);
                im += phase.sin() * f64::from(sample[0]);
            }
            re.hypot(im)
        }
        let original = Responses::new(44_100);
        for rate in [32_000, 48_000, 96_000, 192_000] {
            let bank = Responses::new(rate);
            for hz in [1_000, 4_000, 12_000, 14_500, 18_000] {
                if hz * 10 <= rate * 4 {
                    let relative = magnitude(&bank, rate, hz) / magnitude(&original, 44_100, hz);
                    assert!((relative - 1.).abs() < 0.01, "{rate} Hz: {hz} Hz");
                }
            }
        }
    }

    #[test]
    fn ears_mirror_and_rear_positions_have_separate_responses() {
        for rate in [32000, 44100, 48000, 96000, 192000] {
            let bank = Responses::new(rate);
            for upper in [false, true] {
                let mut f = Filter::new(&bank);
                f.set(&bank, 90, upper);
                let h = f.kernel.clone();
                let level = |ear: usize| h.iter().map(|row| row[ear].powi(2)).sum::<f32>();
                assert!(level(1) > level(0) * 2.);
                f.set(&bank, -90, upper);
                assert!(
                    h.iter()
                        .zip(&f.kernel)
                        .all(|(x, y)| x[0] == y[1] && x[1] == y[0])
                );
                f.set(&bank, 145, upper);
                let back = f.kernel.clone();
                f.set(&bank, 35, upper);
                assert_ne!(back, f.kernel);
                for angle in -180..=180 {
                    f.set(&bank, angle, upper);
                }
            }
        }
    }
}

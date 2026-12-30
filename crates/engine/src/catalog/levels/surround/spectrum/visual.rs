//! A short stereo snapshot supplies peak and frequency levels to lights.
//! The tick uses the same samples as the original OLED and seat meter.
//! Only relative levels survive the call.
use super::*;

const COUNT: usize = 32;
const MAX: usize = 7_680; // 40 ms at 192 kHz
const NOISE_FLOOR: f32 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub at: Instant,
    /// Absolute amplitude on the first stereo pair, after removing DC.
    pub peak: f32,
    pub rms: f32,
    /// Relative dB over a 60 dB range, ordered by increasing frequency.
    pub bands: [u8; COUNT],
}

impl Reading {
    fn silent(at: Instant) -> Self {
        Self {
            at,
            peak: 0.,
            rms: 0.,
            bands: [0; COUNT],
        }
    }
    pub fn sounding(self) -> bool {
        self.peak >= NOISE_FLOOR
    }
}

pub(super) struct Bands {
    fft: Transform,
    edges: [usize; COUNT + 1],
    count: usize,
}

impl Bands {
    pub(super) fn new(rate: u32) -> Self {
        // Keep a similar time span at different endpoint rates. Higher
        // rates retain their native samples instead of folding ultrasonic
        // content into visible bands while downsampling.
        let rate = rate.clamp(32_000, 192_000) as usize;
        let length = match rate {
            ..=64_000 => 1_024,
            64_001..=128_000 => 2_048,
            _ => 4_096,
        };
        // Equal mel spacing up to 16 kHz gives bass its own columns.
        // Adjacent bands share an edge, never a bin. Exclude DC.
        let edges = std::array::from_fn(|i| {
            let hz = 700. * ((1. + 16_000. / 700_f32).powf(i as f32 / COUNT as f32) - 1.);
            ((hz * length as f32 / rate as f32).ceil() as usize).clamp(1, length / 2)
        });
        Self {
            fft: Transform::with_size(length),
            edges,
            count: (rate / 25).max(length),
        }
    }

    pub(super) fn sample(&self, tap: &Tap, legacy: &Transform) -> (Levels, Reading) {
        let at = Instant::now();
        let mut block = [[0.; 2]; MAX];
        let data = &mut block[..self.count];
        let count = tap.latest_count(data);
        if count == 0 {
            return (Levels::default(), Reading::silent(at));
        }
        let oled = legacy.measure(data[data.len() - N..].try_into().unwrap());
        (oled, self.measure(data, count, at))
    }

    fn measure(&self, data: &mut [Complex], count: usize, at: Instant) -> Reading {
        // Account for DC and energy only over the actual samples. The
        // left padding stays zero when a callback returns a partial block.
        let start = data.len() - count;
        let valid = &mut data[start..];
        let n = count as f32;
        let mean: Complex = std::array::from_fn(|i| valid.iter().map(|s| s[i]).sum::<f32>() / n);
        for pair in &mut *valid {
            for i in 0..2 {
                pair[i] = (pair[i] - mean[i]).clamp(-1., 1.);
            }
        }
        let mut peak = 0_f32;
        let mut squares = 0_f32;
        for &v in valid.iter().flatten() {
            peak = peak.max(v.abs());
            squares += v * v;
        }
        if peak < NOISE_FLOOR {
            return Reading::silent(at);
        }
        let rms = (squares / (n * 2.)).sqrt().min(1.);
        let begin = data.len() - self.fft.window.len();
        let frame = &mut data[begin..];
        self.fft.run(frame);
        Reading {
            at,
            peak,
            rms,
            bands: std::array::from_fn(|i| {
                Transform::band(frame, self.edges[i]..self.edges[i + 1])
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn tone(rate: u32, hz: f32, amplitude: f32, sign: f32) -> Tap {
        let tap = Tap::new(rate);
        tap.feed(2 * rate as usize / 25, 2, |i| {
            let x = amplitude * (TAU * hz * (i / 2) as f32 / rate as f32).sin();
            if i % 2 == 0 { x } else { sign * x }
        });
        tap
    }

    #[test]
    fn separate_bass_middle_and_treble_on_mono_and_stereo_outputs() {
        let legacy = Transform::new();
        for rate in [
            32_000, 44_100, 48_000, 64_000, 88_200, 96_000, 128_000, 176_400, 192_000,
        ] {
            let visual = Bands::new(rate);
            assert!(visual.edges.windows(2).all(|w| w[0] < w[1]), "{rate:?}");
            // Integer cycles in 40 ms keep the expected DC offset at zero.
            for (hz, columns) in [(125., 0..4), (1_500., 9..14), (9_000., 24..30)] {
                let tap = tone(rate, hz, 0.5, -1.);
                let (oled, frame) = visual.sample(&tap, &legacy);
                assert!(frame.sounding());
                assert_eq!(oled, legacy.sample(&tone(rate, hz, 0.5, -1.)));
                let upright = visual.sample(&tone(rate, hz, 0.5, 1.), &legacy).1;
                assert!(
                    frame
                        .bands
                        .into_iter()
                        .zip(upright.bands)
                        .all(|(x, y)| x.abs_diff(y) <= 1)
                );
                let single = visual.sample(&tone(rate, hz, 0.5, 0.), &legacy).1;
                assert!((frame.peak - 0.5).abs() < 0.02, "{rate:?} {hz:?} {frame:?}");
                assert!((frame.rms - 0.35).abs() < 0.03);
                assert!((single.rms - 0.25).abs() < 0.03);
                let strongest = frame
                    .bands
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, v)| **v)
                    .unwrap();
                assert!(
                    columns.contains(&strongest.0),
                    "{hz:?} {rate:?} {:?}",
                    frame.bands
                );
                assert!(*strongest.1 >= 51);
                assert!(single.bands[strongest.0] >= 48);
                let (stale, blank) = visual.sample(&tap, &legacy);
                assert_eq!(stale, Levels::default());
                assert_eq!(blank, Reading::silent(blank.at));
            }
        }
    }

    #[test]
    fn partial_blocks_do_not_manufacture_a_beat_or_dilute_rms() {
        let legacy = Transform::new();
        let visual = Bands::new(48_000);
        let tap = Tap::new(48_000);
        for count in [1, 144, 960, 1_919] {
            tap.feed(2 * count, 2, |i| if i % 2 == 0 { 0.35 } else { -0.25 });
            let reading = visual.sample(&tap, &legacy).1;
            assert_eq!(reading, Reading::silent(reading.at));
        }
        tap.feed(960, 1, |i| if i % 2 == 0 { 0.5 } else { -0.5 });
        let reading = visual.sample(&tap, &legacy).1;
        assert_eq!((reading.peak, reading.rms), (0.5, 0.5));
    }

    #[test]
    fn silence_invalid_blocks_and_out_of_band_tones_do_not_leave_false_color() {
        let legacy = Transform::new();
        for rate in [32_000, 48_000, 96_000, 192_000] {
            let visual = Bands::new(rate);
            let invalid = Tap::new(rate);
            invalid.feed(
                512,
                1,
                |i| if i % 2 == 0 { f32::INFINITY } else { f32::NAN },
            );
            let constant = Tap::new(rate);
            constant.feed(2 * rate as usize / 25, 2, |i| {
                if i % 2 == 0 { 0.35 } else { -0.25 }
            });
            for tap in [invalid, constant, tone(rate, 1000., 0.0009, 1.)] {
                let frame = visual.sample(&tap, &legacy).1;
                assert_eq!(frame, Reading::silent(frame.at));
            }
            if rate >= 96_000 {
                let frame = visual.sample(&tone(rate, 44_000., 0.8, 1.), &legacy).1;
                assert_eq!(frame.bands, [0; COUNT]);
            }
        }
    }
}

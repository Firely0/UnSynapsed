//! Compare local title curves on the same stereo reference. Use the
//! actual EQ and HRTF coefficients, independent left and right channels
//! and equal energy per octave. No recording, endpoint query or automatic
//! gain control. Actual content and downstream processing will vary.
use super::super::{Mix, blade};
use super::{Equalizer, Filter, Plan, Responses};
use std::f64::consts::TAU;
use std::sync::OnceLock;

const RATE: u32 = 48_000;
type Bands = [[i8; 10]; 2];

impl Mix {
    /// A dual-speaker session retains the front and rear trims and delays.
    /// The same title EQ applies to both separately rendered outputs.
    pub fn speaker_title_pair(self, bands: Bands) -> Option<[Self; 2]> {
        if !self.valid()
            || self.headphones.is_some()
            || self.mic.is_some()
            || !bands.iter().flatten().all(|v| (-12..=12).contains(v))
        {
            return None;
        }
        let levels = levels(
            Plan {
                enabled: false,
                ..Default::default()
            },
            bands,
        );
        Some(std::array::from_fn(|i| Self {
            master: ((u16::from(self.master) * u16::from(levels[i]) + 50) / 100) as u8,
            speaker_curve: bands[i],
            ..self
        }))
    }
    /// Build A and B together, with the same reference level and no
    /// increase to the upstream master. Call off the audio thread.
    pub fn title_pair(self, spatial: bool, mut bands: Bands) -> Option<[Self; 2]> {
        if !self.valid()
            || (spatial && self.blade.is_some())
            || !bands.iter().flatten().all(|v| (-12..=12).contains(v))
        {
            return None;
        }
        if self.blade == Some(blade::Port::Speakers) {
            for curve in &mut bands {
                curve[..3].fill(0);
            }
        }
        let base = Plan {
            enabled: spatial,
            eq: [0; 10],
            competitive: false,
            ..self.headphones?
        };
        let levels = levels(base, bands);
        Some(std::array::from_fn(|i| Self {
            master: ((u16::from(self.master) * u16::from(levels[i]) + 50) / 100) as u8,
            headphones: Some(Plan {
                eq: bands[i],
                competitive: spatial && i == 1,
                ..base
            }),
            ..self
        }))
    }
}

// A settings page can ask for a preview every frame. Cache a single
// numeric response per UI thread. No title, app or endpoint identifiers.
fn levels(plan: Plan, bands: Bands) -> [u8; 2] {
    type Match = (Plan, Bands, [u8; 2]);
    thread_local! {
        static LAST: std::cell::Cell<Option<Match>> = const { std::cell::Cell::new(None) };
    }
    LAST.with(|last| {
        if let Some((p, b, result)) = last.get()
            && p == plan
            && b == bands
        {
            return result;
        }
        let energies = reference(plan, bands);
        let target = energies.into_iter().fold(f64::INFINITY, f64::min);
        let result = std::array::from_fn(|i| {
            let level = 100. * (target / energies[i + 1]).sqrt();
            if level.is_finite() {
                level.round().clamp(1., 100.) as u8
            } else {
                100
            }
        });
        last.set(Some((plan, bands, result)));
        result
    })
}

fn reference(p: Plan, [a, b]: Bands) -> [f64; 3] {
    static RESPONSES: OnceLock<Responses> = OnceLock::new();
    let fronts = p.enabled.then(|| {
        let bank = RESPONSES.get_or_init(|| Responses::new(RATE));
        // Left and right correspond to A1 and A0 in spatial::POINTS.
        [6, 1].map(|slot| {
            let mut f = Filter::new(bank);
            f.set(bank, p.angles[slot], false);
            f
        })
    });
    let eq = [[0; 10], a, b].map(|eq| Equalizer::new(RATE, Plan { eq, ..p }));
    let normal = 1. - f64::from(p.distance) * 0.0018;
    let widths = [normal, normal, 1.18];
    let mut sum = [0.; 3];
    for bin in 0..160 {
        let hz = 20. * 2f64.powf(bin as f64 / 16.);
        let (sin, cos) = (TAU * hz / f64::from(RATE)).sin_cos();
        let mut mid = 1.;
        let mut side = 0.;
        if let Some(fronts) = &fronts {
            mid = 0.;
            for (filter, level) in fronts.iter().zip(p.levels) {
                let (mut x, mut y) = (1., 0.);
                let [mut mr, mut mi, mut sr, mut si] = [0.; 4];
                for &[left, right] in filter.coefficients() {
                    let m = f64::from(left + right);
                    let s = f64::from(left - right);
                    mr += m * x;
                    mi += m * y;
                    sr += s * x;
                    si += s * y;
                    (x, y) = (x * cos - y * sin, y * cos + x * sin);
                }
                let gain = f64::from(level).powi(2);
                mid += (mr * mr + mi * mi) * gain;
                side += (sr * sr + si * si) * gain;
            }
        }
        for i in 0..3 {
            sum[i] += (mid + widths[i] * widths[i] * side) * eq[i].power(cos, sin);
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::super::{Frame, Mode, Renderer};
    use super::*;

    #[test]
    fn comparison_balances_a_stereo_reference_without_raising_the_master() {
        let mix = Mix {
            master: 84,
            headphones: Some(Plan::default()),
            ..Default::default()
        };
        for spatial in [true, false] {
            let bands = [
                [5, 5, 4, 3, 2, 0, 0, -2, -3, -4],
                [-4, -3, -2, -1, 0, 0, 1, 3, 4, 5],
            ];
            let pair = mix.title_pair(spatial, bands).unwrap();
            for (i, item) in pair.into_iter().enumerate() {
                assert!(item.valid() && item.master > 0 && item.master <= 84);
                assert_eq!(item.headphones.unwrap().eq, bands[i]);
                assert_eq!(item.headphones.unwrap().competitive, i == 1 && spatial);
            }
            // Independent end-to-end check. Run the same logarithmic
            // sweep through each actual renderer, with one ear source at
            // a time. The level estimator above never sees these samples.
            let [a, b] = pair.map(|m| {
                let mut power = 0.;
                for channel in 0..2 {
                    let mut renderer = Renderer::new(RATE, m.headphones.unwrap());
                    let mut phase = 0.;
                    for frame in 0..24_000 {
                        let hz = 20. * 2f64.powf(frame as f64 / 2400.);
                        phase += TAU * hz / f64::from(RATE);
                        let mut input = Frame::default();
                        input.surround[channel] = (phase.sin() * 0.01) as f32;
                        let sample = renderer.stereo(input, frame, Mode::Live);
                        for value in sample {
                            power += (f64::from(value) * f64::from(m.master)).powi(2);
                        }
                    }
                }
                power
            });
            let difference = (10. * (a / b).log10()).abs();
            assert!(difference < 0.4, "{difference} dB");
        }
    }

    #[test]
    fn title_mix_preserves_port_limits_and_rejects_invalid_curves() {
        let mut mix = Mix {
            headphones: Some(Plan {
                enabled: false,
                ..Default::default()
            }),
            blade: Some(blade::Port::Speakers),
            ..Default::default()
        };
        let bands = [[12; 10], [-12; 10]];
        let [a, b] = mix.title_pair(false, bands).unwrap();
        assert!(a.valid() && b.valid() && a.master < b.master);
        assert_eq!(a.headphones.unwrap().eq[..3], [0; 3]);
        assert!(mix.title_pair(true, bands).is_none());
        assert!(mix.title_pair(false, [[13; 10]; 2]).is_none());
        mix.blade = Some(blade::Port::Headphones);
        assert_eq!(
            mix.title_pair(false, bands).unwrap()[0]
                .headphones
                .unwrap()
                .eq,
            [12; 10]
        );
        assert!(Mix::default().title_pair(false, bands).is_none());
    }
}

//! One image of the output levels. A renderer can take a horizontal
//! interval for a zone or an oriented key, then project that interval into
//! Studio's desk arrangement. It never needs access to a playback device.
use super::{Energy, Mode, Reading, energy::Detector};
use std::time::Instant;
use unsynapsed_base::meter::Envelope;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signal {
    mode: Mode,
    peak: f32,
    bars: [u8; 32],
    range: [f32; 2],
    energy: Option<Energy>,
}
impl Default for Signal {
    fn default() -> Self {
        0_f32.into()
    }
}
impl From<f32> for Signal {
    fn from(peak: f32) -> Self {
        Self {
            mode: Mode::Peak,
            peak,
            bars: [0; 32],
            range: [0., 1.],
            energy: None,
        }
    }
}

impl Signal {
    pub fn mode(self) -> Mode {
        self.mode
    }

    pub fn bars(self) -> [u8; 32] {
        self.bars
    }

    pub fn peak(self) -> f32 {
        self.peak
    }

    pub fn energy(self) -> Option<Energy> {
        self.energy
    }

    pub fn zone(self, index: usize, count: usize) -> Self {
        if index >= count {
            return Self::default();
        }
        self.interval(
            index as f32 / count as f32,
            (index + 1) as f32 / count as f32,
        )
    }

    pub(crate) fn cell(self, center: u16, width: u16, total: u16) -> Self {
        if width == 0 || total == 0 {
            return Self::default();
        }
        // Integer layouts put the extra unit of an odd cell on its
        // right edge. A half-unit shift would leak a neighboring band.
        let left = f32::from(center) - f32::from(width / 2);
        let scale = f32::from(total);
        self.interval(left / scale, (left + f32::from(width)) / scale)
    }

    fn interval(mut self, start: f32, end: f32) -> Self {
        let [a, b] = self.range;
        self.range = [start, end].map(|v| a + (b - a) * v.clamp(0., 1.));
        self
    }

    pub(crate) fn placed(mut self, center: i16, width: u16) -> Self {
        if self.mode == Mode::Desk {
            let span = f32::from(crate::studio::ambient::SPAN);
            let start = 0.5 + (f32::from(center) - f32::from(width / 2)) / span;
            self.range = self
                .range
                .map(|v| (start + v * f32::from(width) / span).clamp(0., 1.));
        }
        self
    }

    pub fn level(self) -> f32 {
        if let Some(energy) = self.energy {
            return energy.level();
        }
        if self.mode == Mode::Peak {
            return self.peak;
        }
        let [start, end] = self.range.map(|v| v * self.bars.len() as f32);
        if start >= end {
            return 0.;
        }
        let value = self.bars[start.floor() as usize..end.ceil() as usize]
            .iter()
            .copied()
            .max()
            .unwrap_or(0);
        // The renderer applies a square-root response. Restore the desired
        // bar height on that scale and retain each layer's sensitivity.
        (f32::from(value) / 60.).powi(2)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn synthetic(mode: Mode, peak: f32, bars: [u8; 32]) -> Self {
        assert!((0.0..=1.0).contains(&peak) && bars.iter().all(|&b| b <= 60));
        Self {
            mode,
            peak,
            bars,
            range: [0., 1.],
            energy: (mode == Mode::Energy).then(|| Energy::simulated(0, 0, false, None)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn analyzed(energy: Energy) -> Self {
        Self {
            mode: Mode::Energy,
            energy: Some(energy),
            ..Self::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Decay {
    peak: Envelope,
    bins: [Envelope; 32],
    detector: Detector,
}
impl Decay {
    pub(super) fn sample(&mut self, mode: Mode, frame: Reading, now: Instant) -> Signal {
        Signal {
            mode,
            peak: self.peak.sample(now, frame.peak),
            bars: std::array::from_fn(|i| {
                self.bins[i].sample(now, f32::from(frame.bands[i])).round() as u8
            }),
            range: [0., 1.],
            energy: (mode == Mode::Energy).then(|| self.detector.sample(frame)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zones_and_desk_selection_cover_every_frequency_without_shifting_the_peak() {
        for i in 0..32 {
            let mut bins = [0; 32];
            bins[i] = 60;
            for mode in [Mode::Peak, Mode::Spectrum, Mode::Desk] {
                let frame = Signal::synthetic(mode, 0.125, bins);
                for count in 1..=65 {
                    let expected = if mode == Mode::Peak { 0.125 } else { 1. };
                    assert_eq!(
                        (0..count)
                            .map(|j| frame.zone(j, count).level())
                            .fold(0., f32::max),
                        expected
                    );
                    assert_eq!(frame.zone(count, count).level(), 0.);
                    assert_eq!(frame.zone(0, 0).level(), 0.);
                }
                for part in 0..4 {
                    let x = -750 + part as i16 * 500;
                    let displayed = frame.placed(x, 500).level();
                    assert_eq!(
                        displayed,
                        match mode {
                            Mode::Peak => 0.125,
                            Mode::Desk if part != i / 8 => 0.,
                            _ => 1.,
                        }
                    );
                    if mode == Mode::Desk {
                        for bank in 0..8 {
                            assert_eq!(
                                frame.zone(bank, 8).placed(x, 500).level(),
                                if i == part * 8 + bank { 1. } else { 0. }
                            );
                            assert_eq!(
                                frame
                                    .cell(bank as u16 * 10 + 5, 10, 80)
                                    .placed(x, 500)
                                    .level(),
                                frame.zone(bank, 8).placed(x, 500).level()
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bands_release_independently_of_each_other_and_of_render_speed() {
        use std::time::Duration;
        let now = Instant::now();
        let mut decay = Decay::default();
        let mut frame = Reading {
            at: now,
            peak: 0.5,
            rms: 0.3,
            bands: [0; 32],
        };
        frame.bands[0] = 60;
        let a = decay.sample(Mode::Spectrum, frame, now);
        frame.bands[0] = 0;
        frame.bands[31] = 45;
        frame.peak = 0.0;
        let b = decay.sample(Mode::Spectrum, frame, now + Duration::from_millis(90));
        let c = decay.sample(Mode::Spectrum, frame, now + Duration::from_millis(180));
        assert_eq!(a.bars()[0], 60);
        assert_eq!((b.bars()[0], b.bars()[31]), (15, 45));
        assert!((b.peak() - 0.125).abs() < 0.001);
        assert_eq!(c.bars()[0], 0);
        assert_eq!(c.bars()[31], 45);
    }
}

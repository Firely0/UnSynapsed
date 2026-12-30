//! Host-rendered room effects. Model directions describe the control on the
//! device page. They are never sent as 0F/02 firmware flags.
use super::*;
use crate::{
    catalog::presets,
    studio::{Kind, Layer, MAX_AUDIO_GAIN, Rgb},
};
use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Wave { direction: u8, rate: u8 },
    Tidal { colors: [Rgb; 2] },
    Audio { color: Rgb, gain: u16 },
}

pub const RATES: [(u8, &str); 6] = [
    (33, "Default"),
    (75, "1"),
    (55, "2"),
    (40, "3"),
    (25, "4"),
    (15, "5"),
];

pub fn directions(pid: u16) -> &'static [u8] {
    if !matches!(pid, 0x30d | 0x310 | 0x316 | 0x317) {
        return &[];
    }
    let Some(field) = presets::quick_field(pid) else {
        return &[];
    };
    match (pid, field.directions.as_slice()) {
        (0x30d, d @ [8, 7, 3, 4]) | (0x310 | 0x316, d @ [1, 2, 5, 6]) | (0x317, d @ [3, 4]) => d,
        _ => &[],
    }
}

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wave { .. } => "Wave",
            Self::Tidal { .. } => "Tidal",
            Self::Audio { .. } => "Audio Meter",
        }
    }
    pub fn allowed(self, pid: u16) -> bool {
        room_lights::supports_stream(pid)
            && presets::quick_field(pid)
                .is_some_and(|f| f.options.iter().any(|s| s == self.label()))
            && match self {
                Self::Wave { direction, rate } => {
                    directions(pid).contains(&direction) && RATES.iter().any(|(r, _)| rate == *r)
                }
                Self::Tidal { .. } => matches!(pid, 0x30d | 0x310 | 0x316 | 0x317),
                Self::Audio { gain, .. } => {
                    crate::meter::AVAILABLE && (1..=MAX_AUDIO_GAIN).contains(&gain)
                }
            }
    }

    pub fn show(self, pid: u16, level: u8) -> Result<Show> {
        ensure!(
            self.allowed(pid),
            "This light does not offer the selected effect or speed"
        );
        ensure!(level <= 100, "Brightness must be between 0 and 100");
        let length = 120000;
        let layer = match self {
            Self::Wave { direction, rate } => {
                let mut l = Layer::new(Kind::Wave, length);
                l.motion.period = Some(crate::studio::quick::wave_period(rate.into()));
                l.motion.split = matches!(direction, 5 | 6);
                l.angle = match direction {
                    3 => 270,
                    4 => 90,
                    _ => 0,
                };
                l.reverse = matches!(direction, 1 | 6 | 7);
                l
            }
            Self::Tidal { colors: [a, b] } => {
                let mut l = Layer::new(Kind::Tidal, length);
                l.motion.period = Some(4000);
                l.stops = BTreeMap::from([(0, a), (500, b), (1000, a)]);
                l
            }
            Self::Audio { color, gain } => {
                let mut l = Layer::new(Kind::Audio, length);
                l.motion.set_audio_gain(gain);
                l.stops = BTreeMap::from([(0, color), (1000, color)]);
                l
            }
        };
        Show::live(
            pid,
            self,
            &Timeline {
                length,
                level,
                layers: vec![layer],
                ..Default::default()
            },
        )
    }
}

impl Canvas {
    pub(super) fn for_show(
        pid: u16,
        length: Option<u8>,
        bends: strip::Layout,
        show: &Show,
    ) -> Result<Self> {
        ensure!(
            show.fits(Some(pid)),
            "This light does not offer the selected effect or speed"
        );
        let mut canvas = Self::for_light(pid, length, bends)?;
        let Some(effect) = show.track().and_then(|t| t.effect()) else {
            return Ok(canvas);
        };
        ensure!(
            effect.allowed(pid),
            "This light does not offer the selected effect or speed"
        );
        if let Effect::Wave { direction, .. } = effect {
            let mut wave = Self::for_light(pid, length, bends)?;
            wave.wave_axis(pid, direction);
            canvas.wave = Some(wave.geometry);
        }
        Ok(canvas)
    }

    fn wave_axis(&mut self, pid: u16, direction: u8) {
        // A wave on the cylindrical lamp travels between columns around
        // the wrap, or uniformly across each row. A bent strip travels in
        // assigned LED order. Never promote an unassigned LED to a cell.
        let count = self.geometry.cells.len();
        let axis = |i: usize, n: usize| (((2 * i + 1) * 2048) / n) as u16;
        for (i, cell) in self.geometry.cells.iter_mut().enumerate() {
            let [x, y] = match pid {
                0x30d if matches!(direction, 7 | 8) => [axis((i + 7) % 8, 8), 2048],
                0x30d => [2048, axis(i / 8, 10)],
                0x310 => [axis(i, count), 2048],
                0x317 => [2048, axis(29 - i % 30, 30)],
                // Keep the monitor bar's gap at the center of its mapped strip.
                _ => return,
            };
            cell.bounds = [x, y, 1, 1];
        }
        self.geometry.size = [4096, 4096];
    }
}

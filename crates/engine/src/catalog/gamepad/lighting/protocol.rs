//! Active slot, all regions. Only accept the three effects and five
//! brightness steps registered by the original V3 Pro Xbox controller.
use super::{Link, Preset, Value};
use anyhow::{Context, Result, bail, ensure};

#[cfg(feature = "test-support")]
pub(super) fn sample() -> (Effect, Level) {
    (
        Effect::parse(2, &[2, 0, 13, 1, 1, 0]).unwrap(),
        Level {
            region: 4,
            raw: 127,
        },
    )
}

const INVALID: &str = "Read the controller lighting again.";
const MISSING: &str = "The custom colors could not be read. Static lighting is unavailable.";
const FULL: &str = "All eight custom colors are in use. Select one to replace.";
const BUILTIN: [[u8; 3]; 8] = [
    [0, 255, 0],
    [68, 215, 182],
    [0, 25, 255],
    [127, 0, 255],
    [255, 0, 0],
    [250, 100, 0],
    [247, 181, 0],
    [255, 255, 255],
];
const STEPS: [u8; 5] = [0, 63, 127, 191, 255];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Level {
    region: u8,
    raw: u8,
}
impl Level {
    pub(super) fn read(link: &mut Link, slot: u8) -> Result<Self> {
        let records = link.request(0, 15, 0x80, 80, &[])?;
        let &[region @ (4 | 5 | 18), _, 3, 1, 1] = crate::catalog::region_records(&records)? else {
            bail!(INVALID)
        };
        let data = link.request(0, 15, 0x84, 3, &[slot, region])?;
        ensure!(data.len() == 3 && data[..2] == [slot, region], INVALID);
        Ok(Self {
            region,
            raw: data[2],
        })
    }
    pub(super) fn percent(self) -> u8 {
        (u16::from(self.raw) * 100).div_ceil(255) as u8
    }
    pub(super) fn changed(self, percent: u8) -> Result<Self> {
        ensure!(percent <= 100 && percent.is_multiple_of(25), INVALID);
        Ok(Self {
            raw: STEPS[usize::from(percent / 25)],
            ..self
        })
    }
    pub(super) fn send(self, link: &mut Link, slot: u8) -> Result<()> {
        link.request(0, 15, 4, 3, &[slot, 0, self.raw])?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Palette {
    custom: [[u8; 3]; 8],
    len: u8,
}
impl Palette {
    pub(super) fn colors(&self) -> &[[u8; 3]] {
        &self.custom[..usize::from(self.len)]
    }
    fn select(&mut self, rgb: [u8; 3], replace: Option<usize>) -> Result<u8> {
        if let Some(i) = BUILTIN.iter().chain(self.colors()).position(|&c| c == rgb) {
            ensure!(replace.is_none(), INVALID);
            return Ok(i as u8);
        }
        let i = match replace {
            Some(i) if self.len == 8 && i < 8 => i,
            None if self.len < 8 => {
                self.len += 1;
                usize::from(self.len - 1)
            }
            None => bail!(FULL),
            _ => bail!(INVALID),
        };
        self.custom[i] = rgb;
        Ok(8 + i as u8)
    }
    fn color(&self, index: u8) -> Option<[u8; 3]> {
        BUILTIN
            .iter()
            .chain(self.colors())
            .copied()
            .nth(usize::from(index))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Spectrum(u8),
    Static(u8),
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Effect {
    mode: Mode,
    pub(super) palette: Option<Palette>,
}
impl Effect {
    // Generic GET uses the full 80-byte limit. A five-byte extended
    // request supplies the static selector and mode even for the default
    // preset. Allow zero padding but never truncate extra custom data.
    fn parse(slot: u8, bytes: &[u8]) -> Option<Self> {
        let &[id, 0, effect, flags, rate, count, ref rgb @ ..] = bytes else {
            return None;
        };
        if id != slot || count > 8 || bytes.len() > 80 {
            return None;
        }
        let len = usize::from(count) * 3;
        if rgb.get(len..)?.iter().any(|&v| v != 0) {
            return None;
        }
        let mode = match (effect, flags, rate, count) {
            (0, 0, 0, 0) => Mode::Off,
            (3, 0, 0..=2, 0) => Mode::Spectrum(rate),
            (13, index, 1, n) if index < 8 + n => Mode::Static(index),
            _ => return None,
        };
        let palette = if effect == 13 {
            let mut p = Palette {
                len: count,
                ..Default::default()
            };
            for (c, data) in p.custom.iter_mut().zip(rgb[..len].chunks_exact(3)) {
                c.copy_from_slice(data);
            }
            Some(p)
        } else {
            None
        };
        Some(Self { mode, palette })
    }
    pub(super) fn read(link: &mut Link, slot: u8) -> Result<Self> {
        let data = link.request(0, 15, 0x82, 80, &[slot, 0])?;
        ensure!(data.len() >= 6 && data[..2] == [slot, 0], INVALID);
        let mut extended = || -> Result<Self> {
            let bytes = link.request(0, 15, 0x82, 5, &[slot, 0, 13, 0, 1])?;
            Self::parse(slot, &bytes).context(INVALID)
        };
        if data[2] == 13 {
            let detail = extended()?;
            ensure!(matches!(detail.mode, Mode::Static(_)), INVALID);
            return Ok(detail);
        }
        let mut current = Self::parse(slot, &data).context(INVALID)?;
        // Some firmware exposes the saved static table even while
        // cycling. Never replace an unseen table with an empty one.
        current.palette = extended().ok().and_then(|v| v.palette);
        Ok(current)
    }
    pub(super) fn value(self) -> Value {
        match self.mode {
            Mode::Off => Value::Effect(0, [0; 3]),
            Mode::Spectrum(rate) => Value::Preset(Preset::Spectrum([2, 3, 1][usize::from(rate)])),
            Mode::Static(index) => Value::Effect(
                1,
                self.palette
                    .and_then(|p| p.color(index))
                    .expect("validated color index"),
            ),
        }
    }
    pub(super) fn changed(self, next: Value, replace: Option<usize>) -> Result<Self> {
        if next == self.value() && replace.is_none() {
            return Ok(self);
        }
        let mode = match next {
            Value::Effect(0, [0, 0, 0]) => Mode::Off,
            Value::Effect(3, [0, 0, 0]) => Mode::Spectrum(0),
            Value::Preset(Preset::Spectrum(rate @ 1..=3)) => {
                Mode::Spectrum([2, 0, 1][usize::from(rate - 1)])
            }
            Value::Effect(1, rgb) => {
                let mut palette = self.palette.context(MISSING)?;
                let index = palette.select(rgb, replace)?;
                return Ok(Self {
                    mode: Mode::Static(index),
                    palette: Some(palette),
                });
            }
            _ => bail!(INVALID),
        };
        ensure!(replace.is_none(), INVALID);
        Ok(Self { mode, ..self })
    }
    pub(super) fn confirms(self, sent: Self) -> bool {
        self.mode == sent.mode
            && (!matches!(sent.mode, Mode::Static(_)) || self.palette == sent.palette)
    }
    fn bytes(self, slot: u8) -> Vec<u8> {
        match self.mode {
            Mode::Off => vec![slot, 0, 0, 0, 0, 0],
            Mode::Spectrum(rate) => vec![slot, 0, 3, 0, rate, 0],
            Mode::Static(index) => {
                let palette = self.palette.expect("Static has a color table");
                let mut bytes = vec![slot, 0, 13, index, 1, palette.len];
                bytes.extend_from_slice(palette.colors().as_flattened());
                bytes
            }
        }
    }
    pub(super) fn send(self, link: &mut Link, slot: u8) -> Result<()> {
        let data = self.bytes(slot);
        link.request(0, 15, 2, data.len() as u8, &data)?;
        Ok(())
    }
}

pub(in crate::catalog::gamepad) fn allowed(packet: &[u8; 90], slot: bool) -> bool {
    if packet[..5] != [0; 5]
        || packet[5] > 80
        || packet[89] != 0
        || packet[88] != packet[2..88].iter().fold(0, |crc, b| crc ^ b)
    {
        return false;
    }
    let n = 8 + usize::from(packet[5]);
    if packet[n..88].iter().any(|&v| v != 0) {
        return false;
    }
    let data = &packet[8..n];
    match (&packet[6..8], data) {
        ([0, 0xd6], [0]) => true,
        ([15, 0x80], [0, ..]) => data == [0; 80],
        ([15, 0x82], [_, 0, 13, 0, 1]) => slot,
        ([15, 0x82], [_, rest @ ..]) => slot && rest == [0; 79],
        ([15, 0x84], [_, 4 | 5 | 18, 0]) => slot,
        ([15, 4], [_, 0, raw]) => slot && STEPS.contains(raw),
        ([15, 2], _) => {
            slot && Effect::parse(packet[8], data).is_some_and(|e| e.bytes(packet[8]) == data)
        }
        _ => false,
    }
}

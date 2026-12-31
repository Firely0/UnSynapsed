//! Wi-Fi lights use the same 12-byte quick-effect commands as the USB
//! controllers. Only expose an effect when both this model and this lamp
//! support it. Never send a USB image or claim a controller's stream here.
use super::Session;
use crate::catalog::{Value, presets};
use anyhow::{Context, Result, ensure};
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects {
    pub mask: u16,
    pub current: Option<Value>,
    report: [u8; 12],
}

fn allowed(pid: u16, ids: &[u8]) -> u16 {
    let Some(field) = presets::quick_field(pid) else {
        return 0;
    };
    const NAMES: &[(u8, &str)] = &[
        (1, "Static"),
        (2, "Breathing"),
        (3, "Spectrum Cycling"),
        (4, "Wave"),
        (7, "Starlight"),
        (9, "Fire"),
        (12, "Wheel"),
    ];
    NAMES
        .iter()
        .filter(|(id, label)| ids.contains(id) && field.options.iter().any(|s| s == label))
        .fold(0, |v, (id, _)| v | (1 << id))
}

impl Effects {
    fn read(pid: u16, advertised: &[u8], values: &[u8]) -> Result<Self> {
        let (&region, ids) = advertised.split_first().context("Missing Chroma region")?;
        let mask = allowed(pid, ids);
        ensure!(mask != 0, "The lamp has no supported quick effects");
        ensure!(
            values.len() >= 6 && values[0] == 0 && (values[1] == region || region == 0),
            "Unexpected Chroma profile or region"
        );
        ensure!(values[5] <= 2, "Unexpected Chroma palette");
        let end = 6 + 3 * usize::from(values[5]);
        let mut report = [0; 12];
        report[..end].copy_from_slice(values.get(..end).context("Incomplete Chroma colors")?);
        let current = presets::decode(&report, mask, 0, report[1])
            .ok()
            .or_else(|| {
                // Some older firmware omits the single-color flag.
                (report[2..6] == [2, 0, 0, 1] && mask & (1 << 2) != 0)
                    .then(|| Value::Effect(2, [report[6], report[7], report[8]]))
            });
        Ok(Self {
            mask,
            current,
            report,
        })
    }
    pub(super) fn encode(self, pid: u16, effect: Value) -> Result<[u8; 12]> {
        ensure!(
            presets::supported_on(pid, self.mask, effect, self.current),
            "This light does not offer the selected effect or speed"
        );
        let bytes = presets::data(0, self.report[1], effect)?;
        let mut request = [0; 12];
        request[..bytes.len()].copy_from_slice(&bytes);
        Ok(request)
    }
}
impl<T: Read + Write> Session<T> {
    pub(super) fn effects(&mut self, pid: u16) -> Result<Effects> {
        let ids = self.command(0x0f, 0x81, &[0, 0])?;
        let data = self.command(0x0f, 0x82, &[0, 0])?;
        Effects::read(pid, &ids, &data)
    }
    pub(super) fn set_effect(
        &mut self,
        pid: u16,
        expected: Effects,
        new: Value,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        ensure!(
            pid != super::KEY_LIGHT,
            "Read lighting again before making this change."
        );
        let mode = self.checked_mode(pid)?;
        ensure!(
            mode.kind != 0,
            "Switch to Chroma before changing color lighting."
        );
        let live = self.effects(pid)?;
        ensure!(
            live == expected && self.checked_mode(pid)? == mode,
            "Lighting changed on the lamp. Refresh before editing."
        );
        authorize()?;
        self.write_effect(pid, live, new)
    }
    pub(super) fn write_effect(&mut self, pid: u16, live: Effects, new: Value) -> Result<()> {
        let request = live.encode(pid, new)?;
        self.command(0x0f, 2, &request)?;
        let actual = self.effects(pid)?;
        ensure!(
            actual.report[1] == live.report[1] && actual.current == Some(new),
            "The lamp did not confirm this effect"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::presets::{Palette, Preset};
    #[test]
    fn advertised_effects_intersect_each_device_page() {
        let ids = (0..=255).collect::<Vec<_>>();
        for pid in (0x30c..=0x310).chain([0x316, 0x317]) {
            let mask = allowed(pid, &ids);
            assert_eq!(mask & 0x8e, 0x8e, "{pid:04X}");
            assert_eq!(mask & !0x129e, 0);
            assert_eq!(allowed(pid, &[2, 6, 10, 19]), 4);
            assert_eq!(mask & (1 << 12) != 0, pid == 0x30c);
        }
        assert_eq!(allowed(0x30e, &[4, 9]), 0);
        assert_eq!(allowed(0x30d, &[4, 9]), (1 << 4) | (1 << 9));
    }

    #[test]
    fn wave_flag_and_speed_follow_the_exact_light_and_readback() -> Result<()> {
        let wave = |direction, rate| Value::Preset(Preset::Wave { direction, rate });
        for pid in [0x30c, 0x30d, 0x310, 0x316, 0x317] {
            let spectrum = [0, 5, 3, 0, 0, 0];
            let no_wave = Effects::read(pid, &[5, 3], &spectrum)?;
            assert!(no_wave.encode(pid, wave(1, 33)).is_err());
            let before = Effects::read(pid, &[5, 3, 4], &spectrum)?;
            assert_eq!(
                before.encode(pid, wave(1, 33))?,
                [0, 5, 4, 1, 33, 0, 0, 0, 0, 0, 0, 0]
            );
            for direction in [1, 2] {
                let current = Effects::read(pid, &[5, 4], &[0, 5, 4, direction, 40, 0])?;
                let raw = current.encode(pid, wave(direction, 55))?;
                assert_eq!(raw, [0, 5, 4, direction, 55, 0, 0, 0, 0, 0, 0, 0]);
                assert_eq!(
                    Effects::read(pid, &[5, 4], &raw)?.current,
                    Some(wave(direction, 55))
                );
                assert_eq!(
                    current.encode(pid, wave(3 - direction, 55)).is_err(),
                    matches!(pid, 0x30c | 0x30d)
                );
            }
            for direction in 3..=8 {
                assert!(before.encode(pid, wave(direction, 33)).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn wifi_has_fixed_length_regions_and_roundtrips_dual_palettes() {
        let ids = [0, 1, 2, 3, 4, 7, 9];
        let pid = 0x30d;
        let before = Effects::read(pid, &ids, &[0, 5, 2, 0, 0, 1, 34, 12, 0]).unwrap();
        assert_eq!(before.current, Some(Value::Effect(2, [34, 12, 0])));
        let value = Value::Preset(Preset::Starlight {
            duration: 2,
            palette: Palette::Pair([1, 2, 3], [4, 5, 6]),
        });
        let raw = before.encode(pid, value).unwrap();
        assert_eq!(raw, [0, 5, 7, 2, 2, 2, 1, 2, 3, 4, 5, 6]);
        assert_eq!(Effects::read(pid, &ids, &raw).unwrap().current, Some(value));
        assert!(before.encode(pid, Value::Effect(8, [0; 3])).is_err());
        assert!(Effects::read(pid, &[4, 1, 2], &raw).is_err());
        assert!(Effects::read(pid, &ids, &raw[..11]).is_err());
    }
}

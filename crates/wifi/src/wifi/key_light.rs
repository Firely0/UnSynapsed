//! Key Light Chroma has a separate read-only ownership report. Never
//! grab control, release an owner or infer permission from the adapter.
use super::*;
use std::io::{Read, Write};

pub const KEY_LIGHT: u16 = 0x030c;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyAccess {
    Free,
    Busy,
    #[default]
    Unknown,
}

impl KeyAccess {
    fn decode(reply: &[u8]) -> Self {
        // Type, six owner bytes, name length, up to 63 name bytes
        // and optional zero padding. Never retain an owner's name.
        let [kind @ 0..=1, mac @ ..] = reply else {
            return Self::Unknown;
        };
        if !(8..=72).contains(&reply.len()) {
            return Self::Unknown;
        }
        let n = usize::from(reply[7]);
        if n > 63 || 8 + n > reply.len() || reply[8 + n..].iter().any(|&b| b != 0) {
            return Self::Unknown;
        }
        if mac[..6] == [0; 6] {
            if *kind == 0 && n == 0 {
                return Self::Free;
            }
            return Self::Unknown;
        }
        if mac[..6] == [255; 6] {
            Self::Unknown
        } else {
            Self::Busy
        }
    }

    pub fn warning(self) -> Option<&'static str> {
        match self {
            Self::Free => None,
            Self::Busy => {
                Some("Another controller may own this light. Release control and read it again.")
            }
            Self::Unknown => Some("Key Light ownership was not confirmed. Read settings again."),
        }
    }
}

impl<T: Read + Write> Session<T> {
    pub(super) fn key_access(&mut self) -> KeyAccess {
        if !self
            .verified
            .is_some_and(|l| l.pid == KEY_LIGHT && l.saved())
            || self.owner.is_some()
        {
            return KeyAccess::Unknown;
        }
        self.command(0, 0xc9, &[])
            .map_or(KeyAccess::Unknown, |r| KeyAccess::decode(&r))
    }
    pub(super) fn require_free_key(&mut self) -> Result<()> {
        if let Some(message) = self.key_access().warning() {
            anyhow::bail!(message);
        }
        Ok(())
    }
    pub(super) fn check_key_write(&mut self) -> Result<()> {
        let light = self
            .verified
            .filter(|l| l.pid == KEY_LIGHT && l.saved())
            .context("No saved Wi-Fi light")?;
        self.verify(light)?;
        self.require_free_key()
    }
    fn key_panel_limit(&mut self) -> Result<u8> {
        // 39/255 displays as 15% but already exceeds the limit.
        let raw = self.raw_brightness(true)?;
        ensure!(raw <= 38, "Lower the panel to 15% before enabling Chroma");
        Ok(raw)
    }
    pub(super) fn prepare_key(
        &mut self,
        mut setting: Setting,
        follower: bool,
    ) -> Result<KeyChange> {
        use crate::catalog::{Value, presets::Preset};
        self.require_free_key()?;
        let mut raw = None;
        let mut other = None;
        let before = match setting {
            Setting::Temperature(next) => {
                let range = kelvin(KEY_LIGHT).context("No white panel")?;
                let current = self.temperature()?;
                ensure!(
                    range.contains(&next) && next.is_multiple_of(100) && range.contains(&current),
                    "Check the panel temperature range"
                );
                Some(Setting::Temperature(current))
            }
            Setting::White(level) | Setting::Chroma(level) => {
                ensure!(level <= 100, "Brightness must be between 0 and 100");
                let white = matches!(setting, Setting::White(_));
                if white && level > 15 {
                    let chroma = self.raw_brightness(false)?;
                    ensure!(
                        chroma == 0,
                        "Turn off Chroma before raising the panel above 15%"
                    );
                    other = Some(chroma);
                } else if !white && level > 0 {
                    other = Some(self.key_panel_limit()?);
                }
                let current = self.raw_brightness(white)?;
                raw = Some(current);
                Some(if white {
                    Setting::White(percent(current))
                } else {
                    Setting::Chroma(percent(current))
                })
            }
            Setting::Effect(expected, mut next) => {
                other = Some(self.key_panel_limit()?);
                let actual = self.effects(KEY_LIGHT)?;
                if follower {
                    // A linked rate edit must preserve this unit's Wave flag.
                    if let Value::Preset(Preset::Wave { direction, .. }) = &mut next {
                        *direction = match actual.current {
                            Some(Value::Preset(Preset::Wave { direction, .. })) => direction,
                            _ => 1,
                        };
                    }
                } else {
                    ensure!(
                        actual == expected,
                        "Lighting changed on the lamp. Refresh before editing."
                    );
                }
                actual.encode(KEY_LIGHT, next)?;
                setting = Setting::Effect(actual, next);
                actual.current.map(|v| Setting::Effect(actual, v))
            }
            _ => anyhow::bail!("Use brightness on this model"),
        };
        Ok(KeyChange {
            before,
            setting,
            raw,
            other,
        })
    }
    pub(super) fn write_key(&mut self, change: KeyChange) -> Result<()> {
        self.check_key_write()?;
        match change.setting {
            Setting::Temperature(k) => self.write_temperature(k),
            Setting::White(level) => self.write_brightness(KEY_LIGHT, true, level),
            Setting::Chroma(level) => self.write_brightness(KEY_LIGHT, false, level),
            Setting::Effect(effect, next) => self.write_effect(KEY_LIGHT, effect, next),
            _ => anyhow::bail!("Use brightness on this model"),
        }
    }
}

mod linked;
#[cfg(test)]
mod tests;
pub use linked::{KeyPlan, KeyResults, KeyReview, MAX_LINKED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChange {
    before: Option<Setting>,
    setting: Setting,
    // Exact channel readings are significant even when the rounded
    // percentage shown by the editor is the same.
    raw: Option<u8>,
    other: Option<u8>,
}
impl KeyChange {
    pub fn before(&self) -> Option<Setting> {
        self.before
    }
    pub fn next(&self) -> Setting {
        self.setting
    }
    pub fn changed(&self) -> bool {
        match self.setting {
            Setting::White(p) | Setting::Chroma(p) => self.raw != Some(raw_level(p)),
            _ => self.before != Some(self.setting),
        }
    }
}

#[test]
fn only_an_explicit_unowned_report_allows_changes() {
    for n in 0..=81 {
        let mut bytes = vec![0; n];
        assert_eq!(
            KeyAccess::decode(&bytes) == KeyAccess::Free,
            (8..=72).contains(&n)
        );
        for i in 0..n {
            bytes[i] = 1;
            assert_ne!(KeyAccess::decode(&bytes), KeyAccess::Free);
            bytes[i] = 0;
        }
    }
    for invalid in [
        [2, 0, 0, 0, 0, 0, 0, 0],
        [0, 0, 0, 0, 0, 0, 0, 1],
        [1, 255, 255, 255, 255, 255, 255, 0],
        [1, 0, 0, 0, 0, 0, 0, 0],
    ] {
        assert_eq!(KeyAccess::decode(&invalid), KeyAccess::Unknown);
    }
}

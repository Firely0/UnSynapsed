//! Stored Chroma Charging Pad effects have a different address from the
//! volatile decorative zone used by a scene. Brightness is shared between
//! normal and fast charging, but the two underlying bytes can differ.
use super::{Link, Value, presets};
use anyhow::{Result, bail, ensure};
pub const PID: u16 = 0x0f26;
const TX: u8 = 0x1f;
const CLASS: u8 = 15;
const SLOT: u8 = 1;
const CHARGING: [u8; 2] = [32, 33];
pub const MODES: u16 = 0b1_1111;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Level,
    Idle,
    ChargingLevel,
    Charge,
    Fast,
    Full,
    Priority,
}

pub const FIELDS: [Field; 7] = [
    Field::Level,
    Field::Idle,
    Field::ChargingLevel,
    Field::Charge,
    Field::Fast,
    Field::Full,
    Field::Priority,
];

impl Field {
    pub fn group(self) -> &'static str {
        match self {
            Self::Idle | Self::Level => "Idle Effect",
            _ => "Charging Effect",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Level => "Idle brightness",
            Self::Idle => "Idle effect",
            Self::ChargingLevel => "Charging brightness",
            Self::Charge => "Charging",
            Self::Fast => "Fast Charging",
            Self::Full => "Fully Charged",
            Self::Priority => "Prioritize Chroma While Charging",
        }
    }
    pub fn covers(self, group: &str, label: &str) -> bool {
        self.group() == group
            && match self {
                Self::Idle => label == "Effect",
                Self::Level | Self::ChargingLevel => matches!(label, "Brightness" | "Enabled"),
                _ => label == self.label(),
            }
    }
    pub(super) fn draft(self) -> Value {
        match self {
            Self::Level => Value::Brightness(255),
            Self::ChargingLevel => Value::ChargingLevels([255; 2]),
            Self::Priority => Value::Toggle(false),
            Self::Idle => Value::Effect(3, [0; 3]),
            _ => Value::Preset(presets::Preset::Wave {
                direction: 1,
                rate: 33,
            }),
        }
    }
    pub fn accepts(self, value: Value) -> bool {
        match self {
            Self::Level => matches!(value, Value::Brightness(_)),
            Self::ChargingLevel => matches!(value, Value::ChargingLevels([a,b]) if a==b),
            Self::Priority => matches!(value, Value::Toggle(_)),
            Self::Idle
                if matches!(value, Value::Preset(presets::Preset::Wave { rate: 16, .. })) =>
            {
                false
            }
            _ => presets::supported_on(PID, MODES, value, None),
        }
    }
    pub fn zone(self) -> Result<u8> {
        match self {
            Self::Idle => Ok(0),
            Self::Charge => Ok(32),
            Self::Fast => Ok(33),
            Self::Full => Ok(34),
            _ => bail!("This control does not select an effect"),
        }
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        ensure!(l.pid == PID, "Wrong charging pad");
        Ok(match self {
            Self::Priority => match l.request(TX, CLASS, 0x90, 1, &[])?.as_slice() {
                &[enabled @ 0..=1] => Value::Toggle(enabled == 1),
                _ => bail!("Invalid Chroma priority response"),
            },
            Self::Level => Value::Brightness(level(l, 0)?),
            Self::ChargingLevel => Value::ChargingLevels([level(l, 32)?, level(l, 33)?]),
            _ => {
                let zone = self.zone()?;
                let b = l.request(TX, CLASS, 0x82, 80, &[SLOT, zone])?;
                presets::decode(&b, MODES | (1 << 8), SLOT, zone)?
            }
        })
    }
    pub(super) fn change(self, l: &mut Link, old: Value, next: Value) -> Result<()> {
        ensure!(
            old != next && self.read(l)? == old,
            "Charging pad changed. Read controls again."
        );
        match (self, old, next) {
            (Self::Priority, _, Value::Toggle(enabled)) => {
                l.request(TX, CLASS, 0x10, 1, &[u8::from(enabled)])?;
            }
            (Self::Level, _, Value::Brightness(raw)) => set_level(l, 0, raw, || {})?,
            (Self::ChargingLevel, Value::ChargingLevels(a), Value::ChargingLevels([x, y]))
                if x == y =>
            {
                return pair(l, a, x);
            }
            (field, _, fx) if presets::supported_on(PID, MODES, fx, Some(old)) => {
                let z = field.zone()?;
                let reported = l.request(TX, CLASS, 0x81, 80, &[z])?;
                let data = presets::data(SLOT, z, fx)?;
                ensure!(
                    reported.len() > 1 && reported[0] == z && reported[1..].contains(&data[2]),
                    "The charging pad did not advertise that effect for this region."
                );
                l.request(TX, CLASS, 2, data.len() as u8, &data)?;
            }
            _ => bail!("Unsupported charging pad change"),
        }
        ensure!(
            self.read(l)? == next,
            "The charging pad did not confirm {}",
            self.label()
        );
        Ok(())
    }
}

fn level(l: &mut Link, zone: u8) -> Result<u8> {
    let b = l.request(TX, CLASS, 0x84, 3, &[SLOT, zone])?;
    ensure!(
        b.len() == 3 && b[..2] == [SLOT, zone],
        "Wrong charging pad brightness region"
    );
    Ok(b[2])
}

fn set_level(l: &mut Link, zone: u8, n: u8, record: impl FnOnce()) -> Result<()> {
    l.set_tracked(TX, (CLASS, 4), &[SLOT, zone, n], record)
}
fn pair(l: &mut Link, before: [u8; 2], desired: u8) -> Result<()> {
    let mut touched = Vec::new();
    let result = (|| -> Result<()> {
        for (zone, old) in CHARGING.into_iter().zip(before) {
            if old == desired {
                continue;
            }
            ensure!(level(l, zone)? == old, "Charging brightness has changed");
            set_level(l, zone, desired, || touched.push((zone, old)))?;
            ensure!(
                level(l, zone)? == desired,
                "Charging brightness was not confirmed"
            );
        }
        ensure!(
            Field::ChargingLevel.read(l)? == Value::ChargingLevels([desired; 2]),
            "Charging brightness changed during verification"
        );
        Ok(())
    })();
    if let Err(e) = result {
        let mut uncertain = Vec::new();
        for (zone, old) in touched.into_iter().rev() {
            match level(l, zone) {
                Ok(actual) if actual == old => continue,
                Ok(actual) if actual == desired => {
                    let _ = set_level(l, zone, old, || {});
                    if level(l, zone).ok() == Some(old) {
                        continue;
                    }
                }
                _ => (),
            }
            uncertain.push(if zone == 32 {
                "charging"
            } else {
                "fast charging"
            });
        }
        ensure!(
            uncertain.is_empty(),
            "{e:#}. Check {} brightness before retrying.",
            uncertain.join(" and ")
        );
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

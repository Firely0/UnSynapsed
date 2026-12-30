//! Hardware mic monitoring. ProtocolAudio stores a four-bit level even on
//! models with a percentage slider. Profile 1, channel 3 is the separate
//! sidetone path on the 4.0 bus. Never address the playback or input channel.
use super::{Control, Link, Value, valkyrie::SIDE};
use anyhow::{Result, bail, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Enabled,
    Level,
    // Volume zero is the physical off state on the inline USB controller.
    Inline,
}
pub fn only_level(pid: u16) -> bool {
    matches!(
        pid,
        0x576 | 0x577 | 0x579 | 0x57a | 0xa4e | 0xa51 | 0xa55 | 0xa58 | 0x101b | 0x101c | 0x101e
    )
}
pub fn supported(pid: u16) -> bool {
    only_level(pid)
        || matches!(
            pid,
            0x565
                | 0x567
                | 0x568
                | 0x56b
                | 0x56c
                | 0x56e
                | 0x574
                | 0x587
                | 0x588
                | 0x592
                | 0x593
                | 0x5b9
        )
}
/// Legacy Avnera exposes a single signed level. The combined sidetone
/// action sends the minimum (-64) for Off. Odessa T1 extends to -18.
pub fn avnera_steps(pid: u16) -> Option<u8> {
    match pid {
        0x51a | 0x51c | 0x51e => Some(44),
        0x528 => Some(46),
        _ => None,
    }
}

pub(super) fn krystal(pid: u16) -> bool {
    matches!(pid, 0x533 | 0x549)
}

pub fn percentage(pid: u16) -> bool {
    krystal(pid)
        || avnera_steps(pid).is_some()
        || matches!(
            pid,
            super::kraken::INLINE
                | 0x52c
                | 0x52d
                | 0x539
                | 0x53a
                | 0x53b
                | 0x53c
                | 0x555
                | 0x583
                | 0x584
                | 0x565
                | 0x56b
                | 0x56c
                | 0x56e
                | 0x574
                | 0x587
                | 0x588
        )
}
pub fn display(pid: u16, raw: u8) -> u8 {
    if let Some(steps) = avnera_steps(pid) {
        (u16::from(raw.min(steps)) * 100 / u16::from(steps)) as u8
    } else if krystal(pid) {
        raw.min(100)
    } else if super::nxp::known(pid) {
        (raw.min(4) + 1) * 20
    } else if percentage(pid) {
        (u16::from(raw) * 100).div_ceil(if pid == super::kraken::INLINE { 16 } else { 15 }) as u8
    } else {
        raw
    }
}
pub fn raw(pid: u16, n: u8) -> Option<u8> {
    if let Some(steps) = avnera_steps(pid) {
        // The combined action truncates negative gains toward zero.
        (n <= 100).then(|| (u16::from(n) * u16::from(steps)).div_ceil(100) as u8)
    } else if krystal(pid) {
        (n <= 100).then_some(n)
    } else if super::nxp::known(pid) {
        (n <= 100).then(|| n.saturating_sub(1) / 20)
    } else if percentage(pid) {
        (n <= 100).then(|| {
            (u16::from(n) * if pid == super::kraken::INLINE { 16 } else { 15 } / 100) as u8
        })
    } else {
        (n <= 15).then_some(n)
    }
}
pub(super) fn controls(pid: u16) -> impl Iterator<Item = Control> {
    [Field::Enabled, Field::Level]
        .into_iter()
        .filter(move |f| supported(pid) && (*f == Field::Level || !only_level(pid)))
        .map(Control::Sidetone)
}
impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Self::Enabled => "Enable sidetone",
            Self::Level | Self::Inline => "Sidetone level",
        }
    }
    pub fn matches(self, group: &str, field: &str) -> bool {
        if self == Self::Inline {
            return group == SIDE && matches!(field, "Enabled" | SIDE);
        }
        group == SIDE
            && field
                == match self {
                    Self::Enabled => "Enabled",
                    Self::Level | Self::Inline => SIDE,
                }
    }
    pub fn base(self) -> Value {
        match self {
            Self::Enabled => Value::Toggle(false),
            Self::Level | Self::Inline => Value::MonitorLevel(0),
        }
    }
    pub fn accepts(self, v: Value) -> bool {
        matches!(
            (self, v),
            (Self::Enabled, Value::Toggle(_))
                | (Self::Level, Value::MonitorLevel(0..=15))
                | (Self::Inline, Value::MonitorLevel(0..=16))
        )
    }
    fn op(self) -> u8 {
        if self == Self::Enabled { 4 } else { 3 }
    }
    fn raw_read(self, l: &mut Link) -> Result<u8> {
        ensure!(supported(l.pid), "No sidetone endpoint");
        match l.request(31, 24, 128 | self.op(), 2, &[1, 3])?.as_slice() {
            &[1, 3, v] if v <= if self == Self::Enabled { 1 } else { 15 } => Ok(v),
            _ => bail!("Invalid sidetone channel, profile or value"),
        }
    }
    fn raw_write(self, l: &mut Link, v: u8) -> Result<()> {
        l.request(31, 24, self.op(), 3, &[1, 3, v])?;
        Ok(())
    }
    pub(super) fn read(self, l: &mut Link) -> Result<Value> {
        ensure!(
            controls(l.pid).any(|c| c == Control::Sidetone(self)),
            "Unavailable sidetone control"
        );
        Ok(match self {
            Self::Inline => bail!("Use the USB controller interface"),
            Self::Enabled => Value::Toggle(self.raw_read(l)? == 1),
            Self::Level if only_level(l.pid) && Self::Enabled.raw_read(l)? == 0 => {
                Value::MonitorLevel(0)
            }
            Self::Level => Value::MonitorLevel(self.raw_read(l)?),
        })
    }
    pub(super) fn write(self, l: &mut Link, value: Value) -> Result<()> {
        ensure!(
            controls(l.pid).any(|c| c == Control::Sidetone(self)) && self.accepts(value),
            "Invalid sidetone control or value"
        );
        match value {
            Value::Toggle(b) => self.raw_write(l, b.into()),
            Value::MonitorLevel(n) => {
                let turn_on = only_level(l.pid) && n != 0 && Self::Enabled.raw_read(l)? == 0;
                if !turn_on {
                    return self.raw_write(l, n);
                }
                // Roll the separate operations into the one user gesture.
                // Confirm the requested level before enabling monitoring.
                let before = self.raw_read(l)?;
                let result = (|| {
                    self.raw_write(l, n)?;
                    ensure!(self.raw_read(l)? == n, "Sidetone volume was not confirmed");
                    Self::Enabled.raw_write(l, 1)?;
                    ensure!(
                        Self::Enabled.raw_read(l)? == 1,
                        "Monitoring was not enabled"
                    );
                    Ok(())
                })();
                if result.is_err()
                    && matches!(Self::Enabled.raw_read(l), Ok(0))
                    && self.raw_read(l).is_ok_and(|v| v == n)
                {
                    self.raw_write(l, before)?;
                    ensure!(
                        self.raw_read(l)? == before,
                        "Could not restore the previous sidetone volume"
                    );
                }
                result
            }
            _ => bail!("Unexpected sidetone value"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_and_paired_sidetone_scales_round_trip_in_backups() {
        use crate::catalog::{saved::compatible, sound::Setting};
        let field = Control::Sound(Setting::SideLevel);
        for (pid, max) in [
            (0x51a, 44),
            (0x51c, 44),
            (0x51e, 44),
            (0x528, 46),
            (0x533, 100),
            (0x549, 100),
        ] {
            assert!(percentage(pid));
            assert_eq!(raw(pid, 101), None);
            assert_eq!(display(pid, max), 100);
            for level in 0..=max {
                assert_eq!(raw(pid, display(pid, level)), Some(level));
                assert!(compatible(
                    pid,
                    Value::MonitorLevel(level),
                    Value::MonitorLevel(0),
                    field
                ));
            }
            assert!(!compatible(
                pid,
                Value::MonitorLevel(max + 1),
                Value::MonitorLevel(0),
                field
            ));
        }
        assert_eq!(raw(0x51a, 1), Some(1));
        assert_eq!(raw(0x51a, 51), Some(23));
        assert_eq!(raw(0x528, 50), Some(23));
    }
    #[test]
    fn percent_and_native_sidetone_levels_round_trip_without_drift() {
        for pid in [0x539, 0x53b, 0x565, 0x574, 0x592, 0x567, 0x577, 0x5b9] {
            for n in 0..=15 {
                assert_eq!(raw(pid, display(pid, n)), Some(n));
            }
            assert_eq!(raw(pid, if percentage(pid) { 101 } else { 16 }), None);
        }
        assert_eq!(raw(0x539, 50), Some(7));
        assert_eq!(display(0x539, 7), 47);
    }
}

//! Keep battery level independent of the optional charging-state report.
//! The selector identifies the battery. The upper transaction bits select
//! the receiver child independently of that selector.
use super::{Link, Value};
use anyhow::{Result, bail, ensure};

/// The old battery value stored a boolean. Keep its representation for those
/// two cases, including when reading a device profile saved by an older build.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Charge {
    #[default]
    Unavailable,
    LevelOnly,
    Failed,
    ForeignObject,
    Fast,
    FullCurrent,
    Limited,
    #[serde(untagged)]
    Known(bool),
}

pub type Battery = (u8, Charge);

impl std::fmt::Display for Charge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Known(b) => write!(f, "{b}"),
            _ => f.write_str(self.label().unwrap_or("unknown")),
        }
    }
}

impl Charge {
    // Protocol 2.5 GET 07/84. The mouse implementations in the 763, 6120,
    // 6259 and 7846 modules and both Pro Click V2 variants use this enum.
    // FullCurrent is a charging mode, never a substitute for a 100% reading.
    pub(crate) fn mouse(report: &[u8]) -> Self {
        match report {
            [0, status] => match status {
                0 | 1 => Self::Known(*status == 1),
                2 => Self::Failed,
                3 => Self::ForeignObject,
                4 => Self::Fast,
                5 => Self::FullCurrent,
                6 => Self::Limited,
                _ => Self::Unavailable,
            },
            _ => Self::Unavailable,
        }
    }

    pub fn active(self) -> Option<bool> {
        match self {
            Self::Known(b) => Some(b),
            Self::Fast | Self::FullCurrent => Some(true),
            Self::Limited | Self::Failed | Self::ForeignObject => Some(false),
            Self::Unavailable | Self::LevelOnly => None,
        }
    }

    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::LevelOnly | Self::Known(false) => None,
            Self::Unavailable => Some("Charging status unavailable"),
            Self::Failed => Some("Charging failed"),
            Self::ForeignObject => Some("Foreign object detected"),
            Self::Fast => Some("fast charging"),
            Self::FullCurrent | Self::Known(true) => Some("charging"),
            Self::Limited => Some("Charge limit reached"),
        }
    }
}

/// Only full scale is 100%. This decoder does not apply to low-power
/// thresholds or headset reports that are already expressed in percent.
pub(crate) fn percentage(raw: u8) -> u8 {
    (u16::from(raw) * 100 / 255) as u8
}

pub(super) fn conventional(link: &mut Link, tx: u8) -> Result<Value> {
    let peer = link.io.paired_receiver();
    let raw = link.request(tx, 7, 0x80, 2, &[])?;
    let &[selector, level] = raw.as_slice() else {
        bail!("Invalid battery level");
    };
    ensure!(
        peer == link.io.paired_receiver(),
        "Receiver changed. Refresh the device."
    );
    let standard_mouse = super::PRODUCTS
        .get(&link.pid)
        .is_some_and(|p| p.family == "Mouse" && matches!(p.variant, "Main" | "Receiver"));
    ensure!(!standard_mouse || selector == 0, "Invalid battery level");
    let charge = match link.pid {
        0x570 | 0x5a2 => {
            ensure!(selector == 0, "Invalid Clio battery selector");
            headset_charge(link, tx)
        }
        // Level-only models do not support the second GET.
        0x62 | 0x83 | 0x94 | 0x9c | 0xb4 | 0xb8 | 0xb9 | 0xd3 | 0xd4 | 0xe0 => Charge::LevelOnly,
        _ => {
            let status = link.request(tx, 7, 0x84, 2, &[]);
            let report = status.as_deref().unwrap_or_default();
            if standard_mouse {
                Charge::mouse(report)
            } else {
                match report {
                    [_, b @ 0..=1] => Charge::Known(*b == 1),
                    _ => Charge::Unavailable,
                }
            }
        }
    };
    ensure!(
        peer == link.io.paired_receiver(),
        "Receiver changed. Refresh the device."
    );
    let level = if standard_mouse {
        percentage(level)
    } else {
        ((u16::from(level) * 100 + 127) / 255) as u8
    };
    Ok(Value::Battery(level, charge))
}

pub(super) fn headset_charge(link: &mut Link, tx: u8) -> Charge {
    match link.request(tx, 7, 0x84, 2, &[0]).as_deref() {
        Ok([0, 1 | 4 | 5]) => Charge::Known(true),
        Ok([0, 0]) => Charge::Known(false),
        _ => Charge::Unavailable,
    }
}

// Synapse products 117/2594 (6259), 574/2595 and 716/717 (rzDevice25).
// The latter two use rzDevice25DualLinkKeyboard for the radio route.
// Shared Turret receivers 0904/0A21 cannot identify a single target.
pub(super) fn address(pid: u16) -> Option<u8> {
    match pid {
        0x75 | 0xa22 | 0x23e | 0xa23 | 0x2cc => Some(0),
        0x2c9 | 0x2da => Some(0x80),
        _ => None,
    }
}

pub(super) fn read(link: &mut Link, tx: u8) -> Result<Value> {
    let receiver = link.io.paired_receiver();
    ensure!(
        address(link.pid) == Some(tx)
            && receiver.is_none_or(|(id, _)| {
                tx == 0x80 && crate::pairing::supports(id, link.pid)
                    || tx == 0 && crate::pairing::fixed_receiver(link.pid) == Some(id)
            }),
        "Unsupported connection"
    );
    // getChargingStatus(0) precedes getBatteryLevel(0). The protocol
    // advances the low five transaction bits between the two requests.
    let status = link.request(tx, 7, 0x84, 2, &[0]);
    let charging = match status.as_deref() {
        Ok([0, 0 | 6]) => Charge::Known(false),
        Ok([0, 1 | 4 | 5]) => Charge::Known(true),
        _ => Charge::Unavailable,
    };
    ensure!(
        receiver == link.io.paired_receiver(),
        "Receiver changed. Refresh the device."
    );
    let &[0, raw] = link.request(tx + 1, 7, 0x80, 2, &[0])?.as_slice() else {
        bail!("Invalid battery level")
    };
    ensure!(
        receiver == link.io.paired_receiver(),
        "Receiver changed. Refresh the device."
    );
    Ok(Value::Battery(percentage(raw), charging))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_battery_and_charging_are_independent_and_keep_legacy_values() {
        for raw in 0..=255 {
            assert_eq!(
                percentage(raw),
                (f64::from(raw) / 255.0 * 100.0).floor() as u8
            );
        }
        for (code, charge) in [
            Charge::Known(false),
            Charge::Known(true),
            Charge::Failed,
            Charge::ForeignObject,
            Charge::Fast,
            Charge::FullCurrent,
            Charge::Limited,
            Charge::Unavailable,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(Charge::mouse(&[0, code as u8]), charge);
            let json = serde_json::to_string(&charge).unwrap();
            if let Charge::Known(b) = charge {
                assert_eq!(json, b.to_string());
            }
            assert_eq!(serde_json::from_str::<Charge>(&json).unwrap(), charge);
        }
        for bad in [&[0, 255][..], &[1, 1], &[0], &[]] {
            assert_eq!(Charge::mouse(bad), Charge::Unavailable);
        }
        assert_eq!(Charge::LevelOnly.active(), None);
        assert_eq!(Charge::Unavailable.active(), None);
    }
}

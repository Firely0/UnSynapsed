//! Fixed Rz30 lighting effects over the paired service. No HID zone commands,
//! frame streaming, onboard profile uploads or ARGB port configuration.
//!
//! The keyboard tasks address the built-in effect as profile 1, region 0.
//! The wireless strip task supplies a separate region for each active port.
//! Both use 10/80 and 10/82 to enumerate before 10/83 and 10/03.

use super::{Channel, Protocol};
use crate::catalog::{Change, Control, Value, presets, scenes};
use anyhow::{Result, bail, ensure};

#[cfg(test)]
mod tests;

pub(in crate::catalog) const STRIPS: u16 = 0x0f2d;
pub(in crate::catalog) const WHITE: u16 = 0x0248;
const PROFILE: u8 = 1;
const BASE: u16 = (1 << 1) | (1 << 2);
const RGB: u16 = BASE | (1 << 3);
const WAVE: u16 = RGB | (1 << 4);
const COLOR: u16 = WAVE | (1 << 7);
const KEYS: u16 = COLOR | (1 << 5) | (1 << 6) | (1 << 9) | (1 << 12);

// Limits from each product's BLE hardware-effect flag and Lighting panel.
// Features of the cable/receiver connection are not evidence for Bluetooth.
fn template(pid: u16) -> Option<(u16, u16)> {
    Some(match pid {
        WHITE => (0x0249, BASE),
        0x025b => (0x025a, KEYS),
        0x0272 => (0x0258, KEYS),
        0x0291 => (0x0292, KEYS),
        0x0297 => (0x0298, KEYS),
        0x02b5 => (0x02b3, KEYS),
        0x02bb => (0x02b9, KEYS),
        0x02c3 => (0x02c4, WAVE),
        0x02ca => (0x02cc, KEYS),
        0x02ce => (0x02cd, RGB),
        0x02d3 => (0x02d4, KEYS),
        0x02d6 => (0x02d7, KEYS),
        0x02f6 => (0x02f4, KEYS),
        STRIPS => (crate::catalog::strips::WIRELESS, COLOR),
        _ => return None,
    })
}

pub(in crate::catalog) fn register(
    pid: u16,
    model: u16,
    controls: &mut Vec<Control>,
) -> Result<()> {
    let Some((expected, mask)) = template(pid) else {
        bail!("Unknown Bluetooth model")
    };
    ensure!(expected == model, "Incorrect Bluetooth product");
    let zones = if pid == STRIPS { 26..=28 } else { 0..=0 };
    controls.extend(zones.map(|zone| Control::BluetoothEffect { zone, mask }));
    Ok(())
}

pub(in crate::catalog) fn supports(pid: u16, mask: u16, value: Value) -> bool {
    template(pid).is_some_and(|(_, max)| mask & !max == 0)
        && presets::supported_on(pid, mask, value, None)
        && (pid != WHITE || matches!(value, Value::Effect(1 | 2, [255, 255, 255])))
}

// Rz30 uses a little-endian three-byte length, followed by the status.
// Individual responses are a single notification or a separate header and
// bounded chunks. A read needs data. A write may acknowledge with no data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Capabilities {
    pid: u16,
    regions: u64,
    mask: u16,
}

impl Capabilities {
    pub fn read(io: &dyn Channel, pid: u16) -> Result<Self> {
        let Some((_, limit)) = template(pid) else {
            bail!("Unknown Bluetooth model")
        };
        let transport = Protocol { io, pid };
        let mut regions = 0;
        for raw in transport.get([0x10, 0x80, 0, 1], 63)? {
            let id = raw & 0x3f;
            let bit = 1u64 << id;
            ensure!(id != 0 && regions & bit == 0, "Invalid lighting region");
            regions |= bit;
        }
        // The keyboard uses AllRegion after identifying its backlight.
        // ARGB ports must be present by their own numbers, independently.
        let required = if pid == STRIPS { 0b111 << 26 } else { 1 << 5 };
        ensure!(regions & required != 0, "Invalid lighting zone");
        let mut available = 0u16;
        let mut seen = [false; 256];
        for id in transport.get([0x10, 0x82, 0, 0], 63)? {
            ensure!(
                !std::mem::replace(&mut seen[id as usize], true),
                "Invalid effect list"
            );
            if id < 16 {
                available |= 1 << id;
            }
        }
        let mask = limit & available;
        ensure!(mask != 0, "No supported quick effects available.");
        Ok(Self { pid, regions, mask })
    }

    pub fn control(self, zone: u8) -> Result<Control> {
        let valid = if self.pid == STRIPS {
            (26..=28).contains(&zone) && self.regions & (1 << zone) != 0
        } else {
            zone == 0
        };
        ensure!(valid, "Invalid lighting zone");
        Ok(Control::BluetoothEffect {
            zone,
            mask: self.mask,
        })
    }

    pub fn current(self, io: &dyn Channel, zone: u8) -> Result<Value> {
        self.control(zone)?;
        let payload = Protocol { io, pid: self.pid }.get([0x10, 0x83, PROFILE, zone], 10)?;
        let &[id, _, _, count @ 0..=2, ..] = payload.as_slice() else {
            bail!("Invalid effect payload");
        };
        let size = 4 + usize::from(count) * 3;
        ensure!(
            id < 16
                && self.mask & (1 << id) != 0
                && (payload.len() == size
                    || payload.len() == 10 && payload[size..].iter().all(|&b| b == 0)),
            "Invalid effect payload"
        );
        let mut bytes = vec![PROFILE, zone];
        bytes.extend_from_slice(&payload[..size]);
        let value = presets::decode(&bytes, self.mask, PROFILE, zone)?;
        ensure!(
            supports(self.pid, self.mask, value),
            "Invalid lighting setting"
        );
        Ok(value)
    }

    pub fn apply(self, io: &dyn Channel, change: Change, slot: Option<u8>) -> Result<()> {
        let Control::BluetoothEffect { zone, .. } = change.control else {
            bail!("Invalid Bluetooth setting")
        };
        ensure!(
            self.pid == change.pid
                && change.control == self.control(zone)?
                && change.next != change.previous
                && supports(self.pid, self.mask, change.next),
            "Invalid lighting setting"
        );
        scenes::require_device_management(self.pid)?;
        ensure!(
            Self::read(io, self.pid)? == self,
            "Lighting capabilities changed"
        );
        ensure!(
            self.current(io, zone)? == change.previous,
            "Bluetooth device or value changed"
        );

        let data = presets::data(PROFILE, zone, change.next)?;
        super::accessory::check_slot(Protocol { io, pid: self.pid }, slot)?;
        Protocol { io, pid: self.pid }.set([0x10, 3, PROFILE, zone], &data[2..], || {
            scenes::require_device_management(self.pid)
        })?;
        ensure!(
            Self::read(io, self.pid)? == self && self.current(io, zone)? == change.next,
            "Bluetooth change was not confirmed"
        );
        Ok(())
    }
}

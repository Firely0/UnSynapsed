//! Mouse rzDevice30 uses 0B/84 and 0B/04 with profile 1. That table
//! can persist when the active standalone slot changes. It is never a
//! substitute for the live sensor, a slot export or a stored USB profile.
//!
//! Synapse's taskRunnerSetDPI builds zero-based IDs on write and checks
//! one-based IDs on read. The Basilisk V4 HyperSpeed capture instead
//! preserves the IDs and the third component. See docs/catalog-audit.md.
use super::{Protocol, accessory};
use crate::catalog::{Change, Control, PRODUCTS, Value, onboard, valid_stage};
use anyhow::{Context, Result, bail, ensure};

const GET: [u8; 4] = [11, 0x84, 1, 0];
const SET: [u8; 4] = [11, 4, 1, 0];
const WIDTH: usize = 7;
const COUNT: usize = 5;
const SIZE: usize = 3 + COUNT * WIDTH;
const V4_HYPERSPEED: u16 = 0xec;

#[derive(PartialEq, Eq)]
pub(super) struct Table {
    pid: u16,
    bytes: Vec<u8>,
    pub control: Control,
    pub value: Value,
}

impl Table {
    pub fn read(device: Protocol<'_>) -> Result<Self> {
        let pid = device.pid;
        let p = PRODUCTS.get(&pid).context("Unknown Bluetooth model")?;
        ensure!(
            p.family == "Mouse"
                && p.variant == "BLE"
                && p.controls
                    .contains(&Control::BluetoothStages { editable: true }),
            "Unsupported Bluetooth control"
        );
        let bytes = device.get(GET, SIZE - 1)?;
        let [token, count @ 1..=5, entries @ ..] = bytes.as_slice() else {
            bail!("Check stage count and DPI")
        };
        let expected = usize::from(*count) * WIDTH;
        // Several versions omit just the highest byte of the final Z.
        ensure!(
            entries.len() == expected || entries.len() + 1 == expected,
            "Invalid Bluetooth response length"
        );
        let field = crate::panels::sensitivity(p.model).context("Unknown DPI route")?;
        let mut seen = [false; COUNT + 1];
        let mut selected = None;
        let mut points = [[0; 2]; COUNT];
        let mut editable = usize::from(*count) == COUNT;
        for (i, entry) in entries.chunks(WIDTH).enumerate() {
            let id = usize::from(entry[0]);
            ensure!(id <= COUNT && !seen[id], "Check stage count and DPI");
            seen[id] = true;
            if entry[0] == *token {
                selected = Some(i as u8 + 1);
            }
            let xy = [
                u16::from_le_bytes([entry[1], entry[2]]),
                u16::from_le_bytes([entry[3], entry[4]]),
            ];
            ensure!(
                xy.iter()
                    .all(|v| (field.min..=field.max).contains(&i32::from(*v))),
                "DPI stage outside device range"
            );
            points[i] = xy;
            // Never reconstruct hidden stages, reorder IDs or throw away
            // unexplained Z/marker fields on a nonstandard device.
            editable &= id == i + 1
                && valid_stage(pid, xy)
                && (pid == V4_HYPERSPEED || entry[5..].iter().all(|&v| v == 0));
        }
        let value = Value::Stages {
            active: selected.context("Check stage count and DPI")?,
            count: *count,
            dpi: points,
        };
        if editable {
            editable = match onboard::MODELS.get(&p.model).map(|o| o.slots) {
                Some(1) => true,
                Some(2..=8) => accessory::active_profile(device).ok() == Some(1),
                _ => false,
            };
        }
        Ok(Self {
            pid,
            bytes,
            control: Control::BluetoothStages { editable },
            value,
        })
    }

    fn payload(&self, c: Change) -> Result<[u8; SIZE]> {
        ensure!(
            self.pid == c.pid
                && c.control == self.control
                && !self.control.read_only()
                && c.previous == self.value
                && c.previous != c.next,
            "Read Bluetooth controls again"
        );
        let Value::Stages {
            active: active @ 1..=5,
            count: 5,
            dpi,
        } = c.next
        else {
            bail!("Check stage count and DPI")
        };
        let mut body = [0; SIZE];
        body[..self.bytes.len()].copy_from_slice(&self.bytes);
        body[0] = active;
        for (i, xy) in dpi.into_iter().enumerate() {
            ensure!(valid_stage(self.pid, xy), "DPI stage outside device range");
            let offset = 2 + i * WIDTH;
            if self.pid != V4_HYPERSPEED {
                body[offset] = i as u8;
            }
            body[offset + 1..offset + 3].copy_from_slice(&xy[0].to_le_bytes());
            body[offset + 3..offset + 5].copy_from_slice(&xy[1].to_le_bytes());
        }
        Ok(body)
    }

    pub fn apply(&self, device: Protocol<'_>, c: Change) -> Result<()> {
        let body = self.payload(c)?;
        ensure!(
            device.pid == self.pid && Self::read(device)? == *self,
            "DPI stages changed. Read controls again"
        );
        device.set(SET, &body, || Ok(()))?;
        let after = Self::read(device)?;
        ensure!(
            after.value == c.next
                && after.control == self.control
                && after.bytes.len() == self.bytes.len()
                && after.bytes[2..]
                    .chunks(WIDTH)
                    .zip(self.bytes[2..].chunks(WIDTH))
                    .all(|(new, old)| new[0] == old[0] && new[5..] == old[5..]),
            "Bluetooth change was not confirmed"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;

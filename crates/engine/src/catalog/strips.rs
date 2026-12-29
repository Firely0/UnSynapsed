//! Glitter controllers report detected (16-bit) and configured (8-bit)
//! lengths separately. The only length write replaces the whole port table.
use super::{Link, Value};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
mod wiring;
pub use wiring::{FANS, KEY, Port, Wiring};
pub const HDK: u16 = 0x0f09;
pub const USB: u16 = 0xf1f;
pub const WIRELESS: u16 = 0xf2c;
pub const TOTAL: u16 = 240;
pub fn spec(pid: u16) -> Option<(u8, u8, u8)> {
    match pid {
        USB => Some((0x3f, 6, 80)),
        WIRELESS => Some((0x1f, 3, 120)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ports {
    pub physical: [u16; 6],
    pub configured: [u8; 6],
}
impl Ports {
    fn decode(count: u8, physical: &[u8], configured: &[u8]) -> Result<Self> {
        let bytes = usize::from(count) * 2;
        ensure!(
            matches!(count, 3 | 6) && physical.len() >= bytes + 2 && physical[..2] == [3, count],
            "Unexpected LED detection response"
        );
        ensure!(
            configured.len() > bytes && configured[0] == count,
            "Unexpected port count"
        );
        let mut p = Self {
            physical: [0; 6],
            configured: [0; 6],
        };
        let mut found = [false; 6];
        for i in 0..usize::from(count) {
            p.physical[i] = u16::from_be_bytes([physical[2 + i * 2], physical[3 + i * 2]]);
            let zone = usize::from(configured[1 + i * 2]);
            ensure!(
                (26..26 + usize::from(count)).contains(&zone) && !found[zone - 26],
                "Unknown or repeated ARGB port"
            );
            found[zone - 26] = true;
            p.configured[zone - 26] = configured[2 + i * 2];
        }
        Ok(p)
    }
    pub fn read(l: &mut Link) -> Result<Self> {
        let Some((tx, n, _)) = spec(l.pid) else {
            bail!("Unknown ARGB controller")
        };
        let detected = l.request(tx, 0, 0xb5, 2 + 2 * n, &[3, n])?;
        let table = l.request(tx, 15, 0x88, 1 + 2 * n, &[n])?;
        Self::decode(n, &detected, &table)
    }
    pub fn length(&self, index: usize) -> u16 {
        if self.physical[index] == 0 {
            0
        } else if self.configured[index] == 0 {
            self.physical[index]
        } else {
            u16::from(self.configured[index])
        }
    }
    // For playback, a configured count is authoritative while a port is
    // connected. Keep detection values intact for diagnostics and writes.
    pub(super) fn playback_inventory(mut self) -> Self {
        for i in 0..6 {
            if self.physical[i] != 0 && self.configured[i] != 0 {
                self.physical[i] = u16::from(self.configured[i]);
            }
        }
        self
    }
    pub fn total(&self) -> u32 {
        (0..6).map(|i| u32::from(self.length(i))).sum()
    }
    pub fn title(&self) -> String {
        format!(
            "{} active ports · {} LEDs",
            self.physical.iter().filter(|v| **v != 0).count(),
            self.total()
        )
    }
    pub fn limits(&self, pid: u16) -> Result<()> {
        let Some((_, n, max)) = spec(pid) else {
            bail!("Unknown controller")
        };
        ensure!(
            self.physical.iter().map(|v| u32::from(*v)).sum::<u32>() <= u32::from(TOTAL)
                && self.physical.iter().all(|v| *v <= u16::from(max)),
            "The detected LED count exceeds the controller's limits. Disconnect excess strips before editing."
        );
        ensure!(
            self.total() <= u32::from(TOTAL) && self.configured.iter().all(|v| *v <= max),
            "Choose at most {max} LEDs per port and {TOTAL} in total."
        );
        ensure!(
            (usize::from(n)..6).all(|i| self.physical[i] == 0 && self.configured[i] == 0),
            "Unknown LED port"
        );
        Ok(())
    }
    fn table(self, pid: u16, old: Self) -> Result<Vec<u8>> {
        self.limits(pid)?;
        let (_, n, _) = spec(pid).unwrap();
        ensure!(
            self.physical == old.physical && self.configured != old.configured,
            "Only LED counts can change"
        );
        let mut bytes = vec![n];
        for i in 0..n {
            let j = i as usize;
            let value = self.configured[j];
            ensure!(
                old.configured[j] == value || (old.physical[j] != 0 && value > 0),
                "Only active strips can be adjusted"
            );
            bytes.extend_from_slice(&[26 + i, value]);
        }
        Ok(bytes)
    }
    pub(super) fn change(l: &mut Link, old: Value, next: Value) -> Result<()> {
        let (Value::Ports(before), Value::Ports(after)) = (old, next) else {
            bail!("Expected LED counts")
        };
        let table = after.table(l.pid, before)?;
        ensure!(
            Self::read(l)? == before,
            "The ARGB ports changed. Read the controller again."
        );
        let (tx, _, _) = spec(l.pid).unwrap();
        let ack = l.request(tx, 15, 8, table.len() as u8, &table);
        let actual = Self::read(l)?;
        if actual == after {
            return Ok(());
        }
        ensure!(
            actual.physical == before.physical,
            "LED detection changed. Check the connections and read the controller again."
        );
        if actual == before {
            ack?;
            bail!("Controller did not accept the LED counts")
        }
        // Revert a partial table only if every field is still ours.
        ensure!(
            actual
                .configured
                .iter()
                .enumerate()
                .all(|(i, v)| *v == before.configured[i] || *v == after.configured[i]),
            "Another app changed the LED counts. Refresh before editing."
        );
        let mut previous = vec![table[0]];
        for i in 0..table[0] {
            previous.extend_from_slice(&[26 + i, before.configured[i as usize]]);
        }
        l.request(tx, 15, 8, previous.len() as u8, &previous)?;
        ensure!(
            Self::read(l)? == before,
            "Could not restore all ARGB ports. Read the controller again."
        );
        bail!("Only part of the LED layout was accepted. The original counts were restored.")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_inventory_ignores_detection_noise_but_not_layout_changes() {
        let old = Ports {
            physical: [3, 0, 0, 8, 6, 67],
            configured: [6, 12, 12, 8, 6, 24],
        };
        let mut new = old;
        new.physical[5] = 74;
        assert_eq!(old.playback_inventory(), new.playback_inventory());
        new.physical[5] = 0;
        assert_ne!(old.playback_inventory(), new.playback_inventory());
        new = old;
        new.configured[5] = 25;
        assert_ne!(old.playback_inventory(), new.playback_inventory());
        new = old;
        new.configured[5] = 0;
        let mut changed = new;
        changed.physical[5] = 74;
        assert_ne!(new.playback_inventory(), changed.playback_inventory());
    }
    #[test]
    fn detection_and_configuration_have_different_orders_and_widths() -> Result<()> {
        let mut v = Ports::decode(3, &[3, 3, 0, 60, 0, 40, 0, 0], &[3, 27, 32, 28, 0, 26, 0])?;
        assert_eq!(v.length(0), 60);
        assert_eq!(v.total(), 92);
        let before = v;
        v.configured[0] = 42;
        assert_eq!(v.table(WIRELESS, before)?, vec![3, 26, 42, 27, 32, 28, 0]);
        v.configured[2] = 16;
        assert!(v.table(WIRELESS, before).is_err());
        v = before;
        v.physical[0] = 256;
        assert!(v.limits(WIRELESS).is_err());
        assert!(Ports::decode(3, &[3, 3, 0, 60, 0, 40, 0, 0], &[3, 26, 32, 28, 0, 26, 0]).is_err());
        Ok(())
    }
    #[test]
    fn active_strips_are_bounded_per_output_and_per_controller() {
        let mut ports = Ports {
            physical: [40; 6],
            configured: [0; 6],
        };
        assert!(ports.limits(USB).is_ok());
        ports.configured[1] = 41;
        assert!(ports.limits(USB).is_err());
        ports.physical = [80, 60, 80, 0, 0, 0];
        ports.configured = [81, 0, 0, 0, 0, 0];
        assert!(ports.limits(USB).is_err());
        assert!(ports.limits(WIRELESS).is_ok());
    }
}

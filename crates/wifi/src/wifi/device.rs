//! The light grants ownership to this connection's adapter. A manual
//! override must not take over from, or release, another controller.
use super::*;
use std::io::{Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Status {
    pub owner: Option<[u8; 6]>,
    pub power: bool,
    pub kind: u8,
}
impl Status {
    pub(super) fn read(r: &[u8]) -> Result<Self> {
        ensure!(r.len() == 4 || r.len() >= 10, "Incomplete light mode reply");
        ensure!(
            matches!(r[0], 0 | 3) && r[2] <= 1 && r[3] <= 2,
            "Unknown light mode"
        );
        let address: [u8; 6] = if r.len() >= 10 {
            r[4..10].try_into()?
        } else {
            [0; 6]
        };
        let owner = match r[0] {
            0 if address == [0; 6] => None,
            3 if address != [0; 6] && address != [255; 6] => Some(address),
            _ => {
                anyhow::bail!("Light mode changed. Release the other controller and read it again.")
            }
        };
        Ok(Self {
            owner,
            power: r[2] == 1,
            kind: r[3],
        })
    }
}
impl<T: Read + Write> Session<T> {
    pub(super) fn status(&mut self) -> Result<Status> {
        let state = Status::read(&self.command(0, 0x84, &[])?)?;
        ensure!(
            self.owner == state.owner,
            "Another controller may own this light. Release control and read it again."
        );
        Ok(state)
    }
    pub(super) fn change_mode(
        &mut self,
        owner: Option<[u8; 6]>,
        power: Option<bool>,
        kind: Option<u8>,
    ) -> Result<Status> {
        let mut data = [0; 10];
        data[1] = if kind.is_some() || power.is_some() {
            0
        } else {
            255
        };
        data[2] = power.map_or(255, u8::from);
        data[3] = kind.unwrap_or(255);
        if let Some(mac) = owner {
            data[0] = 3;
            data[4..].copy_from_slice(&mac);
        }
        self.command(0, 4, &data)?;
        self.owner = owner;
        let status = self.status()?;
        ensure!(
            power.is_none_or(|on| status.power == on) && kind.is_none_or(|v| status.kind == v),
            "The light did not confirm the change"
        );
        Ok(status)
    }
    pub(super) fn acquire(&mut self, light: Light) -> Result<[u8; 6]> {
        ensure!(
            self.is_aether() && room_lights::supports_stream(light.pid) && self.owner.is_none(),
            "This light does not support an Aether session"
        );
        self.verify(light)?;
        let mac: [u8; 6] = self
            .command(0, 0xca, &[])?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Missing controller address"))?;
        ensure!(
            mac != [0; 6] && mac != [255; 6],
            "Invalid controller address"
        );
        let before = self.status()?;
        // Keep the device's current power and white / RGB selection.
        self.owner = Some(mac);
        self.change_mode(Some(mac), None, Some(before.kind))?;
        Ok(mac)
    }
    pub(super) fn release(&mut self, light: Light) -> Result<()> {
        self.verify(light)?;
        let owner = self.owner.context("No light override is active")?;
        let state = Status::read(&self.command(0, 0x84, &[])?)?;
        if state.owner.is_none() {
            self.owner = None;
            return Ok(());
        }
        ensure!(
            state.owner == Some(owner),
            "Control changed hands. No release command was sent."
        );
        self.change_mode(None, None, None)?;
        Ok(())
    }
}

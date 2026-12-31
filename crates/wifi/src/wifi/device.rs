//! The light grants ownership to this connection's adapter. A manual
//! override must not take over from, or release, another controller.
use super::*;
use std::io::{Read, Write};

fn binary_selector(pid: u16, kind: Option<u8>) -> bool {
    matches!(pid, 0x30d..=0x30f) && matches!(kind, Some(0 | 1))
}

fn white_channel(pid: u16, kind: Option<u8>) -> bool {
    // Lamp Pro, Lamp and Light Bulb use 0/1 to select the active channel.
    // A combined mode and a monitor bar's separate panel can still use both.
    kelvin(pid).is_some()
        && mode_warning(pid, kind).is_none()
        && !(binary_selector(pid, kind) && kind == Some(1))
}

fn mode_warning(pid: u16, kind: Option<u8>) -> Option<&'static str> {
    // A model description (RGB strip, combined white and RGB monitor bar)
    // cannot authorize a change from an unexpected white-only mode.
    if pid == KEY_LIGHT || binary_selector(pid, kind) || matches!(kind, Some(1 | 2)) {
        None
    } else if kind == Some(0) {
        Some(
            "This light only reported white light. There is no verified switch to color for this model. Check the light and read settings again.",
        )
    } else {
        Some(
            "The light did not confirm a supported mode. Check its controller and read settings again.",
        )
    }
}

impl Controls {
    pub fn mode_warning(&self, pid: u16) -> Option<&'static str> {
        mode_warning(pid, self.kind)
    }
    pub fn can_switch(&self, pid: u16) -> bool {
        binary_selector(pid, self.kind)
    }
    pub fn color_ready(&self, pid: u16) -> bool {
        pid == KEY_LIGHT || matches!(self.kind, Some(1 | 2))
    }
    pub fn white_ready(&self, pid: u16) -> bool {
        white_channel(pid, self.kind)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Status {
    pub owner: Option<[u8; 6]>,
    pub power: bool,
    pub kind: u8,
}
impl Status {
    pub(super) fn require_white(self, pid: u16) -> Result<()> {
        ensure!(
            white_channel(pid, Some(self.kind)),
            "Read lighting again before making this change."
        );
        Ok(())
    }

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
    pub(super) fn checked_mode(&mut self, pid: u16) -> Result<Status> {
        let status = self.status()?;
        if let Some(reason) = mode_warning(pid, Some(status.kind)) {
            anyhow::bail!(reason);
        }
        Ok(status)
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
    pub(super) fn acquire(
        &mut self,
        light: Light,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<[u8; 6]> {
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
        let before = self.checked_mode(light.pid)?;
        // Keep the device's current power and white / RGB selection.
        authorize()?;
        self.owner = Some(mac);
        self.change_mode(Some(mac), None, Some(before.kind))?;
        Ok(mac)
    }
    pub(super) fn release(&mut self, light: Light) -> Result<()> {
        self.end_override(light, None, || false)
    }

    pub(super) fn end_override(
        &mut self,
        light: Light,
        suspended: Option<u8>,
        power_off: impl FnOnce() -> bool,
    ) -> Result<()> {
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
        let bar = light.pid == 0x316 && matches!(state.kind, 1 | 2);
        let shutdown = bar && power_off();
        if bar && !shutdown && !state.power && suspended == Some(state.kind) {
            // Stop can withdraw shutdown permission during the final reads.
            // Undo only our own idle/display suspension, then check the owner
            // again before ordinary handback. Do not retry an uncertain SET.
            let resumed = self.change_mode(state.owner, Some(true), Some(state.kind));
            if !self.interrupted() {
                self.release(light)?;
            }
            resumed?;
        } else if shutdown && state.power {
            // 0316 explicitly combines release with power off at shutdown.
            // Both selectors are left alone (FF). This is distinct from an
            // ordinary power edit and from handing back an override on quit.
            let result = self.command(0, 4, &[0, 255, 0, 255, 0, 0, 0, 0, 0, 0]);
            if let Err(e) = result {
                if !self.interrupted() {
                    self.release(light)?;
                }
                return Err(e);
            }
            let after = Status::read(&self.command(0, 0x84, &[])?)?;
            if after.owner == Some(owner) {
                // A light can reject the special command while still
                // acknowledging the packet. Return our own lease normally.
                self.release(light)?;
            }
            self.owner = None;
            ensure!(
                after.owner.is_none() && !after.power,
                "The light did not confirm the change"
            );
        } else {
            self.change_mode(None, None, None)?;
        }
        Ok(())
    }
}

//! High-speed mice have a live selector (0) and a desktop rate per profile.
//! Temporary overrides must never leak into a stored high-speed selector.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Polling {
    route: u16,
    connection: Connection,
    selector: u8,
    pub hz: u16,
}

impl Polling {
    pub fn needs_receiver_restart(self) -> bool {
        self.route == DOCK && self.selector == 0 && self.hz == 8000
    }
    pub fn from_snapshot(r: Route, s: &Snapshot) -> Option<Self> {
        let selector = if r.receiver_polling() {
            0
        } else if (1..=5).contains(&s.slot) {
            s.slot
        } else {
            return None;
        };
        Some(Self {
            route: r.id,
            connection: r.connection,
            selector,
            hz: s.hz?,
        })
    }

    pub(super) fn matches_slot(self, slot: u8) -> bool {
        self.selector == 0 || self.selector == slot
    }
}

impl Link {
    /// The V2 dock can echo 8 kHz after reconnect while delivering 1 kHz.
    /// Repeating the same SET did not help on 00F1. One verified transition
    /// through 1 kHz restored high-speed delivery. Never do this on a GET,
    /// a periodic tick, or the stored selector, even on a lost acknowledgement.
    pub fn restart_receiver(&mut self, before: Polling, key: &Slot) -> Result<Polling> {
        ensure!(
            before.needs_receiver_restart() && self.pid == DOCK,
            "This polling connection does not require a restart"
        );
        let verify = |link: &mut Link| -> Result<()> {
            link.verify()?;
            link.check_polling_link(before.hz)?;
            ensure!(
                link.onboard_mode()? == 0
                    && link.slot()? == key.id
                    && link.mouse_key(key.id)? == *key
                    && link.rate_at(key.id)? == before.hz
                    && link.slot()? == key.id,
                "Polling profile changed. Refresh the mouse."
            );
            Ok(())
        };
        verify(self)?;
        let low = self.set_rate(before, 1000)?;
        let high = verify(self)
            .and_then(|()| self.set_rate(low, before.hz))
            .context("Could not finish restarting high-speed polling. Refresh the receiver rate")?;
        verify(self)?;
        Ok(high)
    }

    pub fn polling_route(&self) -> Route {
        route(self.pid).via(self.io.paired_receiver().map(|(pid, _)| pid))
    }

    pub fn polling(&mut self) -> Result<Polling> {
        let r = self.polling_route();
        let selector = if r.receiver_polling() {
            0
        } else {
            self.slot()?
        };
        let hz = self.rate_at(selector)?;
        ensure!(
            selector == 0 || self.slot()? == selector,
            "Polling profile changed"
        );
        Ok(Polling {
            route: self.pid,
            connection: r.connection,
            selector,
            hz,
        })
    }

    // Synapse 231/mw/763 uses 00:C0/40 for an explicit onboard profile as
    // well as the live rate. A dock can return [0, 1] and [2, 8] together.
    pub(super) fn rate_at(&mut self, selector: u8) -> Result<u16> {
        let route = self.polling_route();
        let (command, base) = if route.receiver_polling() {
            (cmd::DOCK_POLL_RATE, 8000)
        } else {
            ensure!(selector != 0, "A polling profile is required");
            (cmd::POLL_RATE, 1000)
        };
        ensure!(selector <= 5, "Invalid polling profile");
        let read =
            |link: &mut Link, command: cmd::Command, base: u16, selector: u8| -> Result<u16> {
                let [echo, divisor] = command.read(link, 2, &[selector])?[..] else {
                    bail!("Malformed polling reply")
                };
                ensure!(
                    echo == selector && divisor.is_power_of_two(),
                    "Invalid polling selector or divisor"
                );
                let hz = base / u16::from(divisor);
                ensure!(route.rates.contains(&hz), "Unexpected rate {hz}");
                Ok(hz)
            };
        match read(self, command, base, selector) {
            Ok(hz) => Ok(hz),
            Err(error) if self.pid == DOCK => {
                if !self.shared_polling_dock()? {
                    return Err(error);
                }
                let active = self.slot()?;
                let bank = if selector == 0 { active } else { selector };
                let hz = read(self, cmd::POLL_RATE, 1000, bank)?;
                ensure!(
                    self.slot()? == active && self.shared_polling_dock()?,
                    "Polling connection or profile changed"
                );
                Ok(hz)
            }
            Err(error) => Err(error),
        }
    }

    /// A save of one existing profile field. Check the old bank separately
    /// even if the live command already reported success or was a no-op.
    pub(super) fn save_rate(
        &mut self,
        slot: u8,
        old: u16,
        hz: u16,
        guard: impl Fn(&mut Link) -> Result<()>,
    ) -> Result<()> {
        let route = self.polling_route();
        ensure!(
            (1..=5).contains(&slot) && route.rates.contains(&hz),
            "Unsupported profile rate"
        );
        let current = self.rate_at(slot)?;
        guard(self)?;
        if current == hz {
            return Ok(());
        }
        ensure!(
            current == old,
            "Saved polling rate changed. Read the mouse again"
        );
        let (command, base) = if route.receiver_polling() {
            self.check_polling_link(hz)?;
            (cmd::DOCK_POLL_RATE, 8000)
        } else {
            (cmd::POLL_RATE, 1000)
        };
        ensure!(
            route.connection == self.polling_route().connection,
            "Polling connection changed"
        );
        if let Err(error) = command.write(self, 2, &[slot, (base / hz) as u8]) {
            let readback = guard(self).and_then(|_| self.rate_at(slot));
            return Err(error.context(match readback {
                Ok(rate) => format!("Polling save unconfirmed. Profile {slot} now reads {rate} Hz"),
                Err(_) => format!("Polling save unconfirmed. Could not verify profile {slot}"),
            }));
        }
        self.confirm(
            |l| {
                let value = l.rate_at(slot)?;
                ensure!(value == old || value == hz, "Polling changed during save");
                Ok(value == hz)
            },
            "Saved polling rate",
        )?;
        guard(self)
    }

    pub(super) fn apply_rate(&mut self, check: &ApplyCheck, hz: u16) -> Result<()> {
        let before = check.polling.context("Missing polling check")?;
        let slot = check.destination();
        check.verify_profile(self)?;
        if let Some(old) = check.saved_polling {
            ensure!(
                self.rate_at(slot)? == old,
                "Saved polling changed. Refresh the mouse"
            );
        }
        let live = self.set_rate(before, hz)?;
        if let Some(old) = check.saved_polling {
            self.save_rate(slot, old, hz, |l| {
                check.verify(l)?;
                ensure!(
                    l.polling()? == live,
                    "Receiver rate changed. Read the mouse again"
                );
                Ok(())
            })?;
            // A receiver can already report 8 kHz while the bank held 1 kHz.
            // Saving the bank alone did not restore delivery on the test dock.
            // Verify the new bank first. A real live transition above already
            // accomplished this, and an ordinary matching save needs no SET.
            if (check.fields.reselect || old != hz)
                && before.needs_receiver_restart()
                && before.hz == hz
                && let Some(key) = &check.identity
            {
                self.restart_receiver(before, key)
                    .context("Profile rate saved. Could not refresh high-speed polling")?;
            }
        }
        Ok(())
    }

    pub fn set_rate(&mut self, before: Polling, hz: u16) -> Result<Polling> {
        let r = self.polling_route();
        ensure!(
            self.pid == before.route && r.connection == before.connection,
            "Device connection changed"
        );
        ensure!(r.rates.contains(&hz), "Rate unsupported on this receiver");
        self.verify()?;
        ensure!(
            self.polling()? == before,
            "Polling rate or onboard profile changed. Refresh the mouse"
        );
        if before.hz == hz {
            return Ok(before);
        }
        // Do not select a new write destination if the user cycles profiles.
        let ack = if before.selector == 0 {
            self.check_polling_link(hz)?;
            cmd::DOCK_POLL_RATE.write(self, 2, &[0, (8000 / hz) as u8])
        } else {
            cmd::POLL_RATE.write(self, 2, &[before.selector, (1000 / hz) as u8])
        };
        if let Err(error) = ack {
            // A timeout can follow an applied change. Report only a
            // reading from this route and slot, never repeat the SET.
            let status = if let Ok(rate) = self.polling()
                && rate.selector == before.selector
                && rate.connection == before.connection
                && rate.route == before.route
            {
                format!(
                    "Polling change unconfirmed. The rate now reads {} Hz",
                    rate.hz
                )
            } else {
                "Polling change unconfirmed. Could not verify the original connection and profile"
                    .into()
            };
            return Err(error.context(status));
        }
        let expected = Polling { hz, ..before };
        self.confirm(|l| Ok(l.polling()? == expected), "polling rate")?;
        Ok(expected)
    }
}

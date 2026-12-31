//! High-speed mice have a live selector (0) and a desktop rate per profile.
//! Temporary overrides must never leak into a stored high-speed selector.
use super::*;

/// A missing rate can leave other settings readable. A different active
/// profile, observed while reading that rate, invalidates the entire sample.
#[derive(Debug)]
pub struct PollingProfileChanged;

impl fmt::Display for PollingProfileChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Polling profile changed")
    }
}
impl std::error::Error for PollingProfileChanged {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Polling {
    route: u16,
    connection: Connection,
    selector: u8,
    pub hz: u16,
}

/// Shared receivers may expose a standard read while rejecting the
/// high-speed command. Such a read never grants a write or restore token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollingReading {
    Live(Polling),
    SharedDock(u16),
}
impl PollingReading {
    pub fn live(self) -> Option<Polling> {
        match self {
            Self::Live(rate) => Some(rate),
            Self::SharedDock(_) => None,
        }
    }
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
    fn shared_2k(&mut self, peer: u16, live: u16) -> Result<bool> {
        use crate::catalog::polling::{mouse_firmware, shared_2k_firmware};
        if !matches!(live, 125 | 500 | 1000 | 2000)
            || !shared_2k_firmware(DONGLE, mouse_firmware(self))
        {
            return Ok(false);
        }
        ensure!(
            self.polling_peer()? == Some(peer),
            "Polling connection changed"
        );
        Ok(true)
    }

    pub(super) fn shared_2k_peer(&mut self, live: u16) -> Result<Option<u16>> {
        let Some(peer) = self.polling_peer()? else {
            return Ok(None);
        };
        Ok(self.shared_2k(peer, live)?.then_some(peer))
    }

    pub fn polling_limit(&mut self) -> Result<u16> {
        let Some(peer) = self.polling_peer()? else {
            return Ok(u16::MAX);
        };
        if let Ok(rate) = self.polling()
            && self.shared_2k(peer, rate.hz)?
        {
            return Ok(2000);
        }
        Ok(1000)
    }

    pub(crate) fn check_polling_link(&mut self, hz: u16) -> Result<()> {
        self.polling_guard(hz).map(drop)
    }

    // Only the high-speed live selector proves that this dock accepts writes.
    // A saved bank or the standard read-only fallback cannot authorize one.
    fn polling_guard(&mut self, hz: u16) -> Result<Option<(u16, u8)>> {
        let Some(peer) = self.polling_peer()? else {
            return Ok(None);
        };
        let live = self.polling().context("Cannot verify polling")?;
        if hz <= 1000 {
            return Ok(None);
        }
        ensure!(
            hz == 2000 && self.shared_2k(peer, live.hz)?,
            "This rate is unavailable on the shared dock. Refresh the mouse and check its firmware."
        );
        Ok(Some((peer, self.slot()?)))
    }

    fn verify_shared_rate(&mut self, expected: Option<(u16, u8)>) -> Result<()> {
        if let Some((peer, slot)) = expected {
            ensure!(self.slot()? == slot, PollingProfileChanged);
            ensure!(
                self.polling_peer()? == Some(peer),
                "Polling connection changed"
            );
        }
        Ok(())
    }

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
                key.identifies_bank()
                    && link.onboard_mode()? == 0
                    && link.slot()? == key.id
                    && link.mouse_key(key.id)? == *key
                    && link.rate_at(key.id)? == before.hz
                    && link.slot()? == key.id,
                "Polling profile changed. Refresh the mouse."
            );
            Ok(())
        };
        verify(self)?;
        let low = self.set_rate_guarded(before, 1000, verify)?;
        let high = verify(self)
            .and_then(|()| self.set_rate_guarded(low, before.hz, verify))
            .context("Could not finish restarting high-speed polling. Refresh the receiver rate")?;
        verify(self)?;
        Ok(high)
    }

    pub fn polling_route(&self) -> Route {
        route(self.pid).via(self.io.paired_receiver().map(|(pid, _)| pid))
    }

    /// #40, Dock V2 Pro with the V3 and a keyboard. Only query selector
    /// zero, after status 5, and verify the pairing and active slot on both
    /// sides of the read. Stored banks and all writes still require C0.
    pub fn observe_polling(&mut self, slot: u8) -> Result<PollingReading> {
        match self.polling_for(slot) {
            Ok(rate) => {
                ensure!(rate.matches_slot(slot), "Polling profile changed");
                Ok(PollingReading::Live(rate))
            }
            Err(error) if error.is::<crate::link::LivePollingUnsupported>() => {
                use crate::pairing::{Inventory, Status};
                let before = Inventory::read(self)?;
                if before.status(DONGLE) != Status::Awake
                    || before.devices().count() != 2
                    || !(1..=5).contains(&slot)
                {
                    return Err(error);
                }
                ensure!(self.slot()? == slot, PollingProfileChanged);
                let [0, divisor @ (1 | 2 | 4 | 8)] = cmd::POLL_RATE.read(self, 2, &[0])?[..] else {
                    bail!("Malformed polling reply")
                };
                let hz = 1000 / u16::from(divisor);
                ensure!(
                    self.polling_route().rates.contains(&hz),
                    "Unexpected rate {hz}"
                );
                ensure!(self.slot()? == slot, PollingProfileChanged);
                ensure!(
                    Inventory::read(self)? == before,
                    "Polling connection changed"
                );
                Ok(PollingReading::SharedDock(hz))
            }
            Err(error) => Err(error),
        }
    }

    pub fn polling(&mut self) -> Result<Polling> {
        self.polling_for(0)
    }

    fn polling_for(&mut self, expected_slot: u8) -> Result<Polling> {
        let r = self.polling_route();
        let selector = if r.receiver_polling() {
            0
        } else {
            let slot = self.slot()?;
            ensure!(
                expected_slot == 0 || expected_slot == slot,
                PollingProfileChanged
            );
            slot
        };
        let hz = self.rate_at(selector)?;
        ensure!(
            selector == 0 || self.slot()? == selector,
            PollingProfileChanged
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
        // Sharing limits the allowed SETs. It does not make a stored 00:8E
        // bank a trustworthy replacement for a failed live 00:C0 read.
        let [echo, divisor] = command.read(self, 2, &[selector])?[..] else {
            bail!("Malformed polling reply")
        };
        ensure!(
            echo == selector && divisor.is_power_of_two(),
            "Invalid polling selector or divisor"
        );
        let hz = base / u16::from(divisor);
        ensure!(route.rates.contains(&hz), "Unexpected rate {hz}");
        Ok(hz)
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
        let (command, base, shared) = if route.receiver_polling() {
            (cmd::DOCK_POLL_RATE, 8000, self.polling_guard(hz)?)
        } else {
            (cmd::POLL_RATE, 1000, None)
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
        self.verify_shared_rate(shared)?;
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
        let live = self.set_rate_guarded(before, hz, |l| check.verify_profile(l))?;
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
        self.set_rate_guarded(before, hz, |_| Ok(()))
    }

    /// Automatic overrides also have an owner independent of the physical
    /// selector. Recheck it at the last possible point before SET and again
    /// after readback. An uncertain acknowledgement never retries the write.
    pub fn set_rate_guarded(
        &mut self,
        before: Polling,
        hz: u16,
        mut guard: impl FnMut(&mut Self) -> Result<()>,
    ) -> Result<Polling> {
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
        let (command, base, shared) = if before.selector == 0 {
            (cmd::DOCK_POLL_RATE, 8000, self.polling_guard(hz)?)
        } else {
            (cmd::POLL_RATE, 1000, None)
        };
        guard(self)?;
        self.verify_shared_rate(shared)?;
        let ack = command.write(self, 2, &[before.selector, (base / hz) as u8]);
        if let Err(error) = ack {
            // A timeout can follow an applied change. Report only a
            // reading from this route and slot, never repeat the SET.
            let status = if guard(self).is_ok()
                && let Ok(rate) = self.polling()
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
        self.confirm_setting("polling rate", |l| {
            let actual = l.polling()?;
            ensure!(
                Polling { hz, ..actual } == expected,
                "Polling profile changed"
            );
            Ok((actual.hz != hz).then_some(Difference::Polling {
                requested: hz,
                live: actual.hz,
                stored: None,
            }))
        })?;
        self.verify_shared_rate(shared)?;
        guard(self)?;
        Ok(expected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_dock_keeps_live_and_stored_polling_separate() -> Result<()> {
        use crate::link::Transport;
        use std::{cell::Cell, rc::Rc};

        struct Shared {
            inner: Box<dyn Transport>,
            slots: Rc<Cell<[u8; 7]>>,
            stale: Rc<Cell<bool>>,
            eligible: Rc<Cell<bool>>,
        }
        impl Transport for Shared {
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                assert_ne!(packet[6..8], [0, 0x8e], "Unexpected standard bank fallback");
                if packet[7] < 128 {
                    // Only the two explicit 500 Hz changes below are allowed.
                    assert_eq!(packet[1], MOUSE);
                    assert_eq!(packet[5..8], [2, 0, 0x40]);
                    assert!(matches!(packet[8], 0 | 1));
                    assert_eq!(packet[9], if self.eligible.get() { 4 } else { 16 });
                }
                self.inner.send(packet)
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                let mut reply = self.inner.recv()?;
                match reply[6..8] {
                    [0, 0xbf] => {
                        reply[5] = 7;
                        reply[8..15].copy_from_slice(&self.slots.get());
                    }
                    [0, 0x87] if self.eligible.get() => {
                        reply[5] = 4;
                        reply[8..12].copy_from_slice(&[1, 2, 0, 0]);
                    }
                    [0, 0xc0] if self.stale.get() => reply[8] ^= 1,
                    _ => return Ok(reply),
                }
                reply[88] = reply[2..88].iter().fold(0, |sum, byte| sum ^ byte);
                Ok(reply)
            }
        }

        let slots = Rc::new(Cell::new([2, 1, 0, 232, 0, 2, 92]));
        let stale = Rc::new(Cell::new(false));
        let eligible = Rc::new(Cell::new(false));
        let mut dock = Link {
            pid: DOCK,
            io: Box::new(Shared {
                inner: crate::simulation::mock_with_inventory().io,
                slots: slots.clone(),
                stale: stale.clone(),
                eligible: eligible.clone(),
            }),
        };
        let before = dock.polling()?;
        assert_eq!(before.hz, 1000);
        assert_eq!(dock.polling_limit()?, 1000);
        let mut request = OnboardRequest {
            slot: 1,
            profile: Profile::default(),
            macros: vec![],
            cycle: false,
            expected: None,
        };
        assert_eq!(dock.review_onboard(request.clone())?.active, 1);
        request.profile.hz = 2000;
        assert!(dock.review_onboard(request).is_err());
        assert!(dock.set_rate(before, 2000).is_err());
        let live = dock.set_rate(before, 500)?;
        assert_eq!(live.hz, 500);
        assert_eq!(dock.rate_at(1)?, 1000);
        assert!(dock.save_rate(1, 1000, 2000, |_| Ok(())).is_err());
        dock.save_rate(1, 1000, 500, |_| Ok(()))?;
        assert_eq!(dock.rate_at(1)?, 500);
        slots.set([2, 1, 2, 92, 1, 0, 232]);
        assert_eq!(dock.polling_limit()?, 1000);
        assert!(dock.set_rate(live, 8000).is_err());
        stale.set(true);
        assert!(dock.polling().is_err());
        assert!(dock.rate_at(1).is_err());
        assert!(dock.set_rate(live, 1000).is_err());
        stale.set(false);
        eligible.set(true);
        assert_eq!(dock.polling_limit()?, 2000);
        dock.save_rate(1, 500, 2000, |_| Ok(()))?;
        assert_eq!(dock.polling()?.hz, 500);
        assert_eq!(dock.rate_at(1)?, 2000);
        assert_eq!(dock.rate_at(2)?, 1000);
        slots.set([2, 1, 0, 232, 0, 255, 255]);
        assert!(dock.check_polling_link(8000).is_ok());
        slots.set([2, 1, 0, 232, 1, 0, 0xa8]);
        assert!(dock.check_polling_link(500).is_err());
        Ok(())
    }
}

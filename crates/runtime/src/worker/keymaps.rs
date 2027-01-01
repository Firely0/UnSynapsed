//! Navigation follows the actual firmware list. IDs can have gaps and
//! the order need not be numeric. Releasing a held map must target the
//! same profile, same map records and same temporary selection.
use super::*;
use crate::bindings::keymaps::Action;
use crate::catalog::onboard::{Inventory, Request, Response, joystick::PID, keymap::Maps};
use crate::catalog::units::Unit;
use anyhow::{bail, ensure};

#[derive(Debug)]
pub(super) struct Released;
impl std::fmt::Display for Released {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keymap shortcut released")
    }
}
impl std::error::Error for Released {}

pub(super) struct Temporary {
    unit: Unit,
    inventory: Inventory,
    maps: Maps,
    before: u8,
    trigger: HeldKey,
    start: Instant,
}

impl Temporary {
    pub fn pressed(&self) -> bool {
        self.start.elapsed() < Duration::from_secs(120) && self.trigger.pressed().unwrap_or(false)
    }
    fn restore(self, session: &mut Session) -> Result<u8> {
        // Request::Keymaps verifies both inventory and Maps immediately before
        // issuing the switch. Never override another change on key release.
        let Response::Keymaps(_, maps, true) = session.on_keypad(self.unit, |s| {
            s.extra.get(PID).memory(
                &s.radios,
                Request::Keymaps(self.inventory, Some((self.maps, self.before))),
            )
        })?
        else {
            bail!("No keymap reply")
        };
        ensure!(
            maps.active == self.before,
            "Keymap restoration was not confirmed."
        );
        Ok(maps.active)
    }
}
impl Session {
    // Key release runs outside the original request and opens a fresh link.
    fn on_keypad<T>(&mut self, unit: Unit, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        ensure!(
            unit.pid == PID
                && !unit.bluetooth
                && self.usb.contains(&PID)
                && self.arrival(PID) == Some(unit),
            "The keypad disconnected."
        );
        on_unit(Some(unit), || run(self))
    }
    pub(super) fn end_keymap(&mut self, send: &impl Fn(Reply)) {
        if let Some(held) = self.held_map.take() {
            match held.restore(self) {
                Ok(id) => send(Reply::MapStatus(PID, id, false)),
                Err(e) => send(Reply::Error(format!(
                    "Could not restore the previous keymap. Check Onboard profiles. {e:#}"
                ))),
            }
        }
    }
    pub(super) fn check_keymap(&self, job: &Job) -> Result<()> {
        if self.held_map.is_none() {
            return Ok(());
        }
        let edits = match job {
            Job::SelectMap(pid, ..) => *pid == PID,
            Job::Button(target, Some(_), ..) => target.pid == PID,
            Job::Switch(t) => t.pid == PID,
            Job::Memory(r) => r.pid() == PID && !matches!(r, Request::Inspect(_)),
            _ => false,
        };
        ensure!(!edits, "Release the keymap shortcut and try again.");
        Ok(())
    }
    pub(super) fn select_map(
        &mut self,
        pid: u16,
        slot: Slot,
        action: Action,
        trigger: HeldKey,
    ) -> Result<Reply> {
        ensure!(
            pid == PID && self.usb.contains(&pid),
            "Connect the keypad before switching keymaps."
        );
        ensure!(
            self.held_map.is_none() && action.valid(0),
            "Invalid keymap change."
        );
        let momentary = matches!(action, Action::Hold(_));
        let unit = momentary
            .then(|| {
                crate::catalog::units::selected()
                    .filter(|u| u.pid == PID && !u.bluetooth && self.arrival(PID) == Some(*u))
                    .context("Connect the keypad before switching keymaps.")
            })
            .transpose()?;
        if momentary && !trigger.pressed()? {
            return Ok(Reply::Acknowledged);
        }
        let device = self.extra.get(pid);
        let Response::Inventory(inv) = device.memory(&self.radios, Request::Inspect(pid))? else {
            bail!("No slot inventory")
        };
        ensure!(
            !inv.driver && slot.matches(&inv.key(inv.active)?),
            "Activate the linked profile in standalone mode before switching keymaps."
        );
        let Response::Keymaps(inv, current, _) =
            device.memory(&self.radios, Request::Keymaps(inv, None))?
        else {
            bail!("No keymaps")
        };
        let before = current.active;
        let ids = current.entries.iter().map(|e| e.id).collect::<Vec<_>>();
        let target = action.target(before, &ids)?;
        if target == before || (momentary && !trigger.pressed()?) {
            return Ok(Reply::Acknowledged);
        }
        let reply =
            match device.memory(&self.radios, Request::Keymaps(inv, Some((current, target)))) {
                Err(e) if momentary && e.is::<Released>() => return Ok(Reply::Acknowledged),
                result => result?,
            };
        if let Some(unit) = unit {
            let Response::Keymaps(inventory, maps, true) = reply else {
                bail!("No keymap confirmation")
            };
            self.held_map = Some(Temporary {
                unit,
                inventory,
                maps,
                before,
                trigger,
                start: Instant::now(),
            });
            return Ok(Reply::MapStatus(pid, target, true));
        }
        Ok(Reply::Memory(pid, Ok(reply)))
    }
}

#[test]
fn a_held_map_only_restores_on_the_original_keypad() -> Result<()> {
    use crate::catalog::units::{self, Scope};
    let old = Unit::new(PID, b"keypad", 1);
    let new = Unit::new(PID, b"keypad", 2);
    let mut state = Session::default();
    state.usb.push(PID);
    state.arrivals.insert(PID, old);
    Scope::primary().run(|| {
        state.on_keypad(old, |_| {
            assert_eq!(units::selected(), Some(old));
            assert!(!units::accepts(PID, || Some(new)));
            Ok(())
        })
    })?;
    state.arrivals.insert(PID, new);
    assert!(
        state
            .on_keypad(old, |_| -> Result<()> { panic!("replaced keypad") })
            .is_err()
    );
    Ok(())
}

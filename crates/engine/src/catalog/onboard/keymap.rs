//! On the analog keypad the profile and keymap are two separate addresses.
//! 02/37 selects the address for later commands. Only the separate Switch
//! keymap action can issue 02/36 to change the user's active map.
use super::{Link, joystick, spec};
use anyhow::{Context, Result, bail, ensure};

mod list;
pub use list::Maps;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Address {
    slot: u8,
    pub active: u8,
    previous: u8,
}

fn target(l: &mut Link) -> Result<u8> {
    ensure!(l.pid == joystick::PID, "Unsupported keymap connection");
    let reply = l.request(0, 2, 0xb7, 1, &[])?;
    let &[id @ 1..=254] = reply.as_slice() else {
        bail!("Invalid target keymap")
    };
    Ok(id)
}
fn select(l: &mut Link, id: u8, record: impl FnOnce()) -> Result<()> {
    ensure!(
        l.pid == joystick::PID && (1..=254).contains(&id),
        "Invalid keymap target"
    );
    l.set_tracked(0, (2, 0x37), &[id], record)?;
    ensure!(target(l)? == id, "Keymap target not confirmed");
    Ok(())
}

fn current(l: &mut Link, slot: u8) -> Result<u8> {
    ensure!(
        l.pid == joystick::PID && spec(l.pid).is_some_and(|s| (1..=s.slots).contains(&slot)),
        "Invalid keypad profile"
    );
    let reply = l.request(0, 2, 0xb6, 2, &[slot])?;
    let &[echo, active @ 1..=254] = reply.as_slice() else {
        bail!("Invalid active keymap")
    };
    ensure!(echo == slot, "Wrong profile in keymap reply");
    Ok(active)
}

impl Address {
    pub fn read(l: &mut Link, slot: u8) -> Result<Option<Self>> {
        if l.pid != joystick::PID {
            return Ok(None);
        }
        Ok(Some(Self {
            slot,
            active: current(l, slot)?,
            previous: target(l)?,
        }))
    }
    pub fn temporary(&self) -> bool {
        self.active != self.previous
    }

    fn verify(&self, l: &mut Link, expected: u8) -> Result<()> {
        ensure!(
            Self::read(l, self.slot)?
                == Some(Self {
                    previous: expected,
                    ..*self
                }),
            "Keymap changed. Refresh and review again."
        );
        Ok(())
    }

    fn restore(&self, l: &mut Link) -> Result<()> {
        let now = target(l)?;
        if now != self.previous {
            ensure!(
                now == self.active,
                "Another editor changed the keymap address"
            );
            select(l, self.previous, || {})?;
        }
        Ok(())
    }
}

pub(super) fn check(l: &mut Link, address: Option<Address>) -> Result<()> {
    if let Some(a) = address {
        a.verify(l, a.active)?;
    }
    Ok(())
}

/// The ordinary review is GET-only. A separate deliberate choice allows
/// targeting a different map temporarily, including during the confirmed save.
pub(super) fn with_target<T>(
    l: &mut Link,
    address: Option<Address>,
    consent: bool,
    f: impl FnOnce(&mut Link) -> Result<T>,
) -> Result<T> {
    let Some(a) = address else { return f(l) };
    ensure!(
        !a.temporary() || consent,
        "Slot {} uses keymap {}. Allow temporary keymap selection to review it. The active keymap stays the same.",
        a.slot,
        a.active
    );
    a.verify(l, a.previous)?;
    // Only a selection we could have made needs restoring. An editor
    // can independently choose the same address after a refusal.
    let mut restore = false;
    let result: Result<T> = (|| {
        if a.temporary() {
            select(l, a.active, || restore = true)?;
            a.verify(l, a.active)?;
        }
        let result = f(l)?;
        a.verify(l, a.active)?;
        Ok(result)
    })();
    if restore
        && let Err(err) = a
            .restore(l)
            .context("Could not restore the previous keymap address")
    {
        return match result {
            Ok(_) => Err(err),
            Err(previous) => Err(previous.context(format!("{err:#}"))),
        };
    }
    result
}

#[cfg(test)]
mod tests;

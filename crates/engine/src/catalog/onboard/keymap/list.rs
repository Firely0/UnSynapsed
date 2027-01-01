//! Enumeration and explicit activation of existing firmware keymaps.
//! Listing never sets a profile, a map, or an address for later edits.
use super::{Link, current, joystick};
use crate::catalog::onboard::{active, driver_mode};
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u8,
    identity: [u8; 16],
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Maps {
    pub slot: u8,
    pub active: u8,
    pub entries: Vec<Entry>,
}

fn ids(l: &mut Link, slot: u8) -> Result<Vec<u8>> {
    let data = l.request(0, 2, 0xb2, 1, &[slot])?;
    let &[echo, count @ 1..=8, ref more @ ..] = data.as_slice() else {
        bail!("Invalid keypad keymap count")
    };
    ensure!(echo == slot, "Mismatched keypad profile");
    let (ids, tail) = more
        .split_at_checked(count as usize)
        .context("Missing keymap IDs")?;
    ensure!(
        tail.iter().all(|&n| n == 0)
            && ids
                .iter()
                .enumerate()
                .all(|(i, id)| (1..=254).contains(id) && !ids[..i].contains(id)),
        "Unrecognized or duplicate keymap IDs"
    );
    Ok(ids.to_vec())
}

fn read_name(l: &mut Link, slot: u8, id: u8) -> Result<Entry> {
    // Synapse's memory engine reads a byte record, not the separate UTF-16
    // string used by other firmware. The first 16 bytes identify the map.
    let mut total = 120u8;
    let mut record = Vec::new();
    while record.len() < total as usize {
        let offset = record.len() as u8;
        let data = l.request(0, 2, 0xb5, 80, &[slot, id, offset, total])?;
        let &[echo, map, at, size @ 16..=120, ref body @ ..] = data.as_slice() else {
            bail!("Invalid keymap name record")
        };
        ensure!(
            (echo, map, at) == (slot, id, offset) && (offset == 0 || total == size),
            "Keymap name changed while reading"
        );
        total = size;
        let n = usize::from((total - offset).min(64));
        record.extend_from_slice(body.get(..n).context("Incomplete keymap name")?);
    }
    let raw = &record[16..record.len().min(116)];
    let text = raw.split(|&b| b == 0).next().unwrap_or_default();
    let name = std::str::from_utf8(text).context("Invalid keymap label")?;
    ensure!(!name.chars().any(char::is_control), "Invalid keymap label");
    Ok(Entry {
        id,
        identity: record[..16].try_into()?,
        name: if name.trim().is_empty() {
            format!("Keymap {id}")
        } else {
            name.to_owned()
        },
    })
}

impl Maps {
    pub fn read(l: &mut Link, slot: u8) -> Result<Self> {
        ensure!(
            l.pid == joystick::PID && active(l)? == slot,
            "Choose the active keypad slot"
        );
        let selected = current(l, slot)?;
        let list = ids(l, slot)?;
        ensure!(
            list.contains(&selected),
            "Active keymap missing from the device list"
        );
        let entries = list
            .iter()
            .map(|&id| read_name(l, slot, id))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            list == ids(l, slot)? && selected == current(l, slot)? && active(l)? == slot,
            "Profile or keymap changed. Refresh before continuing."
        );
        Ok(Self {
            slot,
            active: selected,
            entries,
        })
    }

    pub fn switch(&self, l: &mut Link, id: u8) -> Result<Self> {
        ensure!(
            l.pid == joystick::PID && self.entries.iter().any(|entry| entry.id == id),
            "Choose a listed keymap"
        );
        ensure!(
            self == &Self::read(l, self.slot)?,
            "Stored keymaps changed. Read the list again."
        );
        if id == self.active {
            return Ok(self.clone());
        }
        ensure!(
            !driver_mode(l, 0)? && active(l)? == self.slot && current(l, self.slot)? == self.active,
            "Activate the standalone profile and refresh before switching keymaps."
        );
        // Do not repeat a switch after a lost reply. Accept only a confirmed
        // new selection in the original, unchanged profile.
        // A refused or unsent selection must never arm a restore on key release.
        let mut attempted = false;
        let sent = l.set_tracked(0, (2, 0x36), &[self.slot, id], || attempted = true);
        if !attempted && let Err(e) = sent {
            return Err(e);
        }
        if let Err(e) = l.confirm(|l| Ok(current(l, self.slot)? == id), "Active keymap") {
            sent.context("Keymap switch unconfirmed. Refresh the list.")?;
            return Err(e);
        }
        let after = Self::read(l, self.slot)?;
        ensure!(
            after.active == id && after.entries == self.entries && !driver_mode(l, 0)?,
            "Keymap change could not be verified. Refresh before continuing."
        );
        Ok(after)
    }
}

#[cfg(test)]
mod tests;

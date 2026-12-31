//! Automatic brightness can outlive the initial editor action. Capture the
//! physical connection, radio layout and mouse bank even when there is
//! no native effect to mask. The base does not follow the mouse's bank.
use super::{Link, Result, ensure};
use crate::{
    catalog::{scenes, units::Unit},
    model::*,
    pairing::{Inventory, Status},
};

#[derive(Clone)]
pub(crate) struct Owner {
    route: u16,
    arrival: Option<Unit>,
    pub dock: Option<Inventory>,
    pub bank: Option<Slot>,
}

impl Owner {
    pub fn capture(l: &mut Link, target: Target) -> Result<Self> {
        ensure!(
            target == Target::Mouse || target == Target::Dock && l.pid == DOCK,
            "Wrong lighting connection"
        );
        let pid = route(l.pid).pid;
        let arrival = scenes::lighting_arrival(pid);
        let dock = if l.pid == DOCK {
            let inventory = Inventory::read_for_scan(l)?;
            ensure!(
                matches!(inventory.status(DONGLE), Status::Awake | Status::Asleep),
                "Receiver pairings changed. Check the receiver again."
            );
            Some(inventory)
        } else {
            None
        };
        let bank = if target == Target::Mouse {
            let slot = l.slot()?;
            let key = l.mouse_key(slot)?;
            ensure!(key.identifies_bank(), "Check the active mouse profile");
            Some(key)
        } else {
            None
        };
        let owner = Self {
            route: l.pid,
            arrival,
            dock,
            bank,
        };
        owner.connection(l)?;
        Ok(owner)
    }

    pub fn connection(&self, l: &Link) -> Result<()> {
        let pid = route(self.route).pid;
        let master = l.io.paired_receiver().map_or(pid, |r| r.0);
        ensure!(
            self.route == l.pid
                && self.arrival.is_none_or(|unit| unit.pid == master)
                && scenes::same_arrival(pid, self.arrival),
            "Lighting connection changed"
        );
        Ok(())
    }

    // Distinguish a transient transport error during resume from a
    // positively different child, including a move between physical slots.
    pub fn dock_status(&self, l: &mut Link) -> Result<Status> {
        let current = Inventory::read_for_scan(l)?;
        Ok(if self.dock.is_some_and(|d| d.same_pairing(&current)) {
            current.status(DONGLE)
        } else {
            Status::Occupied
        })
    }

    pub fn same_bank(&self, l: &mut Link) -> Result<bool> {
        let Some(key) = &self.bank else {
            return Ok(true);
        };
        // Read the active number last, after any paged header transfer.
        Ok(l.mouse_key(key.id)? == *key && l.slot()? == key.id)
    }

    pub fn verify(&self, l: &mut Link) -> Result<()> {
        self.connection(l)?;
        if self.dock.is_some() {
            match self.dock_status(l)? {
                Status::Awake => {}
                Status::Asleep if self.bank.is_none() => {}
                Status::Asleep => ensure!(
                    l.on_dock() == Some(true) || matches!(l.charging(), Ok(true)),
                    "Mouse unavailable • wake or reconnect"
                ),
                _ => anyhow::bail!("Receiver pairings changed. Check the receiver again."),
            }
        }
        ensure!(self.same_bank(l)?, "Lighting slot changed");
        Ok(())
    }
}

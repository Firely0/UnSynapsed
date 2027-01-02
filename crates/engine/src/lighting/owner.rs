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
    current_first: bool,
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
            current_first: false,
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

    // A missing contact report can exhaust four GET attempts for each
    // zone. Ask the last positive source first during the short suspend
    // delay. Only the query order survives, never the answer.
    pub(super) fn on_charger(&mut self, l: &mut Link) -> bool {
        for use_current in [self.current_first, !self.current_first] {
            let active = if use_current {
                matches!(l.charging(), Ok(true))
            } else {
                l.on_dock() == Some(true)
            };
            if active {
                self.current_first = use_current;
                return true;
            }
        }
        false
    }

    pub fn verify(&mut self, l: &mut Link) -> Result<()> {
        ensure!(
            self.available(l, false)?,
            "Mouse unavailable • wake or reconnect"
        );
        Ok(())
    }

    // A GET can fail between the initial zone checks and a SET. During
    // resume, defer only unreadable state, never a positive mismatch.
    pub(super) fn available(&mut self, l: &mut Link, waking: bool) -> Result<bool> {
        self.connection(l)?;
        if self.dock.is_some() {
            match self.dock_status(l) {
                Ok(Status::Awake) => {}
                Ok(Status::Asleep) if self.bank.is_none() || self.on_charger(l) => {}
                Ok(Status::Asleep) | Err(_) if waking => return Ok(false),
                Ok(Status::Asleep) => anyhow::bail!("Mouse unavailable • wake or reconnect"),
                Ok(_) => anyhow::bail!("Receiver pairings changed. Check the receiver again."),
                Err(e) => return Err(e),
            }
        }
        match self.same_bank(l) {
            Err(_) if waking => return Ok(false),
            same => ensure!(same?, "Lighting slot changed"),
        }
        self.connection(l)?;
        Ok(true)
    }
}

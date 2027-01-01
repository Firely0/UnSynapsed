//! A focused mouse override and its restoration belong to the reviewed
//! physical connection. The worker's cached inventory can lag the receiver.
use super::*;

/// Only the persistent identity and optional (child, slot, count) enter
/// saved approval. A queued or running session also checks the USB arrival.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSource {
    pub arrival: Unit,
    pub child: Option<(u16, usize, u8)>,
}

impl InputSource {
    fn route_matches(self, pid: u16, routes: &Routes) -> bool {
        let (master, child) = match routes.get(&pid) {
            Some(&receiver) => (receiver, Some(pid)),
            None => (
                pid,
                crate::model::ROUTES
                    .iter()
                    .find(|r| r.id == pid)
                    .and_then(|r| r.paired()),
            ),
        };
        !self.arrival.bluetooth
            && self.arrival.pid == master
            && self.child.map(|(id, _, _)| id) == child
    }

    fn matches_slots(self, slots: &Inventory) -> bool {
        self.arrival.pid == slots.receiver
            && self
                .child
                .is_some_and(|(id, slot, count)| slots.awake_slot(id) == Some((slot, count)))
    }

    pub fn current(self, pid: u16, routes: &Routes, slots: &BTreeMap<u16, Inventory>) -> bool {
        self.route_matches(pid, routes)
            && (self.child.is_none()
                || slots
                    .get(&self.arrival.pid)
                    .is_some_and(|s| self.matches_slots(s)))
    }

    pub(crate) fn open(self, pid: u16, routes: &Routes) -> Result<Link> {
        ensure!(
            units::selected() == Some(self.arrival) && self.route_matches(pid, routes),
            "The selected device changed. Refresh the device list."
        );
        if self.child.is_some() {
            return self.attach(open_controls(self.arrival.pid)?, pid);
        }
        if crate::model::ROUTES.iter().any(|r| r.id == pid) {
            dedicated(pid, routes)
        } else {
            controls(pid, routes)
        }
    }

    pub(super) fn attach(self, mut receiver: Link, pid: u16) -> Result<Link> {
        // Turret has permanent positions. Its per-child probe runs on open
        // and before writes, without waking or querying the other endpoint.
        if let Some(children) = fixed_children(receiver.pid) {
            ensure!(
                self.arrival.pid == receiver.pid
                    && self.child.is_some_and(|(id, slot, count)| {
                        id == pid && count == 2 && children.get(slot) == Some(&pid)
                    }),
                "Wake the paired device and refresh."
            );
            return turret::attach(receiver, pid);
        }
        let slots = Inventory::read_for_scan(&mut receiver)?;
        ensure!(
            self.matches_slots(&slots),
            "Wake the paired device and refresh."
        );
        if pid == DOCK {
            // The dedicated Naga uses the dock as its logical editor ID.
            // Keep its native transport and accept its one-record inventory.
            return Ok(Link {
                pid,
                io: Box::new(ReviewedDock { receiver, slots }),
            });
        }
        Radio::from_inventory(receiver, pid, slots, true)
    }
}

struct ReviewedDock {
    receiver: Link,
    slots: Inventory,
}

impl Transport for ReviewedDock {
    fn send(&mut self, report: &[u8; 90]) -> Result<()> {
        self.send_observed(report, &std::cell::Cell::new(false))
    }

    fn send_observed(&mut self, report: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        self.send_guarded(report, written, None)
    }
    fn send_guarded(
        &mut self,
        report: &[u8; 90],
        written: &std::cell::Cell<bool>,
        check: Option<crate::link::WriteCheck<'_>>,
    ) -> Result<()> {
        if report[7] < 128 {
            let current = Inventory::read_for_scan(&mut self.receiver)?;
            ensure!(
                self.slots.same_awake_child(&current, DONGLE),
                "Paired device changed or went to sleep. Refresh the receiver."
            );
            crate::catalog::scenes::require_transport_management(DOCK)?;
        }
        self.receiver.io.send_guarded(report, written, check)
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        self.receiver.io.recv()
    }
}

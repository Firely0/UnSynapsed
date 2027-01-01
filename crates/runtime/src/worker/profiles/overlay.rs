//! A linked slot can replace a live local selection even if its numeric
//! bank stays put. Keep the verified previous values in memory only.
use super::{Session, Slot, Switch};
use crate::{
    catalog::{buttons::live, units::Unit},
    pairing::Inventory,
};
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

// A prepared return cannot be replayed, but the editor can still cancel
// it while the worker verifies the original slot.
const AVAILABLE: u8 = 0;
const PREPARED: u8 = 1;
const REVOKED: u8 = 2;

#[derive(Clone)]
enum Stage {
    Capture(Box<live::Plan>),
    Waiting(Box<live::Suspended>, Slot),
    Restored(Box<live::Plan>),
}

#[derive(Clone)]
pub struct Overlay {
    unit: Unit,
    child: Option<(usize, u8)>,
    revision: [u8; 32],
    stage: Stage,
    state: Arc<AtomicU8>,
}

impl std::fmt::Debug for Overlay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overlay")
            .field("pid", &self.plan().pid)
            .finish_non_exhaustive()
    }
}

impl Overlay {
    fn slot(pid: u16, unit: Unit, inventory: Option<&Inventory>) -> Option<Option<(usize, u8)>> {
        if unit.bluetooth {
            return None;
        }
        if unit.pid == pid {
            return Some(None);
        }
        let directory = inventory.filter(|i| i.receiver == unit.pid)?;
        Some(Some(directory.awake_slot(pid)?))
    }
    pub fn capture(
        plan: live::Plan,
        unit: Unit,
        inventory: Option<&Inventory>,
        revision: [u8; 32],
    ) -> Option<Box<Self>> {
        let child = Self::slot(plan.pid, unit, inventory)?;
        Some(Box::new(Self {
            unit,
            child,
            revision,
            stage: Stage::Capture(Box::new(plan)),
            state: Arc::new(AtomicU8::new(AVAILABLE)),
        }))
    }
    pub fn plan(&self) -> &live::Plan {
        match &self.stage {
            Stage::Capture(p) | Stage::Restored(p) => p,
            Stage::Waiting(held, _) => held.plan(),
        }
    }
    pub fn restored(&self) -> bool {
        matches!(self.stage, Stage::Restored(_))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::worker) fn capturing(&self) -> bool {
        matches!(self.stage, Stage::Capture(_))
    }
    pub fn revoke(&self) {
        self.state.store(REVOKED, Ordering::Release);
    }
    pub fn retain_revision(&self, revision: Option<[u8; 32]>) {
        if revision != Some(self.revision) {
            self.revoke();
        }
    }
    pub fn matches(&self, unit: Unit, inventory: Option<&Inventory>, revision: [u8; 32]) -> bool {
        (self.restored() || self.state.load(Ordering::Acquire) == AVAILABLE)
            && self.same_device(unit, inventory)
            && self.revision == revision
    }
    fn same_device(&self, unit: Unit, inventory: Option<&Inventory>) -> bool {
        self.unit == unit && Self::slot(self.plan().pid, unit, inventory) == Some(self.child)
    }
    // Returns true only for a restore. A missing permission or a newer
    // activation must stop the switch before it can release any controls.
    pub(super) fn prepare(
        &mut self,
        worker: &Session,
        ticket: &Switch,
        previous: &Slot,
    ) -> Result<bool> {
        let pid = ticket.pid;
        ensure!(
            !ticket.mouse
                && !ticket.resume_only
                && ticket.rule.is_none()
                && pid == self.plan().pid
                && worker.arrival(pid).is_some_and(|unit| {
                    self.same_device(unit, worker.receiver_slots.get(&unit.pid))
                }),
            "The selected device changed. Refresh the device list."
        );
        ensure!(
            self.state.load(Ordering::Acquire) == AVAILABLE,
            "The active local profile changed"
        );
        let local = worker.extra.local.get(&pid);
        match &self.stage {
            Stage::Capture(plan) => {
                let applied = local.context("The active local profile changed")?;
                let held = applied.suspend(plan.as_ref().clone(), &worker.radios, previous)?;
                self.stage = Stage::Waiting(Box::new(held), previous.clone());
                Ok(false)
            }
            Stage::Waiting(_, original) => {
                ensure!(
                    ticket.from.as_ref() == Some(previous)
                        && &ticket.target == original
                        && local.is_none()
                        && self
                            .state
                            .compare_exchange(
                                AVAILABLE,
                                PREPARED,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok(),
                    "The active local profile changed"
                );
                Ok(true)
            }
            Stage::Restored(_) => anyhow::bail!("The active local profile changed"),
        }
    }
    pub(super) fn restore(&mut self, worker: &mut Session, selected: &Slot) -> Result<()> {
        let Stage::Waiting(held, original) = &self.stage else {
            anyhow::bail!("The active local profile changed")
        };
        ensure!(selected == original, "The active mouse profile changed");
        let applied = held.resume_while(&worker.radios, selected, || {
            ensure!(
                self.state.load(Ordering::Acquire) == PREPARED,
                "The active local profile changed"
            );
            Ok(())
        })?;
        let plan = held.plan().clone();
        worker.extra.local.insert(plan.pid, applied);
        self.stage = Stage::Restored(Box::new(plan));
        Ok(())
    }
}

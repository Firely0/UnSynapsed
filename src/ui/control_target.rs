//! Scope shared by deferred control edits and their visible save results.
//! A slot number, selected name or USB product ID alone can all be reused.
use super::{App, Slot};
use crate::{catalog::PRODUCTS, product::Profiles};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) pid: u16,
    pub(super) profile: String,
    pub(super) slot: Option<u8>,
    pub(super) identity: Option<Slot>,
    pub(super) unit: Option<crate::catalog::units::Unit>,
    pub(super) radio: Option<u16>,
    pub(super) limit: u16,
}

impl Target {
    pub(super) fn verified_unit(&self) -> bool {
        self.unit.is_some_and(|unit| {
            !unit.bluetooth
                && unit.pid == self.radio.unwrap_or(self.pid)
                && self
                    .radio
                    .is_none_or(|master| crate::pairing::carries(master, self.pid))
        })
    }

    pub(super) fn verified_slot(&self) -> bool {
        !crate::catalog::restore::multi_slot(self.pid)
            || self
                .identity
                .as_ref()
                .is_some_and(|key| Some(key.id) == self.slot)
    }
}

impl App {
    pub(super) fn control_target(&self, pid: u16) -> Target {
        let model = PRODUCTS[&pid].model;
        // Inspecting onboard memory can report slot one even on devices
        // whose normal control session has no bank selector.
        let banked = crate::catalog::restore::multi_slot(pid);
        Target {
            pid,
            profile: self
                .library
                .products
                .get(&model)
                .map(|p| p.selected.clone())
                .unwrap_or_else(|| Profiles::default().selected),
            slot: self.active_catalog_slot(pid).filter(|_| banked),
            identity: self
                .switching
                .identities
                .get(&pid)
                .filter(|_| banked)
                .cloned(),
            // Only the USB arrival submitted to the worker counts. A
            // selected workspace can survive a disconnect or a failed read.
            unit: self.hardware.arrival(pid),
            radio: self.hardware.radios.get(&pid).copied(),
            limit: self.hardware.rate_limit(pid),
        }
    }
}

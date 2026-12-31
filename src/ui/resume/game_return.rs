//! Only a previously activated and still approved local mouse bank may
//! follow a game back to the desktop. A profile loaded for editing grants
//! no authority, even when its display name matches.
use super::*;
use crate::worker::profiles::Overlay;

impl App {
    fn overlay_revision(&self, plan: &live::Plan, unit: Unit) -> Option<[u8; 32]> {
        let pid = plan.pid;
        let p = PRODUCTS.get(&pid)?;
        let name = plan.selection()?;
        let set = self.library.products.get(&p.model)?;
        let approved = self.active_profiles().get(&key(pid, unit))?;
        let now = self.manual_plan(p, name).ok()??;
        // The current hardware slot can differ while the game is active.
        // Compare the compiled controls separately from the worker's slot
        // identity. Keep all profile edits in the revision as well.
        if set.onboard.values().any(|n| n == name)
            || Choice::plan(plan).as_ref() != Some(approved)
            || Choice::plan(&now).as_ref() != Some(approved)
        {
            return None;
        }
        stamp(&(
            approved,
            set.entries.get(name)?,
            set.preferences.get(name),
            set.settings.get(name),
            set.stage_options.get(name),
            self.local_approvals().get(&pid),
        ))
    }

    // A queued return shares its cancellation token with the worker. An
    // edit can arrive after dispatch and before the slot is confirmed.
    pub(in crate::ui) fn recheck_game_returns(&self) {
        for held in self.games.pending_overlays() {
            let plan = held.plan();
            let revision = self
                .hardware
                .arrival(plan.pid)
                .and_then(|unit| self.overlay_revision(plan, unit));
            held.retain_revision(revision);
        }
    }

    pub(in crate::ui) fn game_overlay(&self, pid: u16) -> Option<Box<Overlay>> {
        if !self.live_catalog_profile(pid) || self.foreground_inputs(pid) {
            return None;
        }
        let p = PRODUCTS.get(&pid)?;
        let unit = self.hardware.arrival(pid)?;
        let name = self.switching.local.get(&pid)?;
        if self.live_button_owner(pid) != Some(name) || self.active_catalog_slot(pid).is_none() {
            return None;
        }
        let plan = self.manual_plan(p, name).ok()??;
        let revision = self.overlay_revision(&plan, unit)?;
        Overlay::capture(
            plan,
            unit,
            self.hardware.receiver_slots.get(&unit.pid),
            revision,
        )
    }

    pub(in crate::ui) fn current_overlay(&self, overlay: &Overlay, pid: u16) -> bool {
        let Some(unit) = self.hardware.arrival(pid) else {
            return false;
        };
        overlay.plan().pid == pid
            && self.load_error.is_none()
            && !self.hardware.inventory_failed()
            && self.hardware.connected.contains(&pid)
            && !self.foreground_inputs(pid)
            && !(self.product.opened(pid) && self.product.edit_locally)
            && self
                .overlay_revision(overlay.plan(), unit)
                .is_some_and(|revision| {
                    overlay.matches(unit, self.hardware.receiver_slots.get(&unit.pid), revision)
                })
    }
}

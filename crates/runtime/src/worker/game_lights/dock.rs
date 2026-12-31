//! The Mouse Dock V2 Pro has a single live Link zone. A docked Naga
//! editor already drives it through LiveEffects. All other eligible
//! arrangements borrow only the base and never open a child.
use super::*;
use crate::{catalog::units::Unit, device::DockGame, pairing::Inventory};

impl Session {
    pub(super) fn independent_dock(&self) -> Option<(Unit, Inventory)> {
        let slots = *self.receiver_slots.get(&DOCK)?;
        let unit = self.arrival(DOCK)?;
        if self.link.as_ref().is_some_and(|l| l.pid == DOCK)
            || self.live.game_owner(Target::Dock).is_some()
            || self.usb.iter().filter(|&&pid| pid == DOCK).count() != 1
            || self.radios.contains_key(&DOCK)
            || !slots.complete_dock()
            || self.reset_lighting.contains(&(DOCK, unit))
            || self.catalog_lighting_scope(DOCK, Some(unit)).is_err()
        {
            return None;
        }
        #[cfg(windows)]
        if slots
            .devices()
            .any(|d| self.require_app_lighting(d.pid).is_err())
        {
            return None;
        }
        Some((unit, slots))
    }

    pub(super) fn paint_base(
        &mut self,
        (unit, slots): (Unit, Inventory),
        paint: &Paint,
        begin: bool,
    ) -> Result<()> {
        let live = self.games.base.take();
        self.catalog_lighting_scope(DOCK, Some(unit))?.run(|| {
            scenes::with_device_target(DOCK, || {
                let player = if let Some(live) = live {
                    anyhow::ensure!(live.matches(unit, slots), "Lighting connection changed");
                    live
                } else {
                    anyhow::ensure!(begin, "Lighting connection changed");
                    DockGame::open(unit, slots)?
                };
                self.games.base = Some(player.frame(paint)?);
                Ok(())
            })
        })
    }

    pub(super) fn finish_base(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        if keep.contains(&Output::Dock) {
            return Ok(());
        }
        if let Some(live) = self.games.base.take() {
            let (unit, slots) = self
                .independent_dock()
                .context("Lighting connection changed")?;
            anyhow::ensure!(live.matches(unit, slots), "Lighting connection changed");
            self.catalog_lighting_scope(DOCK, Some(unit))?
                .run(|| scenes::with_device_target(DOCK, || live.finish()))?;
        }
        Ok(())
    }

    // Stored lighting edits and pairing commands bypass the general
    // lighting dispatcher. Validate their arrival and any pairing review
    // before giving up this claim.
    pub(in crate::worker) fn changes_game_base(&self, job: &Job) -> bool {
        self.games.base.is_some()
            && matches!(
                job,
                Job::DockLight(_, Some(_)) | Job::Pair(DOCK, _) | Job::Unpair(DOCK, _)
            )
    }
}

#[cfg(test)]
mod tests;

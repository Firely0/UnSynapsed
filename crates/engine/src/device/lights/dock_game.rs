//! A game may borrow the Mouse Dock V2 Pro base when no dedicated dock
//! editor owns its handle. The radio slots identify the route, never a
//! mouse profile to save or a sleeping child to wake. Reuse the dedicated
//! 0F/82 reader and the volatile 0F/02 selector for the single base zone.
//! The eight drawing positions alone do not establish eight frame writes.
use super::*;
use crate::{
    catalog::{
        scenes,
        units::{self, Unit},
    },
    chroma::{Kind, Paint},
    pairing::Inventory,
};
use std::time::Instant;

const CHANGED: &str = "Lighting connection changed";
const EXTERNAL: &str = "Another controller changed the lighting";

pub struct DockGame {
    unit: Unit,
    link: Link,
    saved: DockLight,
    original: Light,
    current: Light,
    raw: u8,
    owner: u64,
    checked: Option<Instant>,
}

fn allowed(unit: Unit) -> Result<()> {
    ensure!(
        unit.pid == DOCK
            && !unit.bluetooth
            && units::selected() == Some(unit)
            && scenes::same_arrival(DOCK, Some(unit)),
        CHANGED
    );
    scenes::require_device_management(DOCK)
}

fn read(link: &mut Link, unit: Unit, expected: Inventory) -> Result<(DockLight, Light, u8)> {
    allowed(unit)?;
    ensure!(
        link.pid == DOCK && link.io.paired_receiver().is_none(),
        CHANGED
    );
    let slots = Inventory::read(link)?;
    ensure!(
        slots.complete_dock() && slots.same_pairing(&expected),
        DockLight::PAIRING
    );
    // The stored selector can echo 0 on this controller. Validate its own
    // brightness and all meaningful effect bytes, as in the stored editor.
    let saved = DockLight::stored(link, slots)?;
    let (live, raw) = link.read_light_raw(DOCK_ZONE, 0)?;
    ensure!(Inventory::read(link)? == slots, DockLight::PAIRING);
    allowed(unit)?;
    Ok((saved, live, raw))
}

impl DockGame {
    /// Called inside the exact physical dock's scope. The base driver
    /// emulates device mode locally, so no mode SET or mouse command belongs
    /// here. Only a losslessly restorable, lit native effect is eligible.
    pub fn open(unit: Unit, slots: Inventory) -> Result<Self> {
        allowed(unit)?;
        ensure!(slots.complete_dock(), DockLight::PAIRING);
        #[cfg(any(test, feature = "test-support"))]
        let mut link =
            crate::simulation::next_control_link(DOCK).context("Use a simulated dock transport")?;
        #[cfg(not(any(test, feature = "test-support")))]
        let mut link = Link::connect(DOCK)?;
        let (saved, original, raw) = read(&mut link, unit, slots)?;
        ensure!(
            matches!(original.effect, 1..=4 | 6)
                && original.brightness() != 0
                && (original.effect != 1 || original.rgb != [0; 3]),
            "Cannot preserve the current lighting"
        );
        Ok(Self {
            unit,
            link,
            saved,
            original,
            current: original,
            raw,
            owner: 0,
            checked: None,
        })
    }

    pub fn owner(&self) -> u64 {
        self.owner
    }

    pub fn matches(&self, unit: Unit, slots: Inventory) -> bool {
        self.unit == unit && self.saved.inventory.same_pairing(&slots)
    }

    fn verify(&mut self, expected: Light) -> Result<()> {
        let (saved, live, raw) = read(&mut self.link, self.unit, self.saved.inventory)?;
        ensure!(
            self.saved.brightness == saved.brightness
                && self.saved.effect == saved.effect
                && self.raw == raw
                && expected.matches_device(&live),
            EXTERNAL
        );
        Ok(())
    }

    fn transition(&mut self, next: Light) -> Result<()> {
        self.verify(self.current)?;
        if !next.matches_effect(&self.current) {
            let data = effect_data(0, DOCK_ZONE, next);
            allowed(self.unit)?;
            // A missing ACK can follow a successful write. Require complete
            // readback, never repeat the SET or undo an ambiguous result.
            let ack = cmd::EFFECT.write_on(&mut self.link, BASE, data.len() as u8, &data);
            if let Err(e) = self.verify(next) {
                ack?;
                return Err(e);
            }
            self.current = next;
        }
        self.checked = Some(Instant::now());
        Ok(())
    }

    /// A failed check consumes the receipt. No later frame, including a
    /// rollback, can be sent through a player which lost its ownership.
    pub fn frame(mut self, paint: &Paint) -> Result<Self> {
        ensure!(paint.owner != 0 && paint.frame.kind == Kind::Link, CHANGED);
        let color = paint.frame.zone(DOCK_ZONE, 0, 1);
        self.advance(paint.owner, color)?;
        Ok(self)
    }

    fn advance(&mut self, owner: u64, color: [u8; 3]) -> Result<()> {
        allowed(self.unit)?;
        let next = Light {
            effect: 1,
            rgb: color,
            level: self.original.level,
            ..Default::default()
        };
        let interval = if self.current.matches_effect(&next) {
            Duration::from_secs(2)
        } else {
            Duration::from_millis(200)
        };
        if self.owner != owner || self.checked.is_none_or(|t| t.elapsed() >= interval) {
            self.transition(next)?;
            self.owner = owner;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.transition(self.original)
    }
}

#[cfg(test)]
mod tests;

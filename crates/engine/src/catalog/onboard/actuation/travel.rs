//! Authorize a temporary analogue report stream against the actual
//! profile and keymap. No assignments, points or slots are written.
use super::*;
use crate::{game_keys::depth, model::Slot};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection([u8; 32]);
impl Selection {
    pub fn include(&mut self, id: u8) {
        self.0[usize::from(id) / 8] |= 1 << (id % 8);
    }
    pub fn selected(&self, id: u8) -> bool {
        self.0[usize::from(id) / 8] & (1 << (id % 8)) != 0
    }
}
pub struct Source {
    slot: Option<Slot>,
    map: Option<keymap::Address>,
}
impl Source {
    pub fn read(l: &mut Link, requested: Selection) -> Result<Self> {
        let p = PRODUCTS.get(&l.pid).context("Unknown keyboard")?;
        ensure!(depth::live(p), "Connect an analogue keyboard over USB");
        if p.pid == 0x244 {
            // The keypad has fixed outputs and no writable slots. Validate
            // each selected USB usage against the published keypad positions.
            let mut fixed = Selection::default();
            for b in &p.layout().buttons {
                if let Some(i) = depth::sensor(p, b)
                    && requested.selected(i)
                {
                    let (_, usage, _) =
                        crate::catalog::onboard::keypad::switches(p.pid)[usize::from(i - 1)];
                    ensure!(depth::original(p, b)? == usage, "Unexpected keypad usage");
                    fixed.include(i);
                }
            }
            ensure!(
                fixed == requested && fixed != Selection::default(),
                "Unknown keypad switch"
            );
            return Ok(Self {
                slot: None,
                map: None,
            });
        }
        let id = active(l)?;
        let (slot, driver) = active_key(l, id)?;
        ensure!(
            !driver,
            "Exit other device software and return to onboard mode first"
        );
        let map = keymap::Address::read(l, id)?;
        let mut matched = Selection::default();
        keymap::with_target(l, map, false, |l| {
            for b in &p.layout().buttons {
                if let Some(scan) = address(p, b)
                    && requested.selected(scan)
                    && !matched.selected(scan)
                {
                    let output = depth::original(p, b)?;
                    buttons::verify_key(l, slot.id, scan, output)?;
                    matched.include(scan);
                }
            }
            Ok(())
        })?;
        ensure!(
            matched == requested && matched != Selection::default(),
            "Unknown analogue input"
        );
        let source = Self {
            slot: Some(slot),
            map,
        };
        source.check(l, false)?;
        Ok(source)
    }
    pub fn check(&self, l: &mut Link, driver: bool) -> Result<()> {
        let Some(slot) = &self.slot else {
            ensure!(l.pid == 0x244 && driver, "The active keypad changed");
            return Ok(());
        };
        ensure!(
            active_key(l, slot.id)? == (slot.clone(), driver),
            "The keyboard changed its profile or input mode"
        );
        keymap::check(l, self.map)
    }
}

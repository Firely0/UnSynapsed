//! Kraken V3 Pro. Temporary display darkness uses an all-black custom
//! frame on the verified child. Leave the headset's brightness alone.
use super::*;
use crate::catalog::scenes;

pub(in crate::catalog) struct Dimmer(Claim);

fn with_port<T>(unit: Unit, action: impl FnOnce(&mut std::fs::File) -> Result<T>) -> Result<T> {
    ensure!(
        !crate::TEST_SUPPORT
            && known(unit.pid)
            && !unit.bluetooth
            && units::selected() == Some(unit)
            && scenes::same_arrival(unit.pid, Some(unit)),
        "The headset changed"
    );
    scenes::require_device_management(unit.pid)?;
    serial::with(unit.pid, action)
}

impl Dimmer {
    const DARK: Effect = Effect::Frame([0; 3], [0; 3]);

    pub(in crate::catalog) fn start(unit: Unit) -> Result<Self> {
        with_port(unit, |port| Self::inspect(port, unit))
    }

    pub(super) fn inspect(port: &mut (impl Read + Write), unit: Unit) -> Result<Self> {
        ensure!(
            known(unit.pid) && !unit.bluetooth,
            "Unexpected headset lighting target"
        );
        // Owner zero can never belong to a game. Do not acquire a frame.
        Ok(Self(Claim::inspect(&mut Board(port), unit, 0, None)?))
    }

    pub(in crate::catalog) fn overlay(&self, editor: &mut Editor, rows: &mut Readings) {
        self.0.overlay(editor, rows);
    }

    pub(in crate::catalog) fn apply(&mut self, dark: bool) -> Result<()> {
        if (self.0.last == Self::DARK) != dark {
            with_port(self.0.unit, |port| self.change(port, dark))?;
        }
        Ok(())
    }

    pub(super) fn change(&mut self, port: &mut (impl Read + Write), dark: bool) -> Result<()> {
        let claim = &mut self.0;
        if dark {
            ensure!(claim.last == claim.saved, "The headset changed");
            *claim = Claim::show(port, claim.unit, 0, Some(claim), Self::DARK)?;
        } else {
            ensure!(claim.last == Self::DARK, "The headset changed");
            claim.restore(&mut Board(port))?;
            claim.last = claim.saved;
        }
        Ok(())
    }
}

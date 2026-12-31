//! Kraken V3 Pro only. Synapse's setChromaFrameLightingEngine uses
//! setChromaEffect(8, [left RGB, right RGB]) on the attached NXP child.
//! Its setter sends extension 8C and its getter decodes 8D at bytes 14..23.
//! <https://apps.razer.com/synapse/products/1325/mw/AudioNXPDevice.251982d47b333d499bbf.js>
use super::*;
use crate::{
    catalog::{
        Session as Editor, SpecialSession,
        units::{self, Scope, Unit},
    },
    chroma::{Kind, Paint},
    studio::Output,
};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const OUTPUT: Output = Output::Product(0x52d);
mod dimming;
pub(in crate::catalog) use dimming::Dimmer;

#[derive(Default)]
pub struct GameLights(Option<Claim>);

struct Claim {
    unit: Unit,
    owner: u64,
    serial: Vec<u8>,
    level: u8,
    saved: Effect,
    last: Effect,
    checked: Instant,
}

impl Claim {
    fn inspect(
        board: &mut Board<'_, impl Read + Write>,
        unit: Unit,
        owner: u64,
        previous: Option<&Self>,
    ) -> Result<Self> {
        ensure!(
            crate::catalog::scenes::same_arrival(unit.pid, Some(unit)),
            "The headset changed"
        );
        let serial = board.identify()?;
        if let Some(old) = previous {
            ensure!(
                old.unit == unit && old.serial == serial,
                "The headset changed"
            );
        }
        let State::Level(level) = board.read(Query::Level)? else {
            bail!("No headset brightness reading")
        };
        let last = board.lighting()?;
        let saved = if let Some(old) = previous {
            ensure!(
                old.last == last && old.level == level,
                "Another controller changed the headset lighting"
            );
            old.saved
        } else {
            ensure!(
                level != 0 && last != Effect::Off,
                "Headset lighting is disabled"
            );
            ensure!(
                !matches!(last, Effect::Frame(..)),
                "Stop the other headset lighting controller first"
            );
            ensure!(
                !matches!(last, Effect::Meter(n) if n != 1),
                "Cannot restore the current audio meter interval"
            );
            last
        };
        Ok(Self {
            unit,
            owner,
            serial,
            level,
            saved,
            last,
            checked: Instant::now(),
        })
    }

    fn show(
        port: &mut (impl Read + Write),
        unit: Unit,
        owner: u64,
        previous: Option<&Self>,
        next: Effect,
    ) -> Result<Self> {
        let mut board = Board(port);
        let mut claim = Self::inspect(&mut board, unit, owner, previous)?;
        let last = claim.last;
        if last != next {
            ensure!(
                crate::catalog::scenes::same_arrival(unit.pid, Some(unit)),
                "The headset changed"
            );
            let sent = board.write(Query::Color, State::Color(next));
            let actual = board
                .lighting()
                .context("Could not verify the game colors. Check headset lighting.")?;
            if actual != next {
                // A rejected update can leave our previous frame active.
                // Restore only a positively reidentified and unchanged one.
                if actual == last && last != claim.saved {
                    claim.restore(&mut board)?;
                }
                sent?;
                bail!("The headset did not confirm the game colors")
            }
            claim.last = next;
        }
        Ok(claim)
    }

    fn restore(&self, board: &mut Board<'_, impl Read + Write>) -> Result<()> {
        ensure!(
            crate::catalog::scenes::same_arrival(self.unit.pid, Some(self.unit))
                && board.identify()? == self.serial
                && board.read(Query::Level)? == State::Level(self.level)
                && board.lighting()? == self.last
                && crate::catalog::scenes::same_arrival(self.unit.pid, Some(self.unit)),
            "Headset or lighting changed. The current effect was left alone."
        );
        let sent = board.write(Query::Color, State::Color(self.saved));
        if board.lighting()? != self.saved {
            sent?;
            bail!("Check the headset lighting. The previous effect was not confirmed.")
        }
        Ok(())
    }
}

impl GameLights {
    pub fn game(&mut self, pid: u16, paint: &Paint, begin: bool) -> Result<()> {
        let unit = units::selected()
            .filter(|u| u.pid == pid && !u.bluetooth)
            .context("Unexpected headset lighting target")?;
        self.update(unit, paint, begin, |previous, effect| {
            // serial::with requires exactly one matching Razer USB parent
            // and one serial interface in the worker's current unit scope.
            serial::with(pid, |port| {
                Claim::show(port, unit, paint.owner, previous, effect)
            })
        })
    }

    fn update(
        &mut self,
        unit: Unit,
        paint: &Paint,
        begin: bool,
        send: impl FnOnce(Option<&Claim>, Effect) -> Result<Claim>,
    ) -> Result<()> {
        ensure!(
            known(unit.pid) && paint.owner != 0 && paint.frame.kind == Kind::Headset,
            "Unexpected headset lighting target"
        );
        let next = Effect::Frame(paint.frame.zone(17, 0, 2), paint.frame.zone(16, 1, 2));
        if let Some(old) = &self.0 {
            ensure!(
                old.unit == unit && (begin || old.owner == paint.owner),
                "The headset lighting session changed"
            );
            if !begin && old.last == next && old.checked.elapsed() < Duration::from_secs(1) {
                return Ok(());
            }
        } else if !begin {
            // The same game cannot reacquire an interrupted endpoint.
            return Ok(());
        }
        let prior = self.0.take();
        self.0 = Some(send(prior.as_ref(), next)?);
        Ok(())
    }

    pub fn end_games(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        self.finish(keep, |c| {
            serial::with(c.unit.pid, |port| c.restore(&mut Board(port)))
        })
    }
    fn finish(
        &mut self,
        keep: &BTreeSet<Output>,
        release: impl FnOnce(Claim) -> Result<()>,
    ) -> Result<()> {
        if !keep.contains(&OUTPUT)
            && let Some(c) = self.0.take()
        {
            // The serial port is reopened on stop. The same headset can
            // have reconnected since its last frame, even at the same port.
            Scope::Device(c.unit).run(|| release(c))?;
        }
        Ok(())
    }
    pub fn retain(&mut self, pids: &[u16]) {
        if let Some(c) = &self.0
            && !pids.iter().copied().filter(|p| known(*p)).eq([c.unit.pid])
        {
            self.relinquish();
        }
    }
    pub fn relinquish(&mut self) {
        self.0 = None;
    }

    pub fn overlay(&self, pid: u16, editor: &mut Editor, rows: &mut Readings) {
        let Some(claim) = self.0.as_ref().filter(|c| c.unit.pid == pid) else {
            return;
        };
        claim.overlay(editor, rows);
    }
}

impl Claim {
    fn overlay(&self, editor: &mut Editor, rows: &mut Readings) {
        let pid = self.unit.pid;
        if !crate::catalog::scenes::same_arrival(pid, Some(self.unit)) {
            return;
        }
        let Editor(None, Some(SpecialSession::Nxp(session)), None, None) = editor else {
            return;
        };
        let Some(h) = session.headset.as_mut() else {
            return;
        };
        if session.pid != pid
            || h.serial != self.serial
            || !h.values.contains(&(Query::Level, State::Level(self.level)))
        {
            return;
        }
        // Substitute only the exact frame currently held. Leave all other
        // measurements, errors and the onboard slot untouched.
        if let Some((_, state)) = h.values.iter_mut().find(|(q, _)| *q == Query::Color)
            && *state == State::Color(self.last)
            && let Some((_, Ok(v))) = rows.iter_mut().find(|(c, _)| *c == Control::NxpLight)
            && *v == Value::NxpLight(self.last)
        {
            *state = State::Color(self.saved);
            *v = Value::NxpLight(self.saved);
        }
    }
}

#[cfg(test)]
mod tests;

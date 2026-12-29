//! Kraken 7.1 Chroma, V2, Ultimate and Kitty V2. The existing direct
//! interface-3 editor uses output 04 destinations 00 and 40 (read/write
//! RAM). EEPROM is a different destination. RGB and mode are re-read
//! twice at every step because input 05 carries no transaction ID.
//! <https://github.com/openrazer/openrazer/blob/master/driver/razerkraken_driver.h#L55-L111>
//! <https://github.com/openrazer/openrazer/blob/master/driver/razerkraken_driver.c#L696-L722>
use super::*;
use crate::{
    catalog::{
        Readings, Session as Editor, SpecialSession, scenes,
        units::{self, Unit},
    },
    chroma::{Kind, Paint},
    studio::Output,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

mod task;
#[cfg(test)]
mod tests;
mod transfer;
use task::Task;
pub(super) use task::check_idle;
pub(super) use transfer::open_selected;
use transfer::{Receipt, Target};

// A changed frame needs 12 register reads and two separate SETs. Dispatch
// on demand and never backfill a skipped color when the game runs faster.
const INTERVAL: Duration = Duration::from_secs(1);
const FRAME_LIMIT: Duration = Duration::from_millis(950);
const STOP_LIMIT: Duration = Duration::from_millis(1500);
const CHANGED: &str = "The headset changed";
const TARGET: &str = "Unexpected headset lighting target";

pub fn game_candidate(pid: u16) -> bool {
    matches!(pid, 0x0504 | 0x0510 | 0x0527 | 0x0560)
}

// These headsets have just one shared LED color. A game may address
// either ear or any of the five SDK cells. Keep one-sided cues visible.
fn color(paint: &Paint) -> [u8; 3] {
    let mut sum = [0u16; 3];
    let mut lit = 0;
    for i in 0..5 {
        let rgb = paint.frame.zone(0, i, 5);
        if rgb != [0; 3] {
            for (n, v) in sum.iter_mut().zip(rgb) {
                *n += u16::from(v);
            }
            lit += 1;
        }
    }
    sum.map(|v| (v / lit.max(1)) as u8)
}

struct Player {
    unit: Unit,
    owner: u64,
    receipt: Option<Receipt>,
    pending: Option<Task>,
    next: Instant,
}

impl Player {
    fn collect(&mut self, until: Option<Instant>) -> Result<()> {
        if let Some(pending) = self.pending.as_mut()
            && let Some(receipt) = pending.result(until)?
        {
            self.pending = None;
            self.receipt = receipt;
            self.next = Instant::now() + INTERVAL;
        }
        Ok(())
    }

    fn restore(&mut self, deadline: Instant) -> Result<()> {
        self.collect(Some(deadline))?;
        if let Some(receipt) = self.receipt
            && receipt.changed()
        {
            self.pending = Some(Task::start(
                self.unit,
                deadline,
                Some(receipt),
                Target::Restore,
            )?);
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct GameLights(BTreeMap<u16, Player>);

impl GameLights {
    pub fn game(
        &mut self,
        pid: u16,
        paint: &Paint,
        begin: bool,
        editor: &mut Editor,
    ) -> Result<()> {
        let old = self.0.remove(&pid);
        let unit = units::selected().context(TARGET)?;
        ensure!(
            game_candidate(pid)
                && !unit.bluetooth
                && unit.pid == pid
                && paint.owner != 0
                && paint.frame.kind == Kind::Headset
                && scenes::same_arrival(pid, Some(unit)),
            TARGET
        );
        scenes::require_device_management(pid)?;
        let now = Instant::now();
        let mut player = if let Some(old) = old {
            ensure!(
                old.unit == unit && (begin || old.owner == paint.owner),
                CHANGED
            );
            if old.owner != paint.owner
                && let Some(task) = &old.pending
            {
                task.cancel();
            }
            old
        } else if begin {
            Player {
                unit,
                owner: paint.owner,
                receipt: None,
                pending: None,
                next: now,
            }
        } else {
            // A failed or revoked lease cannot revive on the next tick.
            return Ok(());
        };
        player.owner = paint.owner;
        player.collect(None)?;
        if player.pending.is_none() && now >= player.next {
            if let Some(SpecialSession::Kraken(s)) = &mut editor.1
                && s.pid == pid
                && s.unit == Some(unit)
            {
                s.io = None;
            }
            player.pending = Some(Task::start(
                unit,
                now + FRAME_LIMIT,
                player.receipt,
                Target::Color(color(paint)),
            )?);
        }
        self.0.insert(pid, player);
        Ok(())
    }

    /// Only an explicit editor read waits for the current operation.
    pub fn settle(&mut self, pid: u16) -> Result<()> {
        if let Some(player) = self.0.get_mut(&pid) {
            player.collect(Some(Instant::now() + FRAME_LIMIT))?;
        }
        Ok(())
    }

    pub fn overlay(&self, pid: u16, editor: &mut Editor, rows: &mut Readings) {
        let Some(player) = self.0.get(&pid) else {
            return;
        };
        let Some(SpecialSession::Kraken(session)) = &mut editor.1 else {
            return;
        };
        if session.pid != pid
            || session.unit != Some(player.unit)
            || !scenes::same_arrival(pid, session.unit)
        {
            return;
        }
        // Never let a held editor receive another handle's queued input.
        session.io = None;
        if let Some(receipt) = player.receipt {
            receipt.overlay(session, rows);
        }
    }

    pub fn retain(&mut self, ids: &[u16]) {
        self.0.retain(|&pid, p| {
            ids.contains(&pid)
                && scenes::same_arrival(pid, Some(p.unit))
                && scenes::device_lighting_allowed(p.unit)
        });
    }

    pub fn relinquish(&mut self) {
        self.0.clear();
    }

    pub fn end_games(&mut self, keep: &BTreeSet<Output>) -> Result<()> {
        let mut ending = self
            .0
            .extract_if(.., |&pid, _| !keep.contains(&Output::Product(pid)))
            .map(|(_, p)| p)
            .collect::<Vec<_>>();
        let limit = Instant::now() + STOP_LIMIT;
        let deadline = scenes::recovery_deadline().map_or(limit, |d| limit.min(d));
        // Stop all queued game writes first. If an RGB edit already reached
        // the device, its own task still verifies it before handing it back.
        for player in &ending {
            if let Some(task) = &player.pending {
                task.cancel();
            }
        }
        let mut failure = None;
        // Each independent USB endpoint restores under one shared deadline.
        for player in &mut ending {
            if let Err(e) = player.restore(deadline) {
                player.pending = None;
                failure = Some(e);
            }
        }
        for player in &mut ending {
            if let Err(e) = player.collect(Some(deadline)) {
                failure = Some(e);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

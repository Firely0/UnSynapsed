//! The SDK can name a local cue but cannot choose a unit, gain, duration
//! or raw report. Every pulse uses the existing, self-ending zone test.
#[cfg(test)]
mod tests;
use super::{GAP, PRODUCTS, Playback, Player, Request, SAMPLE, Value, accessory};
use crate::{
    catalog::units::{self, Scope, Unit},
    chroma::{
        Feed,
        haptics::{Activity, Connection, Library, MAX_PULSES, Pulse, Work},
    },
};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

const RATE_WINDOW: Duration = Duration::from_secs(10);

impl Playback {
    pub fn game_active(&self) -> bool {
        self.game && self.active()
    }

    pub fn game_request(
        &mut self,
        feed: &Feed,
        library: &Library,
        registrations: BTreeSet<u64>,
        allow_unknown_focus: bool,
    ) -> Result<Request> {
        ensure!(
            !self.active() && self.ready(),
            "Wait a moment before testing again."
        );
        let permit = Arc::new(());
        let weak = Arc::downgrade(&permit);
        let connection = feed.enroll(library, registrations, allow_unknown_focus, weak.clone())?;
        let request = Request {
            pid: library.unit().pid,
            zone: None,
            game: Some(connection),
            permit: weak,
            created: Instant::now(),
        };
        self.permit = Some(permit);
        self.test = None;
        self.game = true;
        Ok(request)
    }
}

pub(super) struct Game {
    connection: Connection,
    pub(super) next: Instant,
}

impl Game {
    pub(super) fn new(connection: Connection) -> Self {
        Self {
            connection,
            next: Instant::now(),
        }
    }
}

impl Player {
    pub fn playing_game(&self) -> bool {
        self.game.is_some()
    }

    pub fn release_game(&mut self, pid: u16) {
        if self
            .game
            .as_ref()
            .is_some_and(|g| g.connection.unit.pid == pid)
        {
            self.game = None;
        }
    }

    pub(super) fn tick_game(
        &mut self,
        usb: &[u16],
        arrivals: &BTreeMap<u16, Unit>,
        pairing: bool,
    ) -> Result<()> {
        self.step(usb, arrivals, pairing, units::unique_usb)
    }

    fn step(
        &mut self,
        usb: &[u16],
        arrivals: &BTreeMap<u16, Unit>,
        pairing: bool,
        identify: impl Fn(u16) -> Result<Unit>,
    ) -> Result<()> {
        let Some(mut game) = self.game.take() else {
            return Ok(());
        };
        let unit = game.connection.unit;
        ensure!(!pairing, "Receiver pairing started.");
        ensure!(
            usb.contains(&unit.pid)
                && arrivals.get(&unit.pid) == Some(&unit)
                && units::accepts(unit.pid, || Some(unit)),
            "Haptic device disconnected."
        );
        let now = Instant::now();
        if now >= game.next {
            game.next = now + SAMPLE;
            match game.connection.next(now) {
                Work::Closed => return Ok(()),
                Work::Waiting => {}
                Work::Pulse(step) => Scope::Device(unit)
                    .run(|| self.send_step(&game.connection, step, now, identify))?,
            }
        }
        self.game = Some(game);
        Ok(())
    }

    fn send_step(
        &mut self,
        connection: &Connection,
        step: Pulse,
        now: Instant,
        identify: impl Fn(u16) -> Result<Unit>,
    ) -> Result<()> {
        // Rate limits survive a game switch, stop and re-enrollment.
        self.recent
            .retain(|t| now.saturating_duration_since(*t) < RATE_WINDOW);
        if self.recent.len() >= MAX_PULSES
            || self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < GAP)
        {
            connection.commit(step, Activity::TooFast, now);
            return Ok(());
        }
        let unit = connection.unit;
        let pid = unit.pid;
        ensure!(identify(pid)? == unit, "Haptic device disconnected.");
        // Even rejected steps consume a slot. A muted region or a stale
        // caller must not turn repeated event names into rapid USB reads.
        self.last = Some(now);
        self.recent.push_back(now);
        let mut link = PRODUCTS[&pid].open_controls()?;
        let Value::Haptics { enabled, level } = accessory::read(&mut link)? else {
            anyhow::bail!("Invalid haptic reply");
        };
        ensure!(
            enabled && level != 0,
            "Haptic intensity is off. Enable it on the device first."
        );
        let region = step.zone.read(&mut link)?;
        let result = if region == 0 {
            Activity::Muted
        } else if level > step.max_level || region > step.max_region {
            Activity::AboveLimit
        } else {
            Activity::Sent
        };
        ensure!(identify(pid)? == unit, "Haptic device disconnected.");
        let when = Instant::now();
        if connection.commit(step, result, when) {
            self.last = Some(when);
            *self.recent.back_mut().unwrap() = when;
            link.freyja_pulse(step.zone)?;
        }
        Ok(())
    }
}

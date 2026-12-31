//! The SDK can name a local cue but cannot choose a unit, gain, duration
//! or raw report. Every pulse uses the existing, self-ending zone test.
#[cfg(test)]
mod tests;
use super::{
    Action, GAP, Owner, PRODUCTS, Playback, Player, Purpose, Request, SAMPLE, Value, accessory,
    ownership::Desktop,
};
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
        self.authorize(library.unit().pid, Purpose::Game, |weak| {
            feed.enroll(library, registrations, allow_unknown_focus, weak)
                .map(Action::Game)
        })
    }
}

pub(super) struct Game {
    connection: Connection,
    desktop: Desktop,
    pub(super) owner: Arc<Owner>,
    pub(super) next: Instant,
}

impl Game {
    pub(super) fn new(connection: Connection, owner: Arc<Owner>) -> Result<Self> {
        let desktop = Desktop::open()?;
        ensure!(owner.valid(), "Haptic request cancelled.");
        Ok(Self {
            connection,
            desktop,
            owner,
            next: Instant::now(),
        })
    }
}

impl Player {
    pub fn playing_game(&self) -> bool {
        self.game.is_some()
    }

    pub fn release_grant(&mut self, pid: u16) {
        if self
            .game
            .as_ref()
            .is_some_and(|g| g.connection.unit.pid == pid)
        {
            self.game = None;
        }
        if self
            .impact
            .as_ref()
            .is_some_and(|m| m.target.unit.pid == pid)
        {
            self.impact = None;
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
        if !game.owner.valid() {
            return Ok(());
        }
        let unit = game.connection.unit;
        ensure!(!pairing, "Receiver pairing started.");
        ensure!(
            usb.iter().filter(|&&pid| pid == unit.pid).count() == 1
                && arrivals.get(&unit.pid) == Some(&unit)
                && units::accepts(unit.pid, || Some(unit)),
            "Haptic device disconnected."
        );
        if Instant::now() >= game.next {
            game.desktop.check()?;
            game.next = Instant::now() + SAMPLE;
            match game.connection.next(Instant::now) {
                Work::Closed => return Ok(()),
                Work::Waiting => {}
                Work::Pulse(step) => {
                    Scope::Device(unit).run(|| self.send_step(&game, step, identify))?
                }
            }
        }
        self.game = Some(game);
        Ok(())
    }

    fn send_step(
        &mut self,
        game: &Game,
        step: Pulse,
        identify: impl Fn(u16) -> Result<Unit>,
    ) -> Result<()> {
        let connection = &game.connection;
        if !self.reserve(Instant::now()) {
            connection.commit(step, Activity::TooFast, Instant::now);
            return Ok(());
        }
        let unit = connection.unit;
        let pid = unit.pid;
        ensure!(identify(pid)? == unit, "Haptic device disconnected.");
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
        let send = connection.commit(step, result, Instant::now);
        game.desktop.check()?;
        if send && game.owner.valid() {
            self.committed(Instant::now());
            link.freyja_pulse(step.zone)?;
        }
        Ok(())
    }

    // Games and calibrated playback share a rolling limit across stops
    // and re-enrollment. Muted or stale attempts count too, preventing a
    // stream of rejected events from causing rapid repeated USB reads.
    pub(super) fn reserve(&mut self, now: Instant) -> bool {
        self.recent
            .retain(|t| now.saturating_duration_since(*t) < RATE_WINDOW);
        if self.recent.len() >= MAX_PULSES
            || self
                .last
                .is_some_and(|t| now.saturating_duration_since(t) < GAP)
        {
            return false;
        }
        self.last = Some(now);
        self.recent.push_back(now);
        true
    }

    pub(super) fn committed(&mut self, now: Instant) {
        self.last = Some(now);
        *self.recent.back_mut().expect("reserved pulse") = now;
    }
}

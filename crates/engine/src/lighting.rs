//! Host-side lighting policies use only the live zone selector. Never cycle
//! stored profile brightness on every motion event.
mod charging;
mod owner;
use crate::link::commands as cmd;
use crate::{
    activity::{self, Activity},
    link::Link,
    model::*,
};
use anyhow::{Context, Result, ensure};
pub(crate) use owner::Owner;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub(crate) const WAKE_GRACE: Duration = Duration::from_secs(15);

/// Desktop services can drop in and out independently of a PC power
/// listener. Hold a combined rule briefly for each missing signal, then
/// use what is available until the desktop can report it again.
#[derive(Default)]
pub(crate) struct ActivityGaps {
    display: Option<Instant>,
    idle: Option<Instant>,
    pointer: Option<Instant>,
}

impl ActivityGaps {
    pub(crate) fn sample(&mut self, a: Activity, now: Instant) {
        for (gap, missing) in [
            (&mut self.display, a.display_off.is_none()),
            (&mut self.idle, a.idle.is_none()),
            (&mut self.pointer, a.pointer.is_none()),
        ] {
            if missing {
                gap.get_or_insert(now + WAKE_GRACE);
            } else {
                *gap = None;
            }
        }
    }

    pub(crate) fn waiting(&self, now: Instant, display: bool, idle: bool, pointer: bool) -> bool {
        (display && self.display.is_some_and(|end| now < end))
            || (idle && self.idle.is_some_and(|end| now < end))
            || (pointer && self.pointer.is_some_and(|end| now < end))
    }
}

impl LightOptions {
    pub fn enabled(&self, target: Target) -> bool {
        self.sleep_off || self.display || self.idle || (target == Target::Mouse && self.dim)
    }
    fn needs_activity(&self) -> bool {
        self.idle || self.display || self.dim
    }
    fn percent_for(&self, a: Activity, moving: bool) -> u8 {
        if (self.display && a.display_off == Some(true))
            || (self.idle
                && a.idle.is_some_and(|n| {
                    n >= Duration::from_secs(60 * u64::from(self.minutes.clamp(1, 15)))
                }))
        {
            0
        } else if self.dim && moving {
            [0, 25, 50][self.percent.min(2)]
        } else {
            100
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    Sleep,
    Wake,
    Unavailable,
}

/// Only what the docked mouse acknowledged before the host suspended.
/// The charge indicator itself has no verified readback after USB sleeps.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SleepCheck {
    pub slot: u8,
    /// Scope the receipt to the bank that answered. Never include its
    /// private identifier in the copied report.
    pub identity: Option<[u8; 16]>,
    pub pairing: Option<crate::pairing::Inventory>,
    pub charging: bool,
    /// Only count dark zones if every final brightness read succeeded.
    pub zero_levels: Option<usize>,
    pub checked: usize,
    pub attempted: usize,
    pub confirmed: usize,
}

impl SleepCheck {
    /// A charging mouse can wake without moving to a new radio slot.
    /// A different directory or a reused bank cannot inherit the reading.
    pub fn matches(&self, bank: &Slot, dock: &crate::pairing::Inventory) -> bool {
        bank.identifies_bank()
            && self.slot == bank.id
            && self.identity == bank.identity
            && self.pairing.is_some_and(|old| old.same_pairing(dock))
    }
}

#[derive(Default)]
pub struct Lighting {
    before_sleep: Option<SleepCheck>,
    sleeping: bool,
    gaps: ActivityGaps,
    active: BTreeMap<Target, Rule>,
    pointer: Option<(i32, i32)>,
    moved: Option<Instant>,
}
struct Rule {
    // One wake per rule. The dock can finish while the radio or display
    // is still unavailable. A new rule must never inherit that window.
    resume_until: Option<Instant>,
    scale: u8,
    options: LightOptions,
    owner: Owner,
    zones: BTreeMap<u8, Zone>,
    charging: Option<charging::Effects>,
}
struct Zone {
    base: u8,
    last: u8,
}

fn read(l: &mut Link, id: u8) -> Result<u8> {
    let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
    let r = cmd::BRIGHTNESS.read_on(l, tx, 3, &[0, id])?;
    ensure!(
        r.len() == 3 && r[..2] == [0, id],
        "Unexpected live brightness response"
    );
    Ok(r[2])
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Normal,
    Suspend,
    Resume,
}

enum Ready {
    Unavailable,
    Connected,
    Docked,
}

impl Rule {
    /// Check the target on the existing handle before every change. A
    /// charging mouse can answer lighting while its sensor reports no DPI.
    /// Only the base's own zone is independent of the mouse profile.
    fn ready(&mut self, l: &mut Link, phase: Phase) -> Result<Ready> {
        use crate::pairing::Status;
        self.owner.connection(l)?;
        let dock = self.zones.contains_key(&DOCK_ZONE);
        if dock {
            ensure!(
                l.pid == DOCK && self.zones.len() == 1,
                "Wrong lighting connection"
            );
        }
        let mut state = Ready::Connected;
        let sensor = if l.pid == DOCK {
            let awake = match self.owner.dock_status(l) {
                Err(_) if phase == Phase::Resume => return Ok(Ready::Unavailable),
                Ok(Status::Awake) => true,
                Ok(Status::Asleep) => false,
                Ok(_) => anyhow::bail!("Receiver pairings changed. Check the receiver again."),
                Err(e) => return Err(e),
            };
            if dock {
                return Ok(state);
            }
            // Contact and charging are separate radio reports. With an
            // idle sensor, current can be reported before contact. Neither
            // substitutes for the pairing, slot and live zone checks.
            let check_current = !awake
                || phase != Phase::Normal
                || self
                    .charging
                    .as_ref()
                    .is_some_and(charging::Effects::active);
            let docked = if check_current {
                self.owner.on_charger(l)
            } else {
                l.on_dock() == Some(true)
            };
            if docked {
                state = Ready::Docked;
                Ok(())
            } else if awake {
                // Charging can start while the sensor parks, after the
                // first status check. Require fresh evidence before using
                // the lighting endpoint without a DPI reading.
                match l.verify_sensor() {
                    Err(_) if self.owner.on_charger(l) => {
                        state = Ready::Docked;
                        Ok(())
                    }
                    sensor => sensor,
                }
            } else {
                return Ok(Ready::Unavailable);
            }
        } else {
            l.verify()
        };
        match sensor.and_then(|_| self.owner.same_bank(l)) {
            Err(_) if phase == Phase::Resume => return Ok(Ready::Unavailable),
            same => ensure!(same?, "Lighting slot changed"),
        }
        Ok(state)
    }

    fn change(&mut self, l: &mut Link, percent: u8, phase: Phase) -> Result<Option<SleepCheck>> {
        self.scale = percent;
        let target = |z: &Zone| ((u16::from(z.base) * u16::from(percent) + 50) / 100) as u8;
        // A charge transition can reload the live base after display-off.
        // Suspend has one opportunity to check it before USB goes away.
        let recheck =
            phase == Phase::Suspend && l.pid == DOCK && !self.zones.contains_key(&DOCK_ZONE);
        let masked = self
            .charging
            .as_ref()
            .is_some_and(charging::Effects::active);
        // Keep checking the last SET if its GET was lost. A successful
        // read may complete the wake, but never repeats that SET.
        let resuming = self.resume_until.is_some() && percent != 0;
        if !recheck
            && !resuming
            && (!masked || percent == 0)
            && self.zones.values().all(|z| z.last == target(z))
        {
            return Ok(None);
        }
        let state = self.ready(l, phase)?;
        if matches!(state, Ready::Unavailable) {
            return Ok(None);
        }
        // The dock or a mouse lifted to wake the PC can reload individual
        // zones before the radio is ready. Accept only the exact requested
        // restore, and never use it as evidence for changing an effect.
        let returned =
            |z: &Zone, level: u8| resuming && percent == 100 && z.last == 0 && level == z.base;
        // Check every zone before changing any of them.
        let mut reset = Vec::new();
        for (&id, z) in &self.zones {
            let level = match read(l, id) {
                Err(_) if phase == Phase::Resume => return Ok(None),
                level => level?,
            };
            if level == z.last {
                continue;
            }
            let known_base = matches!(state, Ready::Docked) && level == z.base;
            let release = match (&self.charging, percent, z.last) {
                (Some(c), 100, 0) if known_base && phase == Phase::Normal => {
                    c.reloaded(l, id, level)?
                }
                _ => false,
            };
            ensure!(
                returned(z, level) && !self.charging.as_ref().is_some_and(|c| c.owns(id))
                    || known_base && (phase != Phase::Normal || release),
                "Zone {id} was changed by another controller"
            );
            reset.push(id);
        }
        for id in reset {
            if let Some(z) = self.zones.get_mut(&id) {
                z.last = z.base;
            }
        }
        for (&id, z) in &mut self.zones {
            // Return this effect immediately before raising its level.
            // Keep the mask if the display is still asleep.
            if percent != 0
                && let Some(effects) = &mut self.charging
                && let Err(e) = effects.restore(l, &mut self.owner, id, z.last)
            {
                // A refusal, lost restore or competing effect retires
                // the entire zone. stop() may still recover its peers.
                if !effects.owns(id) {
                    self.zones.remove(&id);
                }
                return Err(e);
            }
            let value = target(z);
            if value == z.last {
                continue;
            }
            // The earlier pass covered all zones. Another controller, a
            // profile switch or a new radio child may have intervened.
            let level = match read(l, id) {
                Err(_) if phase == Phase::Resume => return Ok(None),
                level => level?,
            };
            if !masked && returned(z, level) {
                z.last = level;
                continue;
            }
            ensure!(
                level == z.last,
                "Zone {id} was changed by another controller"
            );
            if !self.owner.available(l, phase == Phase::Resume)? {
                return Ok(None);
            }
            let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
            let mut possible = false;
            let sent = cmd::BRIGHTNESS.write_tracked_on(l, tx, &[0, id, value], &mut possible);
            if !possible {
                // A rejected wake must not be retried by stop(). For a
                // refused dim, keep only an earlier verified override.
                if value == z.base {
                    self.zones.remove(&id);
                }
                return sent.map(|_| None);
            }
            // Also verify a lost ACK. Restoration checks this exact
            // level again before touching an uncertain zone.
            z.last = value;
            let after = read(l, id);
            if after.is_err() && phase == Phase::Resume && value == z.base {
                return Ok(None);
            }
            if !matches!(after, Ok(n) if n == value) {
                sent?;
                after?;
                anyhow::bail!("Brightness did not read back on zone {id}");
            }
        }
        if !recheck {
            if self.owner.available(l, phase == Phase::Resume)? && resuming {
                self.resume_until = None;
            }
            return Ok(None);
        }
        self.sleep_check(l, state, true)
    }
    fn sleep_check(
        &mut self,
        l: &mut Link,
        state: Ready,
        mask: bool,
    ) -> Result<Option<SleepCheck>> {
        let bank = self
            .owner
            .bank
            .as_ref()
            .context("Check the active mouse profile")?;
        let mut check = SleepCheck {
            slot: bank.id,
            identity: bank.identity,
            pairing: self.owner.dock,
            charging: matches!(state, Ready::Docked),
            ..Default::default()
        };
        // Contact can start after a healthy DPI reading while the host
        // dims the lights. Each eligible effect still needs its own check.
        if mask
            && let Some(effects) = &mut self.charging
            && (check.charging || self.owner.on_charger(l))
        {
            check.charging = true;
            effects.blank(l, &mut self.owner, &self.zones, &mut check);
        }
        // Charging can reload levels even after an acknowledged blackout.
        // Missing a final level invalidates the entire count. We can still
        // report effect confirmations if the original owner answers again.
        check.zero_levels = self.zones.keys().try_fold(0, |count, &id| {
            let level = read(l, id).ok()?;
            Some(count + usize::from(level == 0))
        });
        if self.owner.verify(l).is_err() {
            return Ok(None);
        }
        Ok(Some(check))
    }
    fn restored(&self, id: u8, zone: &Zone) -> bool {
        zone.last == zone.base && !self.charging.as_ref().is_some_and(|c| c.owns(id))
    }

    fn restore(mut self, l: &mut Link) -> Result<()> {
        // Restore unaffected zones even if another controller owns one now.
        let mut result = Ok(());
        for (id, zone) in std::mem::take(&mut self.zones) {
            if self.restored(id, &zone) {
                continue;
            }
            self.zones.insert(id, zone);
            if let Err(e) = self.change(l, 100, Phase::Normal) {
                result = Err(e)
            } else if !self.restored(id, &self.zones[&id]) {
                result = Err(anyhow::anyhow!("Mouse unavailable • wake or reconnect"));
            }
            self.zones.clear();
        }
        result
    }
}

impl Lighting {
    /// Set the underlying brightness without defeating idle, motion or
    /// display-off rules. Only control zones on the verified connection.
    pub fn brightness(
        &mut self,
        l: &mut Link,
        t: Target,
        mut scope: crate::brightness::Scope<'_>,
        memory: &mut crate::brightness::Memory,
    ) -> Result<u8> {
        let slot = scope.slot.context("Check the active mouse profile")?;
        let ids = match t {
            Target::Mouse => route(l.pid)
                .model
                .zones
                .iter()
                .map(|p| p.0)
                .collect::<Vec<_>>(),
            Target::Dock if route(l.pid).paired().is_some() => vec![DOCK_ZONE],
            _ => anyhow::bail!("Wrong lighting connection"),
        };
        let mut rule = self.active.get_mut(&t);
        let mut owner = match rule.as_ref() {
            Some(r) => r.owner.clone(),
            None => Owner::capture(l, t)?,
        };
        // A queued dial gesture addresses both outputs for one profile.
        // Keep independent dock sleep rules independent of mouse banks.
        if owner.bank.is_none() {
            owner.bank = Some(l.mouse_key(slot)?);
        }
        scope.observe(owner.bank.as_ref(), owner.dock)?;
        let mut base = Vec::new();
        for &id in &ids {
            let raw = read(l, id)?;
            let n = if let Some(r) = rule.as_ref()
                && let Some(z) = r.zones.get(&id)
            {
                ensure!(z.last == raw, "The active lighting rule changed");
                z.base
            } else {
                raw
            };
            base.push((id, n));
        }
        let result = memory.adjust_live(scope, &base, |id, before, next, undo| {
            ensure!(l.slot()? == slot, "Mouse profile changed");
            let scale = rule
                .as_ref()
                .filter(|r| r.zones.contains_key(&id))
                .map_or(100, |r| r.scale);
            let dim = |v| ((u16::from(v) * u16::from(scale) + 50) / 100) as u8;
            let current = read(l, id)?;
            let wanted = dim(next);
            ensure!(
                current == dim(before) || (undo && current == wanted),
                "Brightness changed in another app"
            );
            if current != wanted {
                owner.verify(l)?;
                let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
                let mut possible = false;
                let sent = cmd::BRIGHTNESS.write_tracked_on(l, tx, &[0, id, wanted], &mut possible);
                if !possible {
                    return sent;
                }
                let readback = read(l, id);
                if !matches!(readback,Ok(raw) if raw==wanted) {
                    sent?;
                    readback?;
                    anyhow::bail!("Zone {id} did not confirm the new level");
                }
            }
            owner.verify(l)?;
            ensure!(l.slot()? == slot, "Mouse profile changed");
            if let Some(r) = rule.as_mut()
                && let Some(z) = r.zones.get_mut(&id)
            {
                z.base = next;
                z.last = wanted;
            }
            Ok(())
        })?;
        Ok(crate::brightness::percent(result[0].1))
    }

    pub fn overriding(&self, target: Target) -> bool {
        self.active.get(&target).is_some_and(|rule| {
            rule.resume_until.is_some()
                || rule.scale != 100
                || rule.zones.values().any(|z| z.base != z.last)
                || rule
                    .charging
                    .as_ref()
                    .is_some_and(charging::Effects::active)
        })
    }
    pub fn has_sessions(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn options(&self) -> BTreeMap<Target, LightOptions> {
        self.active
            .iter()
            .map(|(&t, r)| (t, r.options.clone()))
            .collect()
    }
    pub fn stop(&mut self, l: &mut Link, t: Target) -> Result<()> {
        let rule = self.active.remove(&t);
        if !self.needs_sleep() {
            self.sleeping = false;
        }
        if !self.active.values().any(|r| r.options.needs_activity()) {
            activity::stop();
            self.pointer = None;
            self.moved = None;
        }
        if let Some(rule) = rule {
            rule.restore(l)?
        }
        Ok(())
    }
    // Check host capabilities before persistent changes. Do not retain a
    // display listener or a baseline sampled before the old scene is stopped.
    pub fn preflight(&self, l: &mut Link, p: &Profile) -> Result<()> {
        let result = self.prepare(l, p);
        if !self.active.values().any(|r| r.options.needs_activity()) && p.options.needs_activity() {
            activity::stop();
        }
        result.map(|_| ())
    }

    pub fn enable(&mut self, l: &mut Link, p: &Profile) -> Result<()> {
        if let Some(rule) = self.prepare(l, p)? {
            self.active.insert(p.target, rule);
        }
        Ok(())
    }

    fn prepare(&self, l: &mut Link, p: &Profile) -> Result<Option<Rule>> {
        if !p.options.enabled(p.target) {
            return Ok(None);
        }
        let mut options = p.options.clone();
        // Don't compound firmware dimming with pointer activity from a
        // second mouse. Only use host motion when no V3 report is exposed.
        if p.target == Target::Dock
            || options.dim && l.slot().and_then(|slot| l.smart_dim(slot)).is_ok()
        {
            options.dim = false;
        }
        if !options.enabled(p.target) {
            return Ok(None);
        }
        let mut owner = Owner::capture(l, p.target)?;
        let mut zones = BTreeMap::new();
        for &id in p.lights.keys() {
            if (id == DOCK_ZONE) != (p.target == Target::Dock) {
                continue;
            }
            let base = read(l, id)?;
            zones.insert(id, Zone { base, last: base });
        }
        ensure!(!zones.is_empty(), "No live lighting zones were readable");
        owner.verify(l)?;
        let a = if options.needs_activity() && !crate::TEST_SUPPORT {
            activity::sample()
        } else {
            Activity::default()
        };
        if options.idle && a.idle.is_none() || options.dim && a.pointer.is_none() {
            if !self.active.values().any(|r| r.options.needs_activity()) {
                activity::stop()
            }
            anyhow::bail!("Idle or pointer state unavailable in this desktop session");
        }
        Ok(Some(Rule {
            scale: 100,
            options,
            owner,
            zones,
            resume_until: None,
            charging: charging::Effects::prepare(l, p),
        }))
    }
    pub fn needs_sleep(&self) -> bool {
        self.active.values().any(|r| r.options.sleep_off)
    }
    pub fn before_sleep(&self) -> Option<SleepCheck> {
        self.before_sleep
    }

    pub fn sleeping(&self, target: Target) -> bool {
        self.sleeping
            && self
                .active
                .get(&target)
                .is_some_and(|r| r.options.sleep_off)
    }

    pub fn power_event(
        &mut self,
        l: &mut Link,
        event: PowerEvent,
        before_dim: impl FnMut(&mut Link, Target) -> Result<()>,
    ) -> Result<()> {
        self.before_sleep = None;
        if !self.needs_sleep() {
            self.sleeping = false;
            return Ok(());
        }
        // A resume and a fresh shutdown can arrive before one worker
        // poll. Refresh only the evidence. A missed wake cannot authorize
        // another blackout or prove that the previous write failed.
        if self.sleeping && event == PowerEvent::Sleep {
            if l.pid == DOCK
                && let Some(r) = self
                    .active
                    .get_mut(&Target::Mouse)
                    .filter(|r| r.options.sleep_off)
                && let Ok(state @ (Ready::Docked | Ready::Connected)) = r.ready(l, Phase::Suspend)
            {
                self.before_sleep = r.sleep_check(l, state, false)?;
            }
            return Ok(());
        }
        self.moved = None;
        self.pointer = None;
        self.sleeping = event == PowerEvent::Sleep;
        let until = Instant::now() + WAKE_GRACE;
        for r in self.active.values_mut() {
            r.resume_until =
                (event == PowerEvent::Wake && r.options.sleep_off && r.scale == 0).then_some(until);
        }
        self.gaps = ActivityGaps::default();
        match event {
            PowerEvent::Sleep => self.update(l, Activity::default(), true, before_dim),
            PowerEvent::Wake => self.update(l, self.sample(true), true, before_dim),
            PowerEvent::Unavailable => {
                // Do not relight the screen's other dark zones between
                // losing the listener and the next activity sample.
                let mut failure = Ok(());
                for t in [Target::Dock, Target::Mouse] {
                    if let Some(r) = self.active.get_mut(&t) {
                        r.options.sleep_off = false;
                        if !r.options.enabled(t)
                            && let Err(e) = self.stop(l, t)
                        {
                            failure = Err(e);
                        }
                    }
                }
                let message = "Sleep lighting stopped. Check the connection and active profile.";
                failure.context(message)?;
                anyhow::bail!(message)
            }
        }
    }

    pub fn tick(
        &mut self,
        l: &mut Link,
        before_dim: impl FnMut(&mut Link, Target) -> Result<()>,
    ) -> Result<()> {
        if self.active.is_empty() || self.sleeping {
            return Ok(());
        }
        self.update(l, self.sample(false), false, before_dim)
    }
    fn sample(&self, power_only: bool) -> Activity {
        if !crate::TEST_SUPPORT
            && self
                .active
                .values()
                .any(|r| (!power_only || r.options.sleep_off) && r.options.needs_activity())
        {
            activity::sample()
        } else {
            Activity::default()
        }
    }
    fn update(
        &mut self,
        l: &mut Link,
        a: Activity,
        power_only: bool,
        mut before_dim: impl FnMut(&mut Link, Target) -> Result<()>,
    ) -> Result<()> {
        if self.pointer.is_some() && a.pointer.is_some() && a.pointer != self.pointer {
            self.moved = Some(Instant::now());
        }
        self.pointer = a.pointer;
        let moving = route(l.pid).connection != Connection::Cable
            && self
                .moved
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        let sleeping = self.sleeping;
        let now = Instant::now();
        if !sleeping {
            self.gaps.sample(a, now);
        }
        let mut failure = Ok(());
        // The base stays available even when its radio child does not.
        // Check each target independently under the same power deadline.
        for target in [Target::Dock, Target::Mouse] {
            let Some(r) = self.active.get_mut(&target) else {
                continue;
            };
            if power_only && !r.options.sleep_off {
                continue;
            }
            let percent = if sleeping {
                0
            } else {
                let o = &r.options;
                if !o.sleep_off && o.display && a.display_off.is_none() {
                    failure = self.stop(l, target).and_then(|_| {
                        anyhow::bail!("Display status is unavailable in this desktop session")
                    });
                    continue;
                }
                let n = o.percent_for(a, moving);
                if o.sleep_off && n != 0 && self.gaps.waiting(now, o.display, o.idle, o.dim) {
                    continue;
                }
                n
            };
            // Return a game overlay before the brightness ownership check.
            if percent != 100
                && r.scale == 100
                && let Err(e) = before_dim(l, target)
            {
                failure = Err(e);
                continue;
            }
            match r.change(
                l,
                percent,
                if sleeping {
                    Phase::Suspend
                } else if r.resume_until.is_some_and(|end| now < end) {
                    Phase::Resume
                } else {
                    Phase::Normal
                },
            ) {
                Ok(Some(check)) => self.before_sleep = Some(check),
                Ok(None) => (),
                Err(e) => {
                    let _ = self.stop(l, target);
                    failure = Err(e).context("Lighting stopped. Check the current brightness");
                }
            }
        }
        failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    fn pair(link: &mut Link) -> Result<Lighting> {
        let mut rules = Lighting::default();
        for (target, id) in [(Target::Mouse, 4), (Target::Dock, DOCK_ZONE)] {
            rules.enable(
                link,
                &Profile {
                    target,
                    options: LightOptions {
                        sleep_off: true,
                        ..Default::default()
                    },
                    lights: [(id, Light::for_zone(id))].into(),
                    ..Default::default()
                },
            )?;
        }
        Ok(rules)
    }

    fn display(rules: &mut Lighting, link: &mut Link, off: bool) -> Result<()> {
        rules.update(
            link,
            Activity {
                display_off: Some(off),
                ..Default::default()
            },
            false,
            |_, _| Ok(()),
        )
    }

    impl Lighting {
        // The first post-suspend display sample still says off. The next
        // positive sample comes after the normal receiver recovery window.
        pub(crate) fn late_display(&mut self, link: &mut Link, quit: bool) -> Result<()> {
            self.active.get_mut(&Target::Mouse).unwrap().options.display = true;
            self.sleeping = false;
            self.active.get_mut(&Target::Mouse).unwrap().resume_until =
                Some(Instant::now() + WAKE_GRACE);
            display(self, link, true)?;
            self.active.get_mut(&Target::Mouse).unwrap().resume_until = Some(Instant::now());
            if quit {
                self.stop(link, Target::Mouse)
            } else {
                display(self, link, false)
            }
        }
    }

    #[test]
    fn display_and_pc_sleep_switch_each_live_target_even_when_charging() -> Result<()> {
        for (awake, contact) in [(true, false), (true, true), (false, true)] {
            for pc in [false, true] {
                let writes = Rc::new(RefCell::new(Vec::new()));
                let seen = writes.clone();
                let mut l = crate::simulation::lighting_dock(
                    move || (awake, contact, 1),
                    move |id, value| {
                        seen.borrow_mut().push((id, value));
                        Ok(())
                    },
                );
                let mut rules = pair(&mut l)?;
                if !pc {
                    for r in rules.active.values_mut() {
                        r.options.display = true;
                        r.options.sleep_off = false;
                    }
                }
                for off in [true, true, false, false] {
                    if pc {
                        rules.power_event(
                            &mut l,
                            if off {
                                PowerEvent::Sleep
                            } else {
                                PowerEvent::Wake
                            },
                            |_, _| Ok(()),
                        )?;
                        rules.tick(&mut l, |_, _| Ok(()))?;
                    } else {
                        display(&mut rules, &mut l, off)?;
                    }
                    for id in [4, DOCK_ZONE] {
                        assert_eq!(read(&mut l, id)?, if off { 0 } else { 100 });
                    }
                }
                assert_eq!(
                    writes.borrow().as_slice(),
                    [(DOCK_ZONE, 0), (4, 0), (DOCK_ZONE, 100), (4, 100)]
                );
            }
        }
        Ok(())
    }

    #[test]
    fn suspend_checks_charging_when_a_sleeping_mouse_has_no_contact_bit() -> Result<()> {
        for charge in [0, 1, 2, 3, 4, 5, 6, 255] {
            let awake = Rc::new(Cell::new(true));
            let seen = awake.clone();
            let mut l = crate::simulation::charging_dock(
                move || (seen.get(), false, charge, 1),
                false,
                |_, _| Ok(()),
            );
            let mut rules = pair(&mut l)?;
            awake.set(false);
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
            let dark = matches!(charge, 1 | 4 | 5);
            assert_eq!(read(&mut l, 4)?, if dark { 0 } else { 100 });
            assert_eq!(read(&mut l, DOCK_ZONE)?, 0);
            rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
            assert_eq!(read(&mut l, 4)?, 100);
        }
        Ok(())
    }

    #[test]
    fn display_off_keeps_the_sleep_rule_when_current_precedes_dock_contact() -> Result<()> {
        for charge in [0, 1, 2, 3, 4, 5, 6, 255] {
            let mut l = crate::simulation::charging_dock(
                move || (true, false, charge, 1),
                true,
                |_, _| Ok(()),
            );
            let mut rules = pair(&mut l)?;
            rules
                .active
                .get_mut(&Target::Mouse)
                .unwrap()
                .options
                .display = true;
            let off = display(&mut rules, &mut l, true);
            let charging = matches!(charge, 1 | 4 | 5);
            assert_eq!(off.is_ok(), charging, "charge {charge}: {off:?}");
            assert_eq!(rules.active.contains_key(&Target::Mouse), charging);
            assert_eq!(read(&mut l, 4)?, if charging { 0 } else { 100 });
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
            assert_eq!(
                rules
                    .before_sleep()
                    .is_some_and(|s| s.charging && s.zero_levels == Some(1)),
                charging
            );
            assert_eq!(read(&mut l, DOCK_ZONE)?, 0);
            rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
            display(&mut rules, &mut l, false)?;
            assert_eq!(read(&mut l, 4)?, 100);
        }
        Ok(())
    }

    #[test]
    fn suspend_rechecks_only_the_confirmed_charging_mouse_after_display_off() -> Result<()> {
        for (contact, level, accept) in [(true, 100, true), (true, 88, false), (false, 100, false)]
        {
            let written = Rc::new(RefCell::new(Vec::new()));
            let sink = written.clone();
            let mut l = crate::simulation::lighting_dock(
                move || (!contact, contact, 1),
                move |id, n| {
                    sink.borrow_mut().push((id, n));
                    Ok(())
                },
            );
            let mut rules = pair(&mut l)?;
            let mouse = rules.active.get_mut(&Target::Mouse).unwrap();
            mouse.options.display = true;
            mouse.zones.insert(
                1,
                Zone {
                    base: 100,
                    last: 100,
                },
            );
            display(&mut rules, &mut l, true)?;
            assert_eq!((read(&mut l, 1)?, read(&mut l, 4)?), (0, 0));
            cmd::BRIGHTNESS.write_on(&mut l, MOUSE, 3, &[0, 4, level])?;
            written.borrow_mut().clear();
            let result = rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()));
            assert_eq!(result.is_ok(), accept);
            assert_eq!(read(&mut l, 4)?, if accept { 0 } else { level });
            assert_eq!(read(&mut l, DOCK_ZONE)?, 0);
            if accept {
                assert_eq!(&*written.borrow(), &[(DOCK_ZONE, 0), (4, 0)]);
                // A zone already restored by the charger on wake needs no SET.
                cmd::BRIGHTNESS.write_on(&mut l, MOUSE, 3, &[0, 1, 100])?;
                written.borrow_mut().clear();
                rules
                    .active
                    .get_mut(&Target::Mouse)
                    .unwrap()
                    .options
                    .display = false;
                rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
                assert_eq!(&*written.borrow(), &[(DOCK_ZONE, 100), (4, 100)]);
            } else {
                assert!(written.borrow().iter().all(|(id, _)| *id != 4));
            }
        }
        Ok(())
    }

    #[test]
    fn wake_off_dock_keeps_both_rules_when_firmware_restores_some_levels() -> Result<()> {
        let status = Rc::new(Cell::new((false, true, 1)));
        let seen = status.clone();
        let writes = Rc::new(RefCell::new(Vec::new()));
        let sink = writes.clone();
        let mut l = crate::simulation::lighting_dock(
            move || seen.get(),
            move |id, n| {
                sink.borrow_mut().push((id, n));
                Ok(())
            },
        );
        let mut rules = pair(&mut l)?;
        let mouse = rules.active.get_mut(&Target::Mouse).unwrap();
        for id in [1, 5] {
            mouse.zones.insert(
                id,
                Zone {
                    base: 100,
                    last: 100,
                },
            );
        }
        for r in rules.active.values_mut() {
            r.options.display = true;
        }
        for delayed in [false, true] {
            status.set((false, true, 1));
            display(&mut rules, &mut l, true)?;
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
            assert_eq!(rules.before_sleep().unwrap().zero_levels, Some(3));
            assert_eq!(read(&mut l, DOCK_ZONE)?, 0);

            // Lifting the mouse wakes the PC. USB, the desktop and the
            // radio recover separately. Only two zones are still dark.
            status.set((false, false, 1));
            cmd::BRIGHTNESS.write_on(&mut l, BASE, 3, &[0, DOCK_ZONE, 100])?;
            cmd::BRIGHTNESS.write_on(&mut l, MOUSE, 3, &[0, 4, 100])?;
            writes.borrow_mut().clear();
            rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
            if delayed {
                display(&mut rules, &mut l, true)?;
                for rule in rules.active.values_mut() {
                    rule.resume_until = Some(Instant::now());
                }
            }
            display(&mut rules, &mut l, false)?;
            assert!(writes.borrow().is_empty());
            status.set((true, false, 1));
            display(&mut rules, &mut l, false)?;
            display(&mut rules, &mut l, false)?;
            assert_eq!(&*writes.borrow(), &[(1, 100), (5, 100)]);
            assert_eq!(rules.active.len(), 2);
            assert!(
                rules
                    .active
                    .values()
                    .all(|r| r.options.display && r.options.sleep_off)
            );
        }
        Ok(())
    }

    #[test]
    fn wake_display_gap_does_not_cancel_sleep_or_undo_a_known_blackout() -> Result<()> {
        let mut l = crate::simulation::lighting_dock(|| (true, false, 1), |_, _| Ok(()));
        let mut rules = pair(&mut l)?;
        for r in rules.active.values_mut() {
            r.options.display = true;
        }
        display(&mut rules, &mut l, true)?;
        rules.update(&mut l, Activity::default(), false, |_, _| Ok(()))?;
        assert_eq!(read(&mut l, 4)?, 0);
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
        assert_eq!(read(&mut l, 4)?, 0);
        for rule in rules.active.values_mut() {
            rule.resume_until = Some(Instant::now());
        }
        rules.gaps.display = Some(Instant::now());
        rules.update(&mut l, Activity::default(), false, |_, _| Ok(()))?;
        assert_eq!((read(&mut l, 4)?, read(&mut l, DOCK_ZONE)?), (100, 100));
        display(&mut rules, &mut l, true)?;
        assert_eq!(read(&mut l, 4)?, 0);
        display(&mut rules, &mut l, false)?;
        assert_eq!(read(&mut l, 4)?, 100);
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        assert_eq!((read(&mut l, 4)?, read(&mut l, DOCK_ZONE)?), (0, 0));
        Ok(())
    }

    #[test]
    fn sleeping_mouse_never_blocks_its_base_or_changes_the_wrong_profile() -> Result<()> {
        let status = Rc::new(Cell::new((true, false, 1)));
        let seen = status.clone();
        let mut l = crate::simulation::lighting_dock(move || seen.get(), |_, _| Ok(()));
        let mut rules = pair(&mut l)?;
        status.set((false, false, 1));
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        assert_eq!((read(&mut l, DOCK_ZONE)?, read(&mut l, 4)?), (0, 100));
        rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
        assert_eq!(read(&mut l, DOCK_ZONE)?, 100);
        status.set((true, true, 1));
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        assert_eq!(read(&mut l, 4)?, 0);
        status.set((true, false, 2));
        assert!(
            rules
                .power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))
                .is_err()
        );
        assert_eq!((read(&mut l, DOCK_ZONE)?, read(&mut l, 4)?), (100, 0));
        assert_eq!(
            rules.options().keys().copied().collect::<Vec<_>>(),
            [Target::Dock]
        );
        Ok(())
    }

    #[test]
    fn power_never_relights_an_external_level_or_an_unrelated_display_rule() -> Result<()> {
        let mut l = crate::simulation::mock(false);
        let mut rules = pair(&mut l)?;
        let dock = &mut rules.active.get_mut(&Target::Dock).unwrap().options;
        dock.sleep_off = false;
        dock.display = true;
        display(&mut rules, &mut l, true)?;
        assert_eq!(read(&mut l, DOCK_ZONE)?, 0);
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        cmd::BRIGHTNESS.write_on(&mut l, MOUSE, 3, &[0, 4, 193])?;
        assert!(
            rules
                .power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))
                .is_err()
        );
        assert_eq!(read(&mut l, 4)?, 193);
        assert_eq!(read(&mut l, DOCK_ZONE)?, 0);
        display(&mut rules, &mut l, false)?;
        assert_eq!(read(&mut l, DOCK_ZONE)?, 100);
        Ok(())
    }

    #[test]
    fn lost_ack_and_listener_loss_do_not_repeat_writes_or_drop_display_rules() -> Result<()> {
        let lost = Rc::new(Cell::new(false));
        let seen = lost.clone();
        let mut l = crate::simulation::lighting_dock(
            || (true, true, 1),
            move |id, value| {
                if id == DOCK_ZONE && value == 0 {
                    assert!(!seen.replace(true));
                    anyhow::bail!("Lost ACK");
                }
                Ok(())
            },
        );
        let mut rules = pair(&mut l)?;
        rules.active.get_mut(&Target::Dock).unwrap().options.display = true;
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        assert!(lost.get());
        assert!(
            rules
                .power_event(&mut l, PowerEvent::Unavailable, |_, _| Ok(()))
                .is_err()
        );
        assert!(!rules.needs_sleep());
        assert_eq!((read(&mut l, DOCK_ZONE)?, read(&mut l, 4)?), (0, 100));
        display(&mut rules, &mut l, true)?;
        display(&mut rules, &mut l, false)?;
        assert_eq!(read(&mut l, DOCK_ZONE)?, 100);
        Ok(())
    }

    #[test]
    fn changed_or_unknown_dock_pairing_cannot_authorize_either_light() -> Result<()> {
        for id in [0xffffu16, 0x00a8, 0xabcd] {
            let [hi, lo] = id.to_be_bytes();
            let mut l = crate::simulation::dock([2, 0, hi, lo, 0, 255, 255]);
            assert!(pair(&mut l).is_err());
            let mut rules = pair(&mut crate::simulation::mock(false))?;
            assert!(
                rules
                    .power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))
                    .is_err()
            );
            assert!(!rules.has_sessions());
            assert_eq!((read(&mut l, DOCK_ZONE)?, read(&mut l, 4)?), (100, 100));
        }
        Ok(())
    }

    #[test]
    fn chroma_exit_during_display_sleep_returns_the_original_color_and_raw_level() -> Result<()> {
        use crate::chroma::{Kind, fixture};
        use crate::live_effects::LiveEffects;
        let mut link = LiveEffects::lit_mock()?;
        let before = link.read_light_raw(DOCK_ZONE, 0)?;
        let mut live = LiveEffects::default();
        let mut lighting = Lighting::default();
        lighting.active.insert(
            Target::Dock,
            Rule {
                scale: 100,
                resume_until: None,
                charging: None,
                owner: Owner::capture(&mut link, Target::Dock)?,
                options: LightOptions {
                    display: true,
                    ..Default::default()
                },
                zones: [(
                    DOCK_ZONE,
                    Zone {
                        base: before.1,
                        last: before.1,
                    },
                )]
                .into(),
            },
        );
        let paint = fixture(
            Kind::Link,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        live.game(&mut link, Target::Dock, 1, &paint, true)?;
        live.tick(&mut link, None, &lighting)?;
        assert_ne!(link.read_light_raw(DOCK_ZONE, 0)?.0.rgb, before.0.rgb);
        for off in [true, true, false] {
            let state = Activity {
                display_off: Some(off),
                ..Default::default()
            };
            lighting.update(&mut link, state, false, |l, t| live.stop_game(l, t))?;
            assert!(!live.animated());
            assert_eq!(lighting.overriding(Target::Dock), off);
            let (light, raw) = link.read_light_raw(DOCK_ZONE, 0)?;
            assert_eq!(light.rgb, before.0.rgb);
            assert_eq!(raw, if off { 0 } else { before.1 });
        }
        Ok(())
    }
    #[test]
    fn overrides_restore_raw_levels_and_yield_to_other_controllers() {
        let mut link = crate::simulation::mock(false);
        for id in [1, 4, 5, 15] {
            let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
            let mut rule = Rule {
                scale: 100,
                resume_until: None,
                charging: None,
                owner: Owner::capture(
                    &mut link,
                    if id == DOCK_ZONE {
                        Target::Dock
                    } else {
                        Target::Mouse
                    },
                )
                .unwrap(),
                options: LightOptions::default(),
                zones: [(
                    id,
                    Zone {
                        base: 100,
                        last: 100,
                    },
                )]
                .into(),
            };
            rule.change(&mut link, 25, Phase::Normal).unwrap();
            assert_eq!(read(&mut link, id).unwrap(), 25);
            assert_eq!(
                cmd::BRIGHTNESS.read_on(&mut link, tx, 3, &[1, id]).unwrap(),
                [1, id, 100]
            );
            rule.change(&mut link, 0, Phase::Normal).unwrap();
            rule.restore(&mut link).unwrap();
            assert_eq!(read(&mut link, id).unwrap(), 100);
        }
        let mut rule = Rule {
            scale: 100,
            resume_until: None,
            charging: None,
            owner: Owner::capture(&mut link, Target::Mouse).unwrap(),
            options: LightOptions::default(),
            zones: [(
                4,
                Zone {
                    base: 100,
                    last: 100,
                },
            )]
            .into(),
        };
        rule.change(&mut link, 50, Phase::Normal).unwrap();
        cmd::BRIGHTNESS
            .write_on(&mut link, MOUSE, 3, &[0, 4, 177])
            .unwrap();
        assert!(rule.restore(&mut link).is_err());
        assert_eq!(read(&mut link, 4).unwrap(), 177);
    }
    #[test]
    fn idle_and_screen_take_priority_over_motion() {
        let options = LightOptions {
            display: true,
            sleep_off: false,
            idle: true,
            minutes: 2,
            dim: true,
            percent: 1,
        };
        let mut a = Activity::default();
        assert_eq!(options.percent_for(a, false), 100);
        assert_eq!(options.percent_for(a, true), 25);
        a.idle = Some(Duration::from_secs(119));
        assert_eq!(options.percent_for(a, true), 25);
        a.idle = Some(Duration::from_secs(120));
        assert_eq!(options.percent_for(a, true), 0);
        a.idle = None;
        a.display_off = Some(true);
        assert_eq!(options.percent_for(a, false), 0);
    }
}

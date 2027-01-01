//! Local lighting effects. Only the live selector (0) is ever written.
//! Store the initial scene in memory and yield to a new controller or slot.
use crate::catalog::scenes::{AmbientBatch, Bank, ambient};
use crate::link::commands as cmd;
use crate::studio::{Program, Request};
mod game;
pub use game::GameSource;
mod playback;
use crate::{
    device::effect_data,
    lighting::Owner,
    link::Link,
    meter,
    model::*,
    pairing::{Inventory, Status},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub const FRAME: Duration = Duration::from_millis(100);
/// Keep both the maximum frame rate and the quiet period after transfers.
/// A slow frame never causes a burst of catch-up requests.
/// Deadline for the next tick. `frame` is the shortest interval an active
/// program asks for; effects without a rate of their own keep `FRAME`.
pub fn next_frame(start: Instant, end: Instant, frame: Duration, quiet: Duration) -> Instant {
    (start + frame).max(end + quiet)
}

pub fn panel_quiet(interval: Duration, fast_matrix: bool) -> Duration {
    if fast_matrix && interval < FRAME {
        interval / 5
    } else {
        Duration::from_millis(80).min(interval * 4 / 5)
    }
}

/// Wake on the earliest sample after USB is quiet. The two lighting
/// controllers can share a read only if every player in each controller
/// has the same explicit owner and deadline.
pub(crate) struct FrameDeadline {
    pub(crate) at: Instant,
    shared: Option<(u64, Instant)>,
}
impl FrameDeadline {
    /// A tick services every program on this controller. Only shorten its
    /// usual USB pause if every active output requested a faster rate.
    /// Respect the lowest of those fast rates: a 30 fps preset must not
    /// also send 30 frames per second to a device set to 15.
    pub(crate) fn interval(periods: impl Iterator<Item = Duration>) -> Duration {
        periods
            .reduce(|a, b| {
                if a < FRAME && b < FRAME {
                    a.max(b)
                } else {
                    FRAME.max(a.min(b))
                }
            })
            .unwrap_or(FRAME)
    }

    pub(crate) fn ordinary(at: Instant) -> Self {
        Self { at, shared: None }
    }
    pub(crate) fn native(
        earliest: Instant,
        mut players: impl Iterator<Item = Option<(u64, Instant)>>,
    ) -> Self {
        let Some(Some(first)) = players.next() else {
            return Self::ordinary(earliest);
        };
        let mut at = first.1;
        let mut shared = (first.0 != 0).then_some(first);
        for player in players {
            let Some(sample) = player else {
                return Self::ordinary(earliest);
            };
            at = at.min(sample.1);
            shared = shared.filter(|s| *s == sample);
        }
        Self {
            at: earliest.max(at),
            shared,
        }
    }
}

fn tx(id: u8) -> u8 {
    if id == DOCK_ZONE { BASE } else { MOUSE }
}
pub(crate) fn battery_color(level: u8) -> [u8; 3] {
    match level {
        0..=5 => [255, 0, 0],
        6..=25 => [255, 65, 0],
        26..=50 => [255, 180, 0],
        51..=75 => [160, 255, 0],
        _ => [0, 255, 0],
    }
}
pub fn color(l: Light, time: f32, battery: Option<u8>, peak: f32) -> Result<[u8; 3]> {
    let blend = |a: [u8; 3], b: [u8; 3], f: f32| {
        std::array::from_fn(|i| {
            (a[i] as f32 + (b[i] as f32 - a[i] as f32) * f.clamp(0., 1.)).round() as u8
        })
    };
    Ok(match l.effect {
        7 => battery_color(battery.context("No battery level available")?),
        8 => blend(
            [215, 32, 0],
            [255, 170, 8],
            0.5 + 0.26 * (time * 11.).sin() + 0.18 * (time * 19.).sin() + 0.13 * (time * 7.).cos(),
        ),
        9 => blend(l.rgb, l.alt, 0.5 - 0.5 * (time * 1.35).cos()),
        10 => blend(l.rgb, l.alt, peak.sqrt()).map(|v| (v as f32 * peak.sqrt()).round() as u8),
        _ => anyhow::bail!("Unknown live lighting mode"),
    })
}

struct Zone {
    effect: Light,
    original: Light,
    raw_level: u8,
    last: Light,
    last_raw: u8,
}
struct Scene {
    // Studio and local effects share the dedicated link across calls.
    // Games carry their own claim, including a possibly sleeping child.
    owner: Option<Owner>,
    program: Option<Program>,
    // Only an explicit Studio preview can own a screen subscription.
    screen: Option<(u64, ambient::Ambient)>,
    slot: u8,
    // The live colors and any backup inherited by a replacement or game
    // overlay still belong to the named slot that authorized the preview.
    slot_key: Option<Slot>,
    start: Instant,
    meter: Option<meter::Meter>,
    zones: BTreeMap<u8, Zone>,
}

impl Zone {
    fn put(&mut self, l: &mut Link, id: u8, next: Light, raw: u8) -> Result<bool> {
        self.put_checked(l, id, next, raw, |_| Ok(()))
    }

    fn put_checked(
        &mut self,
        l: &mut Link,
        id: u8,
        next: Light,
        raw: u8,
        verify: impl Fn(&mut Link) -> Result<()>,
    ) -> Result<bool> {
        let change_color = !next.matches_effect(&self.last);
        let change_level = raw != self.last_raw;
        if !change_color && !change_level {
            return Ok(false);
        }
        let (old, old_raw) = l.read_light_raw(id, 0)?;
        ensure!(
            self.last.matches_device(&old) && self.last_raw == old_raw,
            "Zone {id} changed in another controller"
        );
        if change_color {
            let data = effect_data(0, id, next);
            let expected = Light {
                level: old.level,
                disabled: old.disabled,
                ..next
            };
            verify(l)?;
            let mut possible = false;
            if let Err(e) = cmd::EFFECT.write_tracked_on(l, tx(id), &data, &mut possible) {
                // The controller may have applied the request before losing
                // the reply. A refusal cannot claim another editor's color.
                if possible
                    && l.read_light_raw(id, 0)
                        .is_ok_and(|(v, level)| expected.matches_device(&v) && level == old_raw)
                {
                    self.last = expected;
                }
                return Err(e);
            }
            self.last = expected;
        }
        if change_level {
            // An acknowledged color alone does not authorize raising or
            // lowering a level another controller has taken over since.
            if change_color {
                let (current, level) = l.read_light_raw(id, 0)?;
                ensure!(
                    level == self.last_raw && current.matches_effect(&next),
                    "Zone {id} changed in another controller"
                );
            }
            verify(l)?;
            let mut possible = false;
            if let Err(e) =
                cmd::BRIGHTNESS.write_tracked_on(l, tx(id), &[0, id, raw], &mut possible)
            {
                if possible
                    && l.read_light_raw(id, 0)
                        .is_ok_and(|(v, level)| next.matches_device(&v) && level == raw)
                {
                    self.last = next;
                    self.last_raw = raw;
                }
                return Err(e);
            }
            self.last_raw = raw;
        }
        self.last = next;
        if change_level {
            let (actual, level) = l.read_light_raw(id, 0)?;
            ensure!(
                level == raw && next.matches_device(&actual),
                "Zone {id} did not confirm live brightness"
            );
            verify(l)?;
        } else {
            // Only the effect register changed. The next write still checks
            // both registers for an intervening controller, including on exit.
            l.confirm_live_color(id, next)?;
        }
        Ok(true)
    }
}

impl Scene {
    fn player(l: &mut Link, target: Target) -> Result<Owner> {
        let owner = Owner::capture(l, target)?;
        ensure!(
            owner.dock.is_none_or(|d| d.status(DONGLE) == Status::Awake),
            "Dock has no matching awake mouse. Check pairing and wake the mouse"
        );
        Ok(owner)
    }

    fn check_connection(&self, link: &Link) -> Result<()> {
        if let Some(owner) = &self.owner {
            owner.connection(link)?;
            crate::catalog::scenes::require_device_management(route(link.pid).pid)?;
        }
        Ok(())
    }
    fn key(&self) -> Option<&Slot> {
        self.slot_key
            .as_ref()
            .or_else(|| self.owner.as_ref()?.bank.as_ref())
    }
    fn dock(&self) -> Option<Inventory> {
        self.owner.as_ref()?.dock
    }
    fn dial(&mut self, l: &mut Link, scope: &mut crate::brightness::Scope<'_>) -> Result<()> {
        ensure!(scope.slot == Some(self.slot), "Live effect profile changed");
        if let Some(key) = self.key() {
            return scope.observe(Some(key), self.dock());
        }
        // Local dock scenes can start without a mouse bank. Once a dial
        // adjusts the player, its level belongs to that gesture's profile.
        // Carry this check through rollback and subsequent frames as well.
        let key = l.mouse_key(self.slot)?;
        scope.observe(Some(&key), self.dock())?;
        if key.stable_identity().is_some() {
            self.slot_key = Some(key);
        }
        Ok(())
    }
    fn check_slot(&self, l: &mut Link, slot: u8, full: bool) -> Result<()> {
        self.check_connection(l)?;
        ensure!(slot == self.slot, "Lighting slot changed");
        if full && let Some(key) = self.key() {
            // A named slot can be reused without changing the active number.
            // Slot 1 is the factory default and needs no header transfer.
            ensure!(
                key.id == slot && l.mouse_key(slot)? == *key && (slot == 1 || l.slot()? == slot),
                "The profile changed. Choose the scene again."
            );
        }
        Ok(())
    }
    fn interrupt_ambient(&mut self) {
        if let Some((_, player)) = &mut self.screen {
            player.interrupt();
        }
    }
    fn frame(&mut self, l: &mut Link, battery: Option<u8>, slot: u8, full: bool) -> Result<usize> {
        self.frame_in(l, battery, slot, full, &mut AmbientBatch::default())
    }
    fn frame_in(
        &mut self,
        l: &mut Link,
        battery: Option<u8>,
        slot: u8,
        full: bool,
        batch: &mut AmbientBatch,
    ) -> Result<usize> {
        self.check_slot(l, slot, full)?;
        if let Some((token, player)) = &mut self.screen
            && !player.refresh(
                self.program.as_mut().context("Missing scene")?,
                *token,
                batch,
            )?
        {
            // No writes while the portal waits for consent or the first sample.
            return Ok(0);
        }
        let time = self.start.elapsed().as_secs_f32();
        let peak = self
            .meter
            .as_mut()
            .map(meter::Meter::frame)
            .transpose()?
            .unwrap_or_default();
        let mut changed = 0;
        let count = self.zones.len();
        for (index, (&id, z)) in self.zones.iter_mut().enumerate() {
            let peak = peak.zone(index, count);
            let frame = match &self.program {
                Some(Program::Preset(light)) if !light.live() => *light,
                Some(Program::Layers(t)) if t.local_reactive() => t
                    .native_reactive()
                    .context("Choose a single whole-zone Reactive effect for this mouse.")?,
                Some(Program::Layers(t)) => {
                    let rank = route(l.pid)
                        .model
                        .zones
                        .iter()
                        .position(|&(zone, _)| zone == id)
                        .unwrap_or(route(l.pid).model.zones.len());
                    let ms = (self.start.elapsed().as_millis() % u128::from(t.length)) as u32;
                    let mut rgb = t.sample(ms, id, rank, battery, peak)?;
                    if self.screen.is_some() {
                        // Scale temporary colors in software. Keep the exact
                        // hardware level of every live, already-lit zone.
                        ambient::adjust(t, &mut rgb);
                        Light {
                            effect: 1,
                            random: false,
                            rgb,
                            ..z.last
                        }
                    } else {
                        Light {
                            effect: 1,
                            rgb,
                            level: t.level,
                            ..Light::default()
                        }
                    }
                }
                None | Some(Program::Zones(_)) if !z.effect.live() => z.effect,
                _ => Light {
                    effect: 1,
                    random: false,
                    rgb: if z.effect.effect == 10
                        && let Some(energy) = peak.energy()
                    {
                        energy.color(peak.level())
                    } else {
                        color(z.effect, time, battery, peak.level())?
                    },
                    ..z.effect
                },
            };
            // Avoid rounding an unchanged level through percent and back.
            let raw = if frame.brightness() == z.last.brightness() {
                z.last_raw
            } else {
                ((u16::from(frame.brightness()) * 255 + 50) / 100) as u8
            };
            // In particular a dial can run before the first wake frame.
            // Renew the full receipt after the zone GETs on every level
            // transition. Color-only animation keeps its normal cadence.
            let updated = if raw != z.last_raw
                && let Some(owner) = &self.owner
            {
                z.put_checked(l, id, frame, raw, |link| {
                    owner.connection(link)?;
                    if owner.dock.is_some() {
                        ensure!(
                            owner.dock_status(link)? == Status::Awake,
                            "Receiver pairings changed. Check the receiver again."
                        );
                    }
                    if let Some(key) = self.slot_key.as_ref().or(owner.bank.as_ref()) {
                        ensure!(
                            key.id == slot && link.mouse_key(slot)? == *key,
                            "The profile changed. Choose the scene again."
                        );
                    }
                    ensure!(link.slot()? == slot, "Lighting slot changed");
                    Ok(())
                })?
            } else {
                z.put(l, id, frame, raw)?
            };
            changed += usize::from(updated);
        }
        Ok(changed)
    }
    fn restore(self, l: &mut Link) -> Result<()> {
        self.restore_checked(l, None)
    }

    fn restore_checked(mut self, l: &mut Link, game_dock: Option<Inventory>) -> Result<()> {
        self.interrupt_ambient();
        self.check_connection(l)?;
        l.verify()?;
        let slot = l.slot()?;
        self.check_slot(l, slot, true)?;
        // On wake or exit a matching color and level alone do not identify
        // the occupant. Check the backup's scope after reading each zone
        // and again between an effect SET and a brightness SET.
        let zones = std::mem::take(&mut self.zones);
        let verify_source = |link: &mut Link| {
            if let Some(prior) = game_dock.or_else(|| self.dock()) {
                let current = Inventory::read_for_scan(link)?;
                ensure!(
                    current.status(DONGLE) == Status::Awake && prior.same_pairing(&current),
                    "Receiver pairings changed. Check the receiver again."
                );
            }
            let active = link.slot()?;
            self.check_slot(link, active, true)
        };
        let mut result = Ok(());
        for (id, mut z) in zones {
            if let Err(e) = z.put_checked(l, id, z.original, z.raw_level, verify_source) {
                result = Err(e)
            }
        }
        result
    }
}

// The original loop left 100 ms idle after each frame. Keep at least the
// same fraction of that pause as the fraction of HID exchanges still used.
// For n changing colors a cached frame uses 1 + 4n requests, formerly at
// least 2 + 5n. For one color this is 5/7, for several it stays below 80%.
// A fresh identity check raises the worst case to 7/8 on a receiver.
fn quiet_after_frame(changed: usize, verified_now: bool) -> Duration {
    Duration::from_millis(match (changed, verified_now) {
        (0, _) => 100,
        (_, true) => 90,
        (1, false) => 75,
        _ => 80,
    })
}

#[derive(Default)]
pub struct LiveEffects {
    games: BTreeMap<Target, game::Layer>,
    scenes: BTreeMap<Target, Scene>,
    previews: BTreeMap<Target, (u64, Scene)>,
    // Never used to authorize a stored setting. Only shared within one live session.
    checked: Option<(u16, Instant)>,
}
impl LiveEffects {
    /// A paused or static scene may still own a native effect to restore.
    pub fn has_sessions(&self) -> bool {
        !self.scenes.is_empty() || !self.games.is_empty() || !self.previews.is_empty()
    }

    /// Check the actual link before a dial gesture. Both outputs share its
    /// slot. A stale queued gesture cannot interrupt a newer valid preview.
    pub fn brightness_slot(
        &mut self,
        l: &mut Link,
        scope: &mut crate::brightness::Scope<'_>,
    ) -> Result<u8> {
        // A late change can reject the gesture after its final readback.
        // Renew all player checks before displaying another frame.
        self.invalidate();
        let (slot, dock) = self
            .verify_live(l)
            .and_then(|dock| Ok((l.slot()?, dock)))
            .inspect_err(|_| {
                self.interrupt_ambient(None, None);
            })?;
        for (_, scene) in self.previews.values_mut() {
            if scene.slot != slot {
                scene.interrupt_ambient();
            }
        }
        ensure!(Some(slot) == scope.slot, "Active mouse profile changed");
        let key = l.mouse_key(slot)?;
        ensure!(
            key.identifies_bank() && l.slot()? == slot,
            "Active mouse profile changed"
        );
        scope.observe(Some(&key), dock)?;
        Ok(slot)
    }

    pub fn brightness(
        &mut self,
        l: &mut Link,
        target: Target,
        battery: Option<u8>,
        mut scope: crate::brightness::Scope<'_>,
        memory: &mut crate::brightness::Memory,
    ) -> Result<Option<u8>> {
        use crate::brightness::{level, percent};
        let active = scope.slot.context("Check the lighting profile")?;
        let (token, s) = if let Some((token, s)) = self.previews.get_mut(&target) {
            s.dial(l, &mut scope)?;
            let program = s.program.as_ref().context("No playing scene")?;
            if !matches!(program, Program::Zones(_)) {
                let channel = if target == Target::Dock { 254 } else { 255 };
                let mut previous = s.screen.is_some().then(|| program.clone());
                return memory
                    .program(scope, *token, channel, program.brightness()?, |n| {
                        let result = (|| {
                            ensure!(l.slot()? == active, "Scene profile changed");
                            s.program
                                .as_mut()
                                .context("Missing scene")?
                                .set_brightness(n)?;
                            s.frame(l, battery, active, true)?;
                            Ok(())
                        })();
                        // A failed update calls this closure again to roll
                        // back the level. Never sample another frame there.
                        if result.is_err() {
                            s.interrupt_ambient();
                            if let Some(program) = previous.take() {
                                s.program = Some(program);
                            }
                        }
                        result
                    })
                    .map(Some);
            }
            (*token, s)
        } else if let Some(s) = self.scenes.get_mut(&target) {
            s.dial(l, &mut scope)?;
            (0, s)
        } else {
            return Ok(None);
        };
        let levels = s
            .zones
            .iter()
            .map(|(&id, z)| (id, level(z.effect.brightness())))
            .collect::<Vec<_>>();
        let result = memory.adjust(scope, Some(token), &levels, |id, _, raw| {
            ensure!(l.slot()? == active, "Live effect profile changed");
            let light = &mut s.zones.get_mut(&id).context("Missing live effect")?.effect;
            light.level = percent(raw);
            light.disabled = false;
            s.frame(l, battery, active, true)?;
            Ok(())
        })?;
        Ok(Some(percent(result[0].1)))
    }

    pub fn invalidate(&mut self) {
        self.checked = None;
    }
    fn verified(&self, pid: u16, now: Instant) -> bool {
        self.checked.is_some_and(|(device, at)| {
            device == pid && now.duration_since(at) < Duration::from_secs(1)
        })
    }
    // Starting one output is not a completed verification of other live
    // players. In particular a rejected handoff must never defer their next
    // full check of a reused slot.
    fn handoff_slot(&mut self, l: &mut Link) -> Result<u8> {
        self.invalidate();
        l.verify()?;
        l.slot()
    }
    fn live_slot(&mut self, l: &mut Link) -> Result<(u8, bool)> {
        let now = Instant::now();
        let verify = !self.verified(l.pid, now);
        if verify {
            self.invalidate();
            self.verify_live(l)?;
            self.checked = Some((l.pid, now));
        }
        // A physical profile switch need not generate a host event. Keep this
        // inexpensive check every frame, once across both lighting targets.
        Ok((l.slot()?, verify))
    }

    fn verify_live(&self, l: &mut Link) -> Result<Option<Inventory>> {
        if l.pid != DOCK {
            l.verify()?;
            return Ok(None);
        }
        let current = Inventory::read_for_scan(l)?;
        self.check_dock(&current)?;
        ensure!(
            current.status(DONGLE) == Status::Awake,
            "Dock has no matching awake mouse. Check pairing and wake the mouse"
        );
        l.verify_sensor()?;
        Ok(Some(current))
    }

    fn check_dock(&self, current: &Inventory) -> Result<()> {
        ensure!(
            self.scenes
                .values()
                .chain(self.previews.values().map(|(_, s)| s))
                .filter_map(Scene::dock)
                .all(|prior| prior.same_pairing(current)),
            "Receiver pairings changed. Check the receiver again."
        );
        Ok(())
    }
    /// Shortest interval any active live program needs between frames.
    /// Ambient asks for its selected rate. A game overlay or a profile program
    /// keeps the default interval.
    pub fn frame_interval(&self) -> Duration {
        if !self.games.is_empty() || self.scenes.keys().any(|t| !self.previews.contains_key(t)) {
            return FRAME;
        }
        FrameDeadline::interval(self.previews.values().map(|(_, scene)| {
            scene
                .program
                .as_ref()
                .map_or(FRAME, Program::frame_interval)
        }))
    }
    /// Previewed targets suppress their previous scene. Other live scenes
    /// and game effects must keep their own cadence.
    fn frame_deadline(&self, earliest: Instant) -> FrameDeadline {
        if !self.games.is_empty() || self.scenes.keys().any(|t| !self.previews.contains_key(t)) {
            return FrameDeadline::ordinary(earliest);
        }
        FrameDeadline::native(
            earliest,
            self.previews.values().map(|(_, scene)| {
                let (token, player) = scene.screen.as_ref()?;
                Some((*token, player.native_deadline(scene.program.as_ref()?)?))
            }),
        )
    }
    pub fn frame_deadlines(
        &self,
        earliest: Instant,
        panels: &Bank,
        colors: Instant,
    ) -> (Instant, Instant) {
        let live = self.frame_deadline(earliest);
        let catalog = panels.frame_deadline(colors);
        if live.shared.is_some() && live.shared == catalog.shared {
            let at = live.at.max(catalog.at);
            (at, at)
        } else {
            (live.at, catalog.at)
        }
    }
    pub fn animated(&self) -> bool {
        !self.games.is_empty()
            || self.previews.values().any(|(_, s)| match &s.program {
                Some(Program::Preset(l)) => l.live() && l.effect != 7,
                Some(Program::Zones(zones)) => zones.values().any(|l| l.live() && l.effect != 7),
                Some(Program::Layers(t)) => !t.local_reactive(),
                _ => true,
            })
            || self.scenes.iter().any(|(target, s)| {
                !self.previews.contains_key(target)
                    && s.zones
                        .values()
                        .any(|z| z.effect.live() && z.effect.effect != 7)
            })
    }
    pub fn overlay(&self, profile: &mut Profile) {
        for s in self.scenes.values() {
            for (&id, z) in &s.zones {
                profile.lights.insert(id, z.effect);
            }
        }
    }
    pub fn stop(&mut self, l: &mut Link, target: Target) -> Result<()> {
        self.interrupt_ambient(None, Some(target));
        self.invalidate();
        self.stop_game(l, target)?;
        // A failed preview restore also retires the paused player below it.
        self.stop_targets(l, None, Some(target))?;
        if let Some(scene) = self.scenes.remove(&target) {
            scene.restore(l)?;
        }
        Ok(())
    }
    pub fn start(&mut self, l: &mut Link, p: &Profile, battery: Option<u8>) -> Result<()> {
        self.start_with_local_zones(l, p, battery, 0)
    }
    /// Native effects on local profiles use the same reversible live bank
    /// and ownership checks as an animation, without generating extra frames.
    pub fn start_with_local_zones(
        &mut self,
        l: &mut Link,
        p: &Profile,
        battery: Option<u8>,
        zones_mask: u32,
    ) -> Result<()> {
        let include =
            |id: u8, light: &Light| light.live() || id < 32 && zones_mask & (1 << id) != 0;
        if !p.lights.iter().any(|(&id, light)| include(id, light)) {
            return Ok(());
        }
        let slot = self.handoff_slot(l)?;
        let owner = Scene::player(l, p.target)?;
        let mut zones = BTreeMap::new();
        for (&id, &effect) in &p.lights {
            if !include(id, &effect) {
                continue;
            }
            ensure!(
                (id == DOCK_ZONE) == (p.target == Target::Dock)
                    && (id != DOCK_ZONE || route(l.pid).paired().is_some()),
                "Wrong lighting target"
            );
            let (original, raw_level) = l
                .read_light_raw(id, 0)
                .context("Unable to back up live lighting")?;
            zones.insert(
                id,
                Zone {
                    effect,
                    original,
                    raw_level,
                    last: original,
                    last_raw: raw_level,
                },
            );
        }
        let meter = zones
            .values()
            .any(|z| z.effect.effect == 10)
            .then(meter::open)
            .transpose()?;
        let mut s = Scene {
            owner: Some(owner),
            program: None,
            screen: None,
            slot,
            slot_key: None,
            start: Instant::now(),
            meter,
            zones,
        };
        let active = l.slot()?;
        if let Err(e) = s.frame(l, battery, active, true) {
            let _ = s.restore(l);
            return Err(e);
        }
        self.scenes.insert(p.target, s);
        Ok(())
    }
    /// Return the minimum idle time before generating another animation frame.
    /// The worker remains available for foreground requests during this time.
    pub fn tick(
        &mut self,
        l: &mut Link,
        battery: Option<u8>,
        rules: &crate::lighting::Lighting,
    ) -> Result<Duration> {
        self.tick_in(l, battery, rules, &mut AmbientBatch::default())
    }
    pub fn tick_in(
        &mut self,
        l: &mut Link,
        battery: Option<u8>,
        rules: &crate::lighting::Lighting,
        batch: &mut AmbientBatch,
    ) -> Result<Duration> {
        for (&target, (_, scene)) in &mut self.previews {
            if rules.overriding(target) || self.games.contains_key(&target) {
                scene.interrupt_ambient();
            }
        }
        if self
            .scenes
            .keys()
            .chain(self.previews.keys())
            .chain(self.games.keys())
            .all(|&target| rules.overriding(target))
        {
            return Ok(quiet_after_frame(0, false));
        }
        let (slot, verified_now) = match self.game_slot(l) {
            Ok(Some(slot)) => slot,
            Ok(None) => {
                // A recognized sleeping child keeps its claim, without
                // probing its sensor or touching the live registers.
                self.invalidate();
                self.interrupt_ambient(None, None);
                return Ok(quiet_after_frame(0, false));
            }
            Err(e) => {
                self.invalidate();
                // A disconnected transport may now point to a different device.
                // Never replay the old lighting scene on a new connection.
                self.scenes.clear();
                self.previews.clear();
                self.games.clear();
                return Err(e).context("Lost live lighting connection. Refresh the device");
            }
        };
        let mut changed = 0;
        for target in [Target::Dock, Target::Mouse] {
            if rules.overriding(target) {
                continue;
            }
            if let Some(layer) = self.games.get_mut(&target) {
                match layer.frame(l, slot, verified_now) {
                    Ok(n) => changed += n,
                    Err(e) => {
                        self.stop_game(l, target)
                            .context("Check lighting after the interrupted game effect")?;
                        return Err(e).context("Game lighting stopped");
                    }
                }
                continue;
            }
            if let Some(s) = self
                .previews
                .get_mut(&target)
                .map(|(_, s)| s)
                .or_else(|| self.scenes.get_mut(&target))
            {
                match s.frame_in(l, battery, slot, verified_now, batch) {
                    Ok(count) => changed += count,
                    Err(e) => {
                        if let Some((token, _)) = self.previews.get(&target) {
                            let _ = self.stop_preview(l, Some(*token));
                        } else {
                            let _ = self.stop(l, target);
                        }
                        return Err(e)
                            .context("Live effect stopped. Check the lighting before reapplying");
                    }
                }
            }
        }
        Ok(quiet_after_frame(changed, verified_now))
    }
}

#[cfg(test)]
mod traffic;

#[cfg(test)]
mod screen;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn battery_effect_yields_and_never_updates_flash() {
        let mut l = crate::simulation::mock(false);
        let saved = l.read_light(15, 1).unwrap();
        let original = l.read_light(15, 0).unwrap();
        let mut scene = LiveEffects::default();
        let mut p = Profile {
            target: Target::Dock,
            ..Default::default()
        };
        p.lights.insert(
            15,
            Light {
                effect: 7,
                ..Light::for_zone(15)
            },
        );
        scene.start(&mut l, &p, Some(2)).unwrap();
        assert_eq!(l.read_light(15, 0).unwrap().rgb, [255, 0, 0]);
        scene.tick(&mut l, Some(95), &Default::default()).unwrap();
        assert_eq!(l.read_light(15, 0).unwrap().rgb, [0, 255, 0]);
        scene.stop(&mut l, Target::Dock).unwrap();
        assert_eq!(l.read_light(15, 1).unwrap(), saved);
        assert_eq!(l.read_light(15, 0).unwrap(), original);
        assert_eq!(l.read_light_raw(15, 0).unwrap().1, 100);
        scene.start(&mut l, &p, Some(3)).unwrap();
        cmd::BRIGHTNESS
            .write_on(&mut l, BASE, 3, &[0, 15, 0])
            .unwrap();
        assert!(scene.tick(&mut l, Some(88), &Default::default()).is_err());
        assert_eq!(l.read_light(15, 0).unwrap().level, 0);
    }
    #[test]
    fn live_identity_is_short_lived_and_scoped_to_one_route() {
        let at = Instant::now();
        let mut effects = LiveEffects {
            checked: Some((DOCK, at)),
            ..Default::default()
        };
        assert!(effects.verified(DOCK, at));
        assert!(!effects.verified(WIRED, at));
        assert!(!effects.verified(DOCK, at + std::time::Duration::from_secs(1)));
        effects.invalidate();
        assert!(!effects.verified(DOCK, at));
    }
    #[test]
    fn render_effects_are_distinct() {
        for effect in 8..=10 {
            let l = Light {
                effect,
                ..Light::default()
            };
            assert_ne!(
                color(l, 0., None, 0.).unwrap(),
                color(l, 1., None, 0.8).unwrap()
            );
        }
    }
}

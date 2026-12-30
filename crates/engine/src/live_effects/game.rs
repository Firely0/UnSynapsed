//! A game can temporarily cover an existing preview or live effect. Keep
//! that scene paused and save the exact live color and raw level beneath it.
use super::*;
use crate::{
    catalog::{scenes, units::Unit},
    chroma::{Kind, Paint},
};
use std::collections::BTreeSet;

/// Discovery and profile information captured by the desktop worker.
/// None of these fields come from the game.
pub struct GameSource<'a> {
    pub slot: u8,
    pub key: Option<&'a Slot>,
    pub pairing: Option<&'a Inventory>,
}

// The game borrows the existing dedicated link. Both a mouse and its
// dock are tied to the verified physical connection for the whole claim.
pub(super) struct Layer {
    paint: Paint,
    scene: Scene,
    route: u16,
    arrival: Option<Unit>,
    dock: Option<Inventory>,
    asleep: bool,
}

pub(super) fn check(link: &Link, connection: u16, arrival: Option<Unit>) -> Result<()> {
    let pid = route(connection).pid;
    scenes::require_device_management(pid)?;
    let master = link.io.paired_receiver().map_or(pid, |r| r.0);
    ensure!(
        link.pid == connection
            && arrival.is_none_or(|unit| unit.pid == master)
            && scenes::same_arrival(pid, arrival),
        "Lighting connection changed"
    );
    Ok(())
}

impl Layer {
    pub(super) fn frame(&mut self, link: &mut Link, slot: u8, full: bool) -> Result<usize> {
        check(link, self.route, self.arrival)?;
        self.scene.game_frame(link, slot, &self.paint, full)
    }

    fn restore(self, link: &mut Link) -> Result<()> {
        check(link, self.route, self.arrival)?;
        if self.scene.zones.is_empty() {
            return Ok(()); // No first frame before the game stopped.
        }
        if let Some(dock) = self.dock {
            let current = Inventory::read_for_scan(link)?;
            ensure!(
                dock.same_pairing(&current) && current.status(DONGLE) == Status::Awake,
                "Dock has no matching awake mouse. Check pairing and wake the mouse"
            );
            if self.asleep {
                link.verify_sensor()?;
                let slot = link.slot()?;
                self.scene.check_slot(link, slot, true)?;
                self.scene.check_game_colors(link)?;
            }
        }
        self.scene.restore_checked(link, self.dock)
    }
}

impl LiveEffects {
    pub fn game_owner(&self, target: Target) -> Option<u64> {
        self.games.get(&target).map(|layer| layer.paint.owner)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn lit_mock() -> Result<Link> {
        let mut link = crate::simulation::mock(false);
        for id in route(link.pid)
            .model
            .zones
            .iter()
            .map(|p| p.0)
            .chain([DOCK_ZONE])
        {
            let data = effect_data(
                0,
                id,
                Light {
                    effect: 1,
                    rgb: [4, 5, 6],
                    ..Light::for_zone(id)
                },
            );
            cmd::EFFECT.write_on(&mut link, tx(id), data.len() as u8, &data)?;
        }
        Ok(link)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn game(
        &mut self,
        link: &mut Link,
        target: Target,
        slot: u8,
        paint: &Paint,
        begin: bool,
    ) -> Result<()> {
        self.game_at(
            link,
            target,
            GameSource {
                slot,
                key: None,
                pairing: None,
            },
            paint,
            begin,
        )
    }

    pub fn game_at(
        &mut self,
        link: &mut Link,
        target: Target,
        source: GameSource<'_>,
        paint: &Paint,
        begin: bool,
    ) -> Result<()> {
        let slot = source.slot;
        ensure!(
            paint.owner != 0
                && matches!(
                    (target, paint.frame.kind),
                    (Target::Mouse, Kind::Mouse) | (Target::Dock, Kind::Link)
                ),
            "No dedicated lighting target"
        );
        if let Some(layer) = self.games.get_mut(&target) {
            check(link, layer.route, layer.arrival)?;
            layer.paint = paint.clone();
            return Ok(());
        }
        if !begin {
            return Ok(());
        }
        let arrival = scenes::lighting_arrival(route(link.pid).pid);
        check(link, link.pid, arrival)?;
        self.interrupt_ambient(None, Some(target));
        ensure!(slot != 0, "Refresh the lighting profile");
        let dock = if link.pid == DOCK {
            let current = Inventory::read_for_scan(link)?;
            ensure!(
                source
                    .pairing
                    .is_none_or(|prior| prior.same_pairing(&current))
                    && matches!(current.status(DONGLE), Status::Awake | Status::Asleep),
                "Receiver pairings changed. Check the receiver again."
            );
            Some(current)
        } else {
            None
        };
        let asleep = dock.is_some_and(|d| d.status(DONGLE) == Status::Asleep);
        let mut slot_key = self
            .previews
            .get(&target)
            .and_then(|(_, s)| s.key().cloned());
        if dock.is_some()
            && let Some(key) = source.key
        {
            ensure!(
                slot_key.as_ref().is_none_or(|old| old == key),
                "The profile changed. Choose the scene again."
            );
            slot_key = Some(key.clone());
        }
        // A game can start while the receiver is present but the mouse
        // sleeps. Make no reads through the child until it wakes. An empty
        // zone set denotes this unpainted layer only.
        let zones = if asleep {
            ensure!(
                slot == 1 || slot_key.is_some(),
                "Refresh the lighting profile"
            );
            self.invalidate();
            BTreeMap::new()
        } else {
            ensure!(
                self.handoff_slot(link)? == slot,
                "Refresh the lighting profile"
            );
            if dock.is_some() || slot != 1 {
                let current = link.mouse_key(slot)?;
                ensure!(
                    current.identifies_bank()
                        && slot_key.as_ref().is_none_or(|key| *key == current),
                    "The profile changed. Choose the scene again."
                );
                slot_key = Some(current);
            }
            self.game_zones(link, target, slot)?
        };
        self.games.insert(
            target,
            Layer {
                paint: paint.clone(),
                route: link.pid,
                arrival,
                dock,
                asleep,
                scene: Scene {
                    owner: None,
                    program: None,
                    screen: None,
                    slot,
                    slot_key,
                    start: Instant::now(),
                    meter: None,
                    zones,
                },
            },
        );
        Ok(())
    }
    fn game_zones(&self, link: &mut Link, target: Target, slot: u8) -> Result<BTreeMap<u8, Zone>> {
        if let Some((_, previous)) = self.previews.get(&target) {
            previous.check_slot(link, slot, true)?;
        }
        let ids: Vec<_> = match target {
            Target::Mouse => route(link.pid).model.zones.iter().map(|p| p.0).collect(),
            Target::Dock if route(link.pid).paired().is_some() => vec![DOCK_ZONE],
            _ => anyhow::bail!("No dedicated lighting target"),
        };
        let mut zones = BTreeMap::new();
        for id in ids {
            let (last, raw) = link
                .read_light_raw(id, 0)
                .context("Cannot preserve the current lighting")?;
            if let Some(previous) = self
                .previews
                .get(&target)
                .and_then(|(_, s)| s.zones.get(&id))
                .or_else(|| self.scenes.get(&target).and_then(|s| s.zones.get(&id)))
            {
                ensure!(
                    previous.last.matches_device(&last) && previous.last_raw == raw,
                    "Another controller changed the lighting"
                );
            }
            if last.disabled || raw == 0 || last.effect == 0 {
                continue;
            }
            zones.insert(
                id,
                Zone {
                    last,
                    effect: last,
                    original: last,
                    raw_level: raw,
                    last_raw: raw,
                },
            );
        }
        ensure!(!zones.is_empty(), "All lighting zones are off");
        ensure!(link.slot()? == slot, "The lighting profile changed");
        Ok(zones)
    }

    pub(super) fn game_slot(&mut self, link: &mut Link) -> Result<Option<(u8, bool)>> {
        for layer in self.games.values() {
            check(link, layer.route, layer.arrival)?;
        }
        if !self.games.values().any(|layer| layer.dock.is_some()) {
            return self.live_slot(link).map(Some);
        }
        // Share one slot-list request across both outputs on every frame.
        // A cached sensor verification cannot prove that a child is awake.
        ensure!(link.pid == DOCK, "Lighting connection changed");
        let current = Inventory::read_for_scan(link)?;
        self.check_dock(&current)?;
        for layer in self.games.values() {
            ensure!(
                layer.dock.is_some_and(|prior| prior.same_pairing(&current)),
                "Receiver pairings changed. Check the receiver again."
            );
        }
        match current.status(DONGLE) {
            Status::Asleep => {
                for layer in self.games.values_mut() {
                    layer.asleep = true;
                }
                return Ok(None);
            }
            Status::Awake => {}
            _ => anyhow::bail!("Receiver pairings changed. Check the receiver again."),
        }
        let now = Instant::now();
        let verify = !self.verified(link.pid, now) || self.games.values().any(|layer| layer.asleep);
        if verify {
            self.invalidate();
            link.verify_sensor()?;
            self.checked = Some((link.pid, now));
        }
        let slot = link.slot()?;
        // Check every paused zone before the first write to either canvas.
        // A foreign edit, a new occupant, or a reused profile ends the claim.
        for target in [Target::Dock, Target::Mouse] {
            let Some(layer) = self.games.get(&target).filter(|layer| layer.asleep) else {
                continue;
            };
            layer.scene.check_slot(link, slot, true)?;
            let first = if layer.scene.zones.is_empty() {
                Some(self.game_zones(link, target, slot)?)
            } else {
                layer.scene.check_game_colors(link)?;
                None
            };
            let layer = self
                .games
                .get_mut(&target)
                .context("No dedicated lighting target")?;
            if let Some(zones) = first {
                layer.scene.zones = zones;
            }
            layer.asleep = false;
        }
        Ok(Some((slot, verify)))
    }

    pub fn stop_game(&mut self, link: &mut Link, target: Target) -> Result<()> {
        if let Some(layer) = self.games.remove(&target)
            && let Err(e) = layer.restore(link)
        {
            // A foreign change, profile switch or disconnect also invalidates
            // the paused layer. Never restore it over a new owner.
            self.previews.remove(&target);
            self.scenes.remove(&target);
            return Err(e);
        }
        Ok(())
    }
    pub fn end_games(
        &mut self,
        link: &mut Link,
        keep: &BTreeSet<crate::studio::Output>,
    ) -> Result<()> {
        let mut error = None;
        for (output, target) in [
            (crate::studio::Output::Mouse, Target::Mouse),
            (crate::studio::Output::Dock, Target::Dock),
        ] {
            if !keep.contains(&output)
                && let Err(e) = self.stop_game(link, target)
            {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
}
impl Scene {
    fn check_game_colors(&self, link: &mut Link) -> Result<()> {
        for (&id, zone) in &self.zones {
            let (actual, raw) = link.read_light_raw(id, 0)?;
            ensure!(
                actual.matches_device(&zone.last) && raw == zone.last_raw,
                "Another controller changed the lighting"
            );
        }
        Ok(())
    }

    pub(super) fn game_frame(
        &mut self,
        l: &mut Link,
        slot: u8,
        paint: &Paint,
        full: bool,
    ) -> Result<usize> {
        self.check_slot(l, slot, full)?;
        let count = self.zones.len();
        let mut changed = 0;
        for (index, (&id, z)) in self.zones.iter_mut().enumerate() {
            let next = Light {
                effect: 1,
                random: false,
                rgb: paint.frame.zone(id, index, count),
                ..z.last
            };
            if full && next.matches_effect(&z.last) {
                let (actual, raw) = l.read_light_raw(id, 0)?;
                ensure!(
                    actual.matches_device(&z.last) && raw == z.last_raw,
                    "Another controller changed the lighting"
                );
            }
            changed += usize::from(z.put(l, id, next, z.last_raw)?);
        }
        Ok(changed)
    }
}

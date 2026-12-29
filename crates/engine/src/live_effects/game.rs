//! A game can temporarily cover an existing preview or live effect. Keep
//! that scene paused and save the exact live color and raw level beneath it.
use super::*;
use crate::{
    catalog::{scenes, units::Unit},
    chroma::{Kind, Paint},
};
use std::collections::BTreeSet;

// The game borrows the existing dedicated link. Both a mouse and its
// dock are tied to the verified physical connection for the whole claim.
pub(super) struct Layer {
    paint: Paint,
    scene: Scene,
    route: u16,
    arrival: Option<Unit>,
}

fn check(link: &Link, connection: u16, arrival: Option<Unit>) -> Result<()> {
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
        self.scene.restore(link)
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
    pub fn game(
        &mut self,
        link: &mut Link,
        target: Target,
        slot: u8,
        paint: &Paint,
        begin: bool,
    ) -> Result<()> {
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
        ensure!(
            slot != 0 && self.handoff_slot(link)? == slot,
            "Refresh the lighting profile"
        );
        let slot_key = if let Some((_, previous)) = self.previews.get(&target) {
            previous.check_slot(link, slot, true)?;
            previous.slot_key.clone()
        } else {
            None
        };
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
            if last.disabled || raw == 0 || last.effect == 0 {
                continue;
            }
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
        self.games.insert(
            target,
            Layer {
                paint: paint.clone(),
                route: link.pid,
                arrival,
                scene: Scene {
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

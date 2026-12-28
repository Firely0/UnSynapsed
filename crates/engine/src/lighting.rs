//! Host-side lighting policies use only the live zone selector. Never cycle
//! stored profile brightness on every motion event.
use crate::link::commands as cmd;
use crate::{
    activity::{self, Activity},
    link::Link,
    model::*,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

impl LightOptions {
    pub fn enabled(&self, target: Target) -> bool {
        self.display || self.idle || (target == Target::Mouse && self.dim)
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
#[derive(Default)]
pub struct Lighting {
    active: BTreeMap<Target, Rule>,
    pointer: Option<(i32, i32)>,
    moved: Option<Instant>,
}
struct Rule {
    scale: u8,
    options: LightOptions,
    slot: u8,
    zones: BTreeMap<u8, Zone>,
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
impl Rule {
    fn change(&mut self, l: &mut Link, percent: u8) -> Result<()> {
        self.scale = percent;
        let target = |z: &Zone| ((u16::from(z.base) * u16::from(percent) + 50) / 100) as u8;
        if self.zones.values().all(|z| z.last == target(z)) {
            return Ok(());
        }
        l.verify()?;
        ensure!(l.slot()? == self.slot, "Onboard profile changed");
        // Check the complete set before changing any of it.
        for (&id, z) in &self.zones {
            ensure!(
                read(l, id)? == z.last,
                "Zone {id} was changed by another controller"
            );
        }
        for (&id, z) in &mut self.zones {
            let value = target(z);
            if value == z.last {
                continue;
            }
            let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
            cmd::BRIGHTNESS.write_on(l, tx, 3, &[0, id, value])?;
            z.last = value;
            ensure!(
                read(l, id)? == value,
                "Brightness did not read back on zone {id}"
            );
        }
        Ok(())
    }
    fn restore(mut self, l: &mut Link) -> Result<()> {
        if self.zones.values().all(|z| z.last == z.base) {
            return Ok(());
        }
        // Restore unaffected zones even if another controller owns one now.
        let mut result = Ok(());
        for (id, zone) in std::mem::take(&mut self.zones) {
            if zone.last == zone.base {
                continue;
            }
            self.zones.insert(id, zone);
            if let Err(e) = self.change(l, 100) {
                result = Err(e)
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
        scope: crate::brightness::Scope<'_>,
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
        let mut base = Vec::new();
        for &id in &ids {
            let raw = read(l, id)?;
            let n = if let Some(r) = rule.as_ref()
                && let Some(z) = r.zones.get(&id)
            {
                ensure!(
                    r.slot == slot && z.last == raw,
                    "The active lighting rule changed"
                );
                z.base
            } else {
                raw
            };
            base.push((id, n));
        }
        let result = memory.adjust(scope, None, &base, |id, before, next| {
            ensure!(l.slot()? == slot, "Mouse profile changed");
            let scale = rule
                .as_ref()
                .filter(|r| r.zones.contains_key(&id))
                .map_or(100, |r| r.scale);
            let dim = |v| ((u16::from(v) * u16::from(scale) + 50) / 100) as u8;
            let current = read(l, id)?;
            let wanted = dim(next);
            ensure!(
                current == dim(before) || current == wanted,
                "Brightness changed in another app"
            );
            if current != wanted {
                let tx = if id == DOCK_ZONE { BASE } else { MOUSE };
                let sent = cmd::BRIGHTNESS.write_on(l, tx, 3, &[0, id, wanted]);
                let readback = read(l, id);
                if !matches!(readback,Ok(raw) if raw==wanted) {
                    sent?;
                    readback?;
                    anyhow::bail!("Zone {id} did not confirm the new level");
                }
            }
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
        self.active
            .get(&target)
            .is_some_and(|rule| rule.scale != 100 || rule.zones.values().any(|z| z.base != z.last))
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
        if self.active.is_empty() {
            activity::stop();
            self.pointer = None;
            self.moved = None;
        }
        if let Some(rule) = rule {
            rule.restore(l)?
        }
        Ok(())
    }
    pub fn stop_all(&mut self, l: &mut Link) {
        for t in [Target::Mouse, Target::Dock] {
            let _ = self.stop(l, t);
        }
    }
    // Check host capabilities before persistent changes. Do not retain a
    // display listener or a baseline sampled before the old scene is stopped.
    pub fn preflight(&self, l: &mut Link, p: &Profile) -> Result<()> {
        let result = self.prepare(l, p);
        if self.active.is_empty() && p.options.enabled(p.target) {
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
        if p.target == Target::Dock || l.slot().and_then(|slot| l.smart_dim(slot)).is_ok() {
            options.dim = false;
        }
        if !options.enabled(p.target) {
            return Ok(None);
        }
        let mut zones = BTreeMap::new();
        for &id in p.lights.keys() {
            if (id == DOCK_ZONE) != (p.target == Target::Dock) {
                continue;
            }
            let base = read(l, id)?;
            zones.insert(id, Zone { base, last: base });
        }
        ensure!(!zones.is_empty(), "No live lighting zones were readable");
        let slot = l.slot()?;
        let a = activity::sample();
        if options.idle && a.idle.is_none() || options.dim && a.pointer.is_none() {
            if self.active.is_empty() {
                activity::stop()
            }
            anyhow::bail!("Idle or pointer state unavailable in this desktop session");
        }
        Ok(Some(Rule {
            scale: 100,
            options,
            slot,
            zones,
        }))
    }
    pub fn tick(
        &mut self,
        l: &mut Link,
        before_dim: impl FnMut(&mut Link, Target) -> Result<()>,
    ) -> Result<()> {
        if self.active.is_empty() {
            return Ok(());
        }
        self.update(l, activity::sample(), before_dim)
    }
    fn update(
        &mut self,
        l: &mut Link,
        a: Activity,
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
        for (&target, r) in &mut self.active {
            let percent = r.options.percent_for(a, moving);
            if r.options.display && a.display_off.is_none() {
                self.stop(l, target)?;
                anyhow::bail!("Display status is unavailable in this desktop session");
            }
            // Return the game's temporary color before changing brightness.
            // Otherwise the ownership check on exit would see our own dim
            // as another controller taking over and strand the game color.
            if percent != 100 && r.scale == 100 {
                before_dim(l, target)?;
            }
            if let Err(e) = r.change(l, percent) {
                let _ = self.stop(l, target);
                return Err(e).context("Lighting stopped. Check the current brightness");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                slot: 1,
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
            lighting.update(&mut link, state, |l, t| live.stop_game(l, t))?;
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
                slot: 1,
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
            rule.change(&mut link, 25).unwrap();
            assert_eq!(read(&mut link, id).unwrap(), 25);
            assert_eq!(
                cmd::BRIGHTNESS.read_on(&mut link, tx, 3, &[1, id]).unwrap(),
                [1, id, 100]
            );
            rule.change(&mut link, 0).unwrap();
            rule.restore(&mut link).unwrap();
            assert_eq!(read(&mut link, id).unwrap(), 100);
        }
        let mut rule = Rule {
            scale: 100,
            slot: 1,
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
        rule.change(&mut link, 50).unwrap();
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

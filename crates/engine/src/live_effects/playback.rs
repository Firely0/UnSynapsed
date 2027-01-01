//! Temporary scenes own only the live selector. Restore also checks the
//! program token, slot, color and raw brightness, including on game exit.
use super::*;
use crate::studio::Output;
impl LiveEffects {
    /// Release the screen before any fallible hardware cleanup. A stale
    /// Stop only ever reaches players with its own token and destination.
    pub fn interrupt_ambient(&mut self, token: Option<u64>, only: Option<Target>) {
        for (&target, (owner, scene)) in &mut self.previews {
            if only.is_none_or(|t| t == target) && token.is_none_or(|t| t == *owner) {
                scene.interrupt_ambient();
            }
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn has_ambient(&self) -> bool {
        self.previews
            .values()
            .any(|(_, scene)| scene.screen.is_some())
    }
    #[cfg(target_os = "linux")]
    pub fn take_ambient_warning(&mut self) -> Option<anyhow::Error> {
        self.previews
            .values_mut()
            .find_map(|(_, scene)| scene.screen.as_mut()?.1.take_warning())
    }
    pub fn tokens(&self) -> BTreeMap<Target, u64> {
        self.previews.iter().map(|(&t, (id, _))| (t, *id)).collect()
    }
    pub fn stop_preview(&mut self, l: &mut Link, token: Option<u64>) -> Result<()> {
        self.stop_targets(l, token, None)
    }
    pub fn stop_targets(
        &mut self,
        l: &mut Link,
        token: Option<u64>,
        only: Option<Target>,
    ) -> Result<()> {
        self.interrupt_ambient(token, only);
        self.invalidate();
        let mut result = Ok(());
        for target in [Target::Mouse, Target::Dock] {
            if only.is_none_or(|t| t == target)
                && self
                    .previews
                    .get(&target)
                    .is_some_and(|(key, _)| token.is_none_or(|t| t == *key))
                && let Some((_, scene)) = self.previews.remove(&target)
                && let Err(e) = scene.restore(l)
            {
                // The underlying paused animation no longer owns this target.
                self.scenes.remove(&target);
                result = Err(e);
            }
        }
        result
    }
    pub fn preview(&mut self, l: &mut Link, request: Request, battery: Option<u8>) -> Result<()> {
        self.preview_on(l, request, battery, None)
    }
    /// A startup grant names one hardware profile. Check that full identity
    /// both before the first live write and on subsequent device checks.
    pub fn preview_on(
        &mut self,
        l: &mut Link,
        request: Request,
        battery: Option<u8>,
        startup: Option<Slot>,
    ) -> Result<()> {
        ensure!(
            !request.targets.values().any(Program::screen)
                && (startup.is_none()
                    || (request.replacing.is_empty()
                        && request.targets.len() == 1
                        && request.targets.iter().all(|(&target, program)| {
                            program.startup_safe(if target == Target::Dock {
                                Output::Dock
                            } else {
                                Output::Mouse
                            })
                        }))),
            "The selected scene is unavailable on this device."
        );
        self.preview_checked(l, request, battery, startup, &mut AmbientBatch::default())
    }
    /// Check the request before the first member of a mixed group starts.
    /// Slot, pairing and zone ownership are checked again on the live link.
    pub fn check_preview(&self, l: &Link, request: &Request) -> Result<()> {
        ensure!(
            request.token != 0 && !request.targets.is_empty() && l.pid == request.pid,
            "The lighting target changed."
        );
        let connection = ROUTES
            .iter()
            .find(|r| r.id == l.pid)
            .context("Unknown lighting connection")?;
        for (&target, program) in &request.targets {
            program.require_live_buttons()?;
            if matches!(program, Program::Layers(t) if t.button_triggered()) {
                let arrival = crate::catalog::scenes::lighting_arrival(connection.pid)
                    .context("Lighting connection changed")?;
                game::check(l, l.pid, Some(arrival))?;
            }
            let previous = self.previews.get(&target);
            ensure!(
                previous.map(|r| &r.0) == request.replacing.get(&target)
                    && previous
                        .is_none_or(|(token, s)| *token != request.token && s.slot == request.slot),
                "The playing scene changed. Choose the scene again."
            );
            let dock = target == Target::Dock;
            ensure!(
                (target == Target::Mouse || dock && connection.paired().is_some())
                    && (!program.screen()
                        || (request.slot != 0 && !self.games.contains_key(&target)))
                    && program.supports(dock),
                "The selected scene is unavailable on this device."
            );
        }
        Ok(())
    }
    pub fn preview_in(
        &mut self,
        l: &mut Link,
        request: Request,
        battery: Option<u8>,
        batch: &mut AmbientBatch,
    ) -> Result<()> {
        self.preview_checked(l, request, battery, None, batch)
    }
    fn preview_checked(
        &mut self,
        l: &mut Link,
        request: Request,
        battery: Option<u8>,
        startup: Option<Slot>,
        batch: &mut AmbientBatch,
    ) -> Result<()> {
        self.check_preview(l, &request)?;
        for &target in request.targets.keys() {
            self.interrupt_ambient(None, Some(target));
        }
        let slot = self.handoff_slot(l)?;
        ensure!(
            slot == request.slot,
            "The profile changed. Choose the scene again."
        );
        let mut prepared = BTreeMap::new();
        for (target, program) in request.targets {
            // Explicit Studio tuning needs timed colors. The normal preset
            // stays native, and profile/zone programs never enter this path.
            let program = match program {
                Program::Preset(light) if !light.playback.is_default() => {
                    Program::Layers(light.preset_timeline().context("Invalid lighting scene")?)
                }
                other => other,
            };
            let owner = Scene::player(l, target)?;
            if let Some(current) = owner.dock {
                self.check_dock(&current)?;
            }
            let previous = self.previews.get(&target);
            let slot_key = if let Some((_, prior)) = previous {
                prior.check_slot(l, slot, true)?;
                prior.key().cloned().or_else(|| startup.clone())
            } else {
                startup.clone()
            };
            let screen = program.screen();
            let dock = target == Target::Dock;
            let ids = if dock {
                vec![DOCK_ZONE]
            } else {
                route(l.pid).model.zones.iter().map(|v| v.0).collect()
            };
            let mut zones = BTreeMap::new();
            for id in ids {
                let effect = match &program {
                    Program::Preset(light) => *light,
                    Program::Zones(lights) => match lights.get(&id) {
                        Some(light) => *light,
                        None => continue,
                    },
                    Program::Catalog(_) => anyhow::bail!("Choose a matching lighting profile"),
                    Program::Layers(t) if t.uses(id) => Light::for_zone(id),
                    Program::Layers(_) => continue,
                };
                let (original, raw_level) = l.read_light_raw(id, 0).context(
                    "Unable to back up the live effect. Select a supported quick effect first.",
                )?;
                // For an overlapping zone the current output belongs to our
                // previous scene. Carry through the actual restore point.
                let (saved, saved_raw) =
                    if let Some(old) = previous.and_then(|(_, s)| s.zones.get(&id)) {
                        ensure!(
                            old.last.matches_device(&original) && old.last_raw == raw_level,
                            "Zone {id} changed in another controller"
                        );
                        (old.original, old.raw_level)
                    } else {
                        if screen
                            && let Some(scene) = self.scenes.get(&target)
                            && let Some(old) = scene.zones.get(&id)
                        {
                            ensure!(
                                scene.slot == slot
                                    && old.last.matches_device(&original)
                                    && old.last_raw == raw_level,
                                "Zone {id} changed in another controller"
                            );
                        }
                        (original, raw_level)
                    };
                if screen {
                    if original.disabled || original.effect == 0 || raw_level == 0 {
                        // Dropping a replaced scene must not turn a dark zone
                        // back on. Stop that scene separately if it owns one.
                        ensure!(
                            saved.matches_device(&original) && saved_raw == raw_level,
                            "Another lighting session is active"
                        );
                        continue;
                    }
                    if saved.disabled || saved.effect == 0 || saved_raw == 0 {
                        // An earlier preview temporarily lit this zone.
                        // Let it restore the original off state instead.
                        continue;
                    }
                }
                zones.insert(
                    id,
                    Zone {
                        effect,
                        original: saved,
                        raw_level: saved_raw,
                        last: original,
                        last_raw: raw_level,
                    },
                );
            }
            ensure!(!screen || !zones.is_empty(), "All lighting zones are off");
            ensure!(
                !zones.is_empty()
                    && !matches!(&program, Program::Zones(values) if zones.len() != values.len()),
                "Select at least one zone on this device."
            );
            let meter = program.audio().then(meter::open).transpose()?;
            prepared.insert(
                target,
                Scene {
                    owner: Some(owner),
                    slot,
                    slot_key,
                    start: request.start,
                    program: Some(program),
                    screen: screen.then(|| (request.token, ambient::Ambient::default())),
                    meter,
                    zones,
                },
            );
        }
        // All endpoints, audio access, colors and originals are checked before
        // the first live write. A failed second target also releases the first.
        for (target, mut scene) in prepared {
            let result = (|| {
                if let Some((_, mut prior)) = self.previews.remove(&target) {
                    prior.zones.retain(|id, _| !scene.zones.contains_key(id));
                    if !prior.zones.is_empty()
                        && let Err(e) = prior.restore(l)
                    {
                        self.scenes.remove(&target);
                        return Err(e);
                    }
                }
                l.verify()?;
                let active = l.slot()?;
                scene.frame_in(l, battery, active, true, batch)
            })();
            if let Err(e) = result {
                self.interrupt_ambient(Some(request.token), None);
                let first = scene.restore(l);
                let others = self.stop_preview(l, Some(request.token));
                if first.is_err() {
                    self.scenes.remove(&target);
                }
                if first.is_err() || others.is_err() {
                    return Err(e).context("Scene interrupted. Check lighting before retrying");
                }
                return Err(e);
            }
            self.previews.insert(target, (request.token, scene));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{Kind, Layer, Timeline};
    #[test]
    fn tuned_quick_effects_use_live_colors_and_restore_mouse_and_dock() -> Result<()> {
        let mut link = LiveEffects::lit_mock()?;
        let slot = link.slot()?;
        let ids = [route(link.pid).model.zones[0].0, DOCK_ZONE];
        let original = ids.map(|id| link.read_light_raw(id, 0).unwrap());
        let stored = ids.map(|id| link.read_light_raw(id, slot).unwrap());
        let mut live = LiveEffects::default();
        let preset = |effect, fps| {
            Program::Preset(Light {
                effect,
                playback: crate::studio::Playback {
                    fps,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        let request = Request {
            pid: link.pid,
            slot,
            token: 57,
            start: Instant::now(),
            replacing: BTreeMap::new(),
            targets: [
                (Target::Mouse, preset(3, 30)),
                (Target::Dock, preset(6, 15)),
            ]
            .into(),
        };
        live.preview(&mut link, request, None)?;
        assert!(live.animated());
        assert_eq!(
            live.frame_interval(),
            crate::studio::ambient::Rate::new(15).interval()
        );
        for id in ids {
            assert_eq!(link.read_light(id, 0)?.effect, 1);
        }
        live.stop_preview(&mut link, Some(57))?;
        assert!(!live.animated());
        assert_eq!(ids.map(|id| link.read_light_raw(id, 0).unwrap()), original);
        assert_eq!(ids.map(|id| link.read_light_raw(id, slot).unwrap()), stored);
        Ok(())
    }

    #[test]
    fn linked_profile_lighting_is_zone_scoped_reversible_and_never_stored() -> Result<()> {
        let mut l = LiveEffects::lit_mock()?;
        let mut live = LiveEffects::default();
        let slot = l.slot()?;
        let zones = route(l.pid).model.zones;
        let first = zones[0].0;
        let second = zones[1].0;
        let ids = [first, second, DOCK_ZONE];
        let old = ids.map(|id| l.read_light_raw(id, 0).unwrap());
        let stored = ids.map(|id| l.read_light_raw(id, slot).unwrap());
        let red = Light {
            effect: 1,
            level: 20,
            rgb: [255, 0, 0],
            ..Default::default()
        };
        let blue = Light {
            level: 30,
            rgb: [0, 0, 255],
            ..red
        };
        let program = |id, light| Program::Zones([(id, light)].into());
        let request = Request {
            pid: l.pid,
            slot,
            token: 1,
            start: Instant::now(),
            replacing: BTreeMap::new(),
            targets: [
                (Target::Mouse, program(first, red)),
                (Target::Dock, program(DOCK_ZONE, blue)),
            ]
            .into(),
        };
        for bad in [
            program(250, red),
            program(DOCK_ZONE, red),
            program(first, Light { effect: 10, ..red }),
        ] {
            let mut malformed = request.clone();
            malformed.targets.insert(Target::Mouse, bad);
            assert!(live.preview(&mut l, malformed, None).is_err());
            assert_eq!(ids.map(|id| l.read_light_raw(id, 0).unwrap()), old);
        }
        live.preview(&mut l, request, None)?;
        assert!(red.matches_device(&l.read_light(first, 0)?));
        assert_eq!(l.read_light_raw(second, 0)?, old[1]);
        assert!(blue.matches_device(&l.read_light(DOCK_ZONE, 0)?));
        let mut turns = crate::brightness::Turns::default();
        let mut memory = crate::brightness::Memory::default();
        turns.push(crate::catalog::backlight::Action::Toggle);
        let scope = crate::brightness::Scope {
            pid: l.pid,
            slot: Some(slot),
            turns: &turns,
            origin: Default::default(),
        };
        live.brightness(&mut l, Target::Mouse, None, scope, &mut memory)?;
        assert_eq!(l.read_light_raw(first, 0)?.1, 0);
        live.brightness(&mut l, Target::Mouse, None, scope, &mut memory)?;
        assert!(red.matches_device(&l.read_light(first, 0)?));
        live.stop_targets(&mut l, Some(1), Some(Target::Mouse))?;
        assert!(blue.matches_device(&l.read_light(DOCK_ZONE, 0)?));
        live.stop_preview(&mut l, Some(1))?;
        assert_eq!(ids.map(|id| l.read_light_raw(id, 0).unwrap()), old);
        assert_eq!(ids.map(|id| l.read_light_raw(id, slot).unwrap()), stored);
        Ok(())
    }
    #[test]
    fn game_overlays_leave_saved_profile_and_raw_brightness_alone_and_restore_independently()
    -> Result<()> {
        use crate::chroma::{Kind as Device, fixture};
        let mut link = LiveEffects::lit_mock()?;
        let slot = link.slot()?;
        let zone = route(link.pid).model.zones[0].0;
        let mouse = link.read_light_raw(zone, 0)?;
        let dock = link.read_light_raw(DOCK_ZONE, 0)?;
        let saved = link.read_light_raw(zone, slot)?;
        let mut live = LiveEffects::default();
        let body = serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}});
        for (target, device) in [(Target::Mouse, Device::Mouse), (Target::Dock, Device::Link)] {
            live.game(
                &mut link,
                target,
                slot,
                &fixture(device, body.clone()),
                true,
            )?;
        }
        live.tick(&mut link, None, &Default::default())?;
        assert!(live.tokens().is_empty());
        for (id, raw) in [(zone, mouse.1), (DOCK_ZONE, dock.1)] {
            let (actual, level) = link.read_light_raw(id, 0)?;
            assert_eq!(actual.rgb, [0x56, 0x34, 0x12]);
            assert_eq!(level, raw);
        }
        assert_eq!(link.read_light_raw(zone, slot)?, saved);
        live.end_games(&mut link, &[Output::Dock].into())?;
        assert_eq!(link.read_light_raw(zone, 0)?, mouse);
        assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?.0.rgb, [0x56, 0x34, 0x12]);
        live.end_games(&mut link, &Default::default())?;
        assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?, dock);
        assert_eq!(link.read_light_raw(zone, slot)?, saved);
        assert!(!live.animated());
        Ok(())
    }
    #[test]
    fn synchronized_scene_only_changes_live_colors_and_stale_stop_is_harmless() {
        let mut l = crate::simulation::mock(false);
        let mut live = LiveEffects::default();
        let old = l.read_light_raw(DOCK_ZONE, 0).unwrap();
        let saved = l.read_light_raw(DOCK_ZONE, 1).unwrap();
        let v = route(l.pid).model.zones[0].0;
        let mouse = l.read_light_raw(v, 0).unwrap();
        let scene = Program::Layers(Timeline {
            layers: vec![Layer::new(Kind::Static, 4000)],
            ..Default::default()
        });
        let req = Request {
            pid: l.pid,
            slot: l.slot().unwrap(),
            token: 4,
            replacing: BTreeMap::new(),
            start: Instant::now(),
            targets: BTreeMap::from([(Target::Mouse, scene.clone()), (Target::Dock, scene)]),
        };
        live.preview(&mut l, req, None).unwrap();
        let mut turns = crate::brightness::Turns::default();
        let mut memory = crate::brightness::Memory::default();
        turns.push(crate::catalog::backlight::Action::Toggle);
        let scope = crate::brightness::Scope {
            pid: l.pid,
            slot: Some(l.slot().unwrap()),
            turns: &turns,
            origin: Default::default(),
        };
        let on = l.read_light_raw(DOCK_ZONE, 0).unwrap();
        assert_eq!(
            live.brightness(&mut l, Target::Dock, None, scope, &mut memory)
                .unwrap(),
            Some(0)
        );
        assert_eq!(l.read_light_raw(DOCK_ZONE, 0).unwrap().1, 0);
        live.brightness(&mut l, Target::Dock, None, scope, &mut memory)
            .unwrap();
        assert_eq!(l.read_light_raw(DOCK_ZONE, 0).unwrap(), on);
        assert_eq!(l.read_light(DOCK_ZONE, 0).unwrap().rgb, [68, 240, 30]);
        assert_eq!(l.read_light(v, 0).unwrap().rgb, [68, 240, 30]);
        live.stop_preview(&mut l, Some(3)).unwrap();
        assert_eq!(
            live.tokens(),
            BTreeMap::from([(Target::Dock, 4), (Target::Mouse, 4)])
        );
        let switch = Request {
            pid: l.pid,
            slot: l.slot().unwrap(),
            token: 5,
            start: Instant::now(),
            replacing: BTreeMap::from([(Target::Mouse, 4)]),
            targets: BTreeMap::from([(
                Target::Mouse,
                Program::Preset(Light {
                    effect: 1,
                    rgb: [23, 30, 180],
                    ..Default::default()
                }),
            )]),
        };
        live.preview(&mut l, switch.clone(), None).unwrap();
        assert!(live.preview(&mut l, switch, None).is_err());
        assert_eq!(l.read_light(v, 0).unwrap().rgb, [23, 30, 180]);
        assert_eq!(l.read_light(DOCK_ZONE, 0).unwrap().rgb, [68, 240, 30]);
        live.stop_preview(&mut l, Some(5)).unwrap();
        assert_eq!(l.read_light_raw(v, 0).unwrap(), mouse);
        assert_eq!(live.tokens(), BTreeMap::from([(Target::Dock, 4)]));
        live.stop_preview(&mut l, Some(4)).unwrap();
        assert_eq!(l.read_light_raw(DOCK_ZONE, 0).unwrap(), old);
        assert_eq!(l.read_light_raw(v, 0).unwrap(), mouse);
        assert_eq!(l.read_light_raw(DOCK_ZONE, 1).unwrap(), saved);
    }
    #[test]
    fn game_presets_restore_the_previous_live_animation_and_respect_external_changes() {
        let mut l = crate::simulation::mock(false);
        let mut live = LiveEffects::default();
        let p = Profile {
            target: Target::Dock,
            lights: BTreeMap::from([(
                DOCK_ZONE,
                Light {
                    effect: 7,
                    ..Light::default()
                },
            )]),
            ..Default::default()
        };
        live.start(&mut l, &p, Some(3)).unwrap();
        let req = Request {
            pid: l.pid,
            slot: l.slot().unwrap(),
            token: 43,
            replacing: BTreeMap::new(),
            start: Instant::now(),
            targets: BTreeMap::from([(
                Target::Dock,
                Program::Preset(Light {
                    effect: 1,
                    ..Default::default()
                }),
            )]),
        };
        live.preview(&mut l, req.clone(), Some(3)).unwrap();
        live.stop_preview(&mut l, Some(43)).unwrap();
        assert_eq!(l.read_light(DOCK_ZONE, 0).unwrap().rgb, [255, 0, 0]);
        live.preview(&mut l, req, Some(3)).unwrap();
        cmd::BRIGHTNESS
            .write_on(&mut l, BASE, 3, &[0, DOCK_ZONE, 0])
            .unwrap();
        assert!(live.stop_preview(&mut l, Some(43)).is_err());
        assert!(live.scenes.is_empty());
        assert_eq!(l.read_light_raw(DOCK_ZONE, 0).unwrap().1, 0);
    }
}

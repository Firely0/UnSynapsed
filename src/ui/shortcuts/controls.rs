//! A control row can activate an existing hardware slot or local scene.
//! Never create a slot, assign a key or upload a missing macro from playback.
use super::*;
use crate::bindings::switch::{Action, scene_revision};
use crate::{catalog::units::Unit, studio::Output};
use anyhow::{Context as _, Result, bail, ensure};
use std::time::Instant;
#[cfg(test)]
mod arrivals;

// Keep the logical connection ID and its physical arrival together. A
// receiver child uses the receiver's Unit. A slot is intentionally absent:
// an earlier step can change it before a later Navigate or Lighting row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Connection {
    pid: u16,
    unit: Unit,
}

// Inventory replies can overtake queued shortcut and stand events. Record
// when each unambiguous output became available, independently of its peers.
#[derive(Default)]
pub(super) struct Arrivals(BTreeMap<Output, (Connection, Instant)>);

impl Arrivals {
    fn observe(&mut self, devices: Devices, now: Instant) {
        self.0
            .retain(|key, (unit, _)| devices.units.get(key) == Some(&Some(*unit)));
        for (key, unit) in devices.units {
            if let Some(unit) = unit {
                self.0.entry(key).or_insert((unit, now));
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Devices {
    units: BTreeMap<Output, Option<Connection>>,
    pressed: Option<Instant>,
}

impl Devices {
    fn capture(app: &App) -> Self {
        let mut devices = Self::default();
        let hw = &app.hardware;
        if hw.inventory_failed() {
            return devices;
        }
        for &pid in &hw.connected {
            let Some(p) = PRODUCTS
                .get(&pid)
                .filter(|p| !p.dedicated() && p.variant != "Shared")
            else {
                continue;
            };
            // A model-only row cannot choose between two live connections.
            devices
                .units
                .entry(Output::Product(p.model))
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| hw.arrival(pid).map(|unit| Connection { pid, unit }));
        }
        if app.online
            && hw.connected.contains(&app.pid)
            && let Some(unit) = hw.arrival(app.pid)
            && (route(app.pid).paired().is_none() || hw.paired_routes.contains(&app.pid))
        {
            let connection = Connection { pid: app.pid, unit };
            devices.units.insert(Output::Mouse, Some(connection));
            if route(app.pid).paired().is_some() {
                devices.units.insert(Output::Dock, Some(connection));
            }
        }
        devices
    }

    pub(super) fn for_press(app: &App, at: Instant) -> Self {
        Self {
            pressed: Some(at),
            ..Self::capture(app)
        }
    }

    pub(super) fn accepts(&self, app: &App, target: Output) -> bool {
        let Some(Some(unit)) = self.units.get(&target) else {
            return false;
        };
        self.pressed.is_none_or(|at| {
            app.shortcuts
                .arrivals
                .0
                .get(&target)
                .is_some_and(|(current, since)| current == unit && *since < at)
        }) && Self::capture(app).units.get(&target) == Some(&Some(*unit))
    }
}

impl State {
    pub(in crate::ui) fn forget_shortcut_input(&mut self, pid: u16) {
        self.arrivals
            .0
            .retain(|_, (c, _)| c.pid != pid && c.unit.pid != pid);
    }

    pub(in crate::ui) fn finish_device_step(&mut self, id: RequestId, r: &Reply) {
        let Some((_, request)) = self.device_step.take_if(|(expected, _)| *expected == id) else {
            return;
        };
        let result = match r {
            Reply::Switched(Ok(_)) if !request.action.lighting() => Ok(()),
            Reply::Scene(Ok(())) if request.action.lighting() => Ok(()),
            Reply::Switched(Err(e)) | Reply::Scene(Err(e)) | Reply::Error(e) => {
                Err(anyhow::anyhow!("{e}"))
            }
            _ => Err(anyhow::anyhow!("Device did not confirm this macro action.")),
        };
        request.complete(result);
    }
}

impl App {
    pub(in crate::ui) fn refresh_shortcut_inputs(&mut self) {
        let devices = Devices::capture(self);
        self.shortcuts.arrivals.observe(devices, Instant::now());
    }

    // Bind at the original press, before an item can wait in the queue.
    // A nested macro may also contain a device row. Plain taps need no map.
    pub(super) fn macro_devices(&self, name: &str, at: Instant) -> Devices {
        if self
            .library
            .macros
            .iter()
            .find(|m| m.name == name)
            .is_some_and(|m| {
                m.steps
                    .iter()
                    .any(|s| matches!(s, Step::Switch(_) | Step::Macro(_)))
            })
        {
            Devices::for_press(self, at)
        } else {
            Devices::default()
        }
    }

    pub(super) fn perform_macro_control(
        &mut self,
        r: playback::controls::Request,
        session: &playback::Session,
    ) {
        if self.hardware.lighting_disabled && r.action.lighting()
            || matches!(&r.action, Action::Lighting{target,..} if self.output_paused(*target))
        {
            r.complete(Ok(()));
            return;
        }
        if let Action::Local(local) = &r.action {
            let result = self.run_local_macro(local, session);
            r.complete(result);
            return;
        }
        match self.issue_macro_control(&r.action, session.target.active()) {
            Ok(id) => self.shortcuts.device_step = Some((id, r)),
            Err(e) => r.complete(Err(e)),
        }
    }
    pub(super) fn checked_macro_scene(
        &self,
        target: crate::studio::Output,
        name: &str,
        revision: [u8; 32],
    ) -> Result<crate::studio::Program> {
        self.checked_switch_scene(&self.shortcuts.devices, target, name, revision)
    }
    pub(super) fn checked_switch_scene(
        &self,
        devices: &Devices,
        target: Output,
        name: &str,
        revision: [u8; 32],
    ) -> Result<crate::studio::Program> {
        let scene = self
            .room_scenes()
            .remove(name)
            .context("The selected lighting scene was removed.")?;
        ensure!(
            self.can_play_target(target) && self.scene_supported(&scene, target),
            "Connect the selected lighting device first."
        );
        ensure!(
            devices.accepts(self, target),
            "Lighting target changed. Refresh the device"
        );
        ensure!(
            scene_revision(&scene)? == revision,
            "The lighting scene changed. Select it again in Macro."
        );
        Ok(scene)
    }
    fn issue_macro_control(&mut self, action: &Action, focused: bool) -> Result<RequestId> {
        ensure!(
            focused && !self.closing && !self.stopped,
            "The target application changed."
        );
        ensure!(
            self.scene_ready()
                && self.shortcuts.device_step.is_none()
                && !self.assignment_pending()
                && self.recorder.is_none()
                && !self.macro_update_open()
                && !self.import_modal()
                && self.profile_removal.is_none()
                && self.profile_name.is_none()
                && !self.updates.modal(),
            "Finish the current device change before running this macro."
        );
        action.validate()?;
        let choice = match action {
            Action::Choose { .. } | Action::Local(_) => bail!("Choose a local target first."),
            Action::Lighting {
                target,
                name,
                revision,
            } => {
                let scene = self.checked_macro_scene(*target, name, *revision)?;
                self.start_scene(name.clone(), [(*target, scene)].into(), false);
                return self.pending.context("Cannot start this scene right now.");
            }
            Action::Profile {
                model,
                slot,
                bluetooth,
                name,
                scene,
            } => {
                // Check the scene before issuing the first request as well as
                // when the player comes back with the confirmed profile.
                if let Some(s) = scene
                    && !self.output_paused(s.target)
                {
                    self.checked_macro_scene(s.target, &s.name, s.revision)?;
                }
                let mut choices = self.stored_choices().into_iter().filter(|p| {
                    p.model == *model
                        && p.name == *name
                        && p.macro_slot(&self.library) == Some((slot, *bluetooth))
                });
                let found = choices
                    .next()
                    .context("The selected onboard profile changed or the device is offline.")?;
                ensure!(
                    choices.next().is_none(),
                    "The onboard profile is ambiguous."
                );
                found
            }
            Action::Navigate {
                model,
                backward,
                wrap,
            } => {
                let choices = self
                    .stored_choices()
                    .into_iter()
                    .filter(|s| s.model == *model)
                    .collect::<Vec<_>>();
                let first = choices
                    .first()
                    .context("Store profiles on the connected device first.")?;
                let active = if *model == WIRED {
                    self.current_mouse_slot()
                } else {
                    self.switching.identities.get(&first.pid).cloned()
                }
                .context("Refresh the active onboard profile first.")?;
                navigate(&choices, active, *backward, *wrap)?
            }
        };
        ensure!(
            self.shortcuts
                .devices
                .accepts(self, Output::model(choice.model)),
            "The profile or device changed. Choose a stored profile again."
        );
        self.games.manual(choice.model);
        self.begin_switch(choice);
        self.pending.context("The profile could not be switched.")
    }
}
fn navigate(
    choices: &[switching::Selection],
    active: Slot,
    backward: bool,
    wrap: bool,
) -> Result<switching::Selection> {
    let id = active.id;
    let selection = switching::relative(choices, active, backward)
        .context("Select a linked profile and store at least two profiles first.")?;
    ensure!(
        wrap || (selection.slot.id < id) == backward,
        "No more profiles in this direction. Choose Cycle for wraparound."
    );
    Ok(selection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bluetooth_macro_choices_keep_the_saved_key_and_recheck_it_before_switching() -> Result<()> {
        use crate::{
            catalog::onboard,
            worker::profiles::{Active, Switched},
        };
        use unsynapsed_engine::simulation::{mock_with_inventory, with_library_root};

        let dir = tempfile::tempdir()?;
        with_library_root(dir.path(), || -> Result<()> {
            for pid in [0x00a9, 0x0092, 0x02f6] {
                let model = PRODUCTS[&pid].model;
                let mut app = App::workspace(&Context::default());
                let (worker, script) = Worker::scripted();
                app.worker = worker;
                app.test_desktop(&dir);
                let unit = Unit::paired(pid, b"paired");
                app.hardware.connected = vec![pid];
                app.hardware.arrivals.insert(pid, unit);
                let key = Slot {
                    id: 2,
                    label: "Original".into(),
                    identity: Some([2; 16]),
                };
                let set = app.library.products.entry(model).or_default();
                set.onboard.insert(2, "Default".into());
                let number = Slot::named(2, "Profile 2");
                set.stored_slots.insert(2, number.clone());
                let item = app.stored_choices().remove(0);
                assert_eq!(item.slot, number);
                assert!(item.macro_slot(&app.library).is_none());
                let replace = |app: &mut App, key: Slot| {
                    app.library
                        .products
                        .get_mut(&model)
                        .unwrap()
                        .stored_slots
                        .insert(2, key);
                };
                replace(&mut app, key.clone());
                let (slot, bluetooth) = item.macro_slot(&app.library).unwrap();
                assert_eq!((slot, bluetooth), (&key, Some(pid)));
                let profile = |slot, bluetooth| Action::Profile {
                    model,
                    name: "Default".into(),
                    slot,
                    bluetooth,
                    scene: None,
                };
                let action = profile(slot.clone(), bluetooth);
                app.shortcuts.devices = Devices::capture(&app);
                for previous in [number.clone(), key.clone()] {
                    // Old numbered rows and USB-only approvals require a new choice.
                    let old = profile(previous, None);
                    let saved = serde_json::to_string(&old)?;
                    assert!(!saved.contains("bluetooth"));
                    assert_eq!(serde_json::from_str::<Action>(&saved)?, old);
                    assert!(app.issue_macro_control(&old, true).is_err());
                }
                replace(
                    &mut app,
                    Slot {
                        identity: Some([9; 16]),
                        ..key.clone()
                    },
                );
                assert!(app.issue_macro_control(&action, true).is_err());
                assert!(script.next_request().is_none());
                replace(&mut app, key.clone());
                // The same saved bank cannot turn a BLE choice into a USB
                // action. Two connections must not choose a route by order.
                app.hardware.connected = vec![model];
                app.hardware
                    .arrivals
                    .insert(model, Unit::new(model, b"usb", 1));
                app.shortcuts.devices = Devices::capture(&app);
                assert!(app.issue_macro_control(&action, true).is_err());
                app.hardware.connected.push(pid);
                app.shortcuts.devices = Devices::capture(&app);
                assert!(app.issue_macro_control(&action, true).is_err());
                app.hardware.connected = vec![pid];
                app.shortcuts.devices = Devices::capture(&app);
                app.hardware
                    .arrivals
                    .insert(pid, Unit::paired(pid, b"other"));
                assert!(app.issue_macro_control(&action, true).is_err());
                assert!(script.next_request().is_none());
                app.hardware.arrivals.insert(pid, unit);
                let id = app.issue_macro_control(&action, true)?;
                let Some((sent, Job::Switch(ticket), arrival)) = script.next_request() else {
                    panic!("Expected one numbered switch")
                };
                assert_eq!(
                    (sent, arrival, ticket.target),
                    (id, Some(unit), number.clone())
                );
                let mut mock = mock_with_inventory();
                mock.pid = 0x00a7;
                let mut inv = onboard::inspect(&mut mock)?;
                inv.pid = pid;
                inv.active = 2;
                inv.slots.insert(2, number.label.clone());
                script.deliver(
                    Some(id),
                    Reply::Switched(Ok(Switched {
                        previous: Slot::named(1, "Profile 1"),
                        selected: number,
                        active: Active::Catalog(inv),
                        overlay: None,
                        warning: None,
                    })),
                );
                app.replies();
                assert_eq!(app.active_catalog_slot(pid), Some(2));
                assert_eq!(app.library.products[&model].stored_slots[&2], key);
                assert_eq!(item.macro_slot(&app.library), Some((&key, Some(pid))));
            }
            Ok(())
        })
    }

    #[test]
    fn saved_copy_remains_available_to_every_command_when_another_copy_is_active() -> Result<()> {
        for pid in [WIRED, 0x00a7, 0x0a74] {
            for route in ["macro", "shortcut", "tray"] {
                for replaced in [false, true] {
                    let ctx = Context::default();
                    let mut app = App::workspace(&ctx);
                    let (worker, script) = Worker::scripted();
                    app.worker = worker;
                    let unit = Unit::new(pid, b"copies", 1);
                    app.hardware.connected = vec![pid];
                    app.hardware.arrivals.insert(pid, unit);
                    let model = PRODUCTS[&pid].model;
                    let first = Slot::named(1, "Default");
                    let fourth = Slot {
                        id: 4,
                        label: "Work".into(),
                        identity: Some([4; 16]),
                    };
                    let aliases = [(1, "Work".into()), (4, "Work".into())].into();
                    let keys = [(1, first.clone()), (4, fourth.clone())].into();
                    if pid == WIRED {
                        app.online = true;
                        app.pid = pid;
                        app.snap.slot = 1;
                        app.library.profiles.push(Profile {
                            name: "Work".into(),
                            ..Default::default()
                        });
                        app.library.onboard = aliases;
                        app.library.stored_slots = keys;
                    } else {
                        let set = app.library.products.entry(model).or_default();
                        set.entries.insert("Work".into(), Default::default());
                        set.onboard = aliases;
                        set.stored_slots = keys;
                        app.switching.observe(pid, 1, Some(first));
                    }
                    let choices = app.stored_choices();
                    assert_eq!(choices.len(), 2, "{pid:04x}");
                    assert_eq!(choices[1].slot, fourth);
                    let destination = Destination::Profile {
                        model,
                        slot: fourth.clone(),
                        scene: None,
                    };
                    let label = app
                        .destinations()
                        .into_iter()
                        .find(|(d, _)| *d == destination)
                        .unwrap()
                        .1;
                    assert!(label.contains(&choices[1].stored_label()));
                    let item = app
                        .tray_items()
                        .into_iter()
                        .find(|i| i.action == crate::tray::Action::Stored(fourth.clone()))
                        .unwrap();
                    assert!(!item.checked && item.title == choices[1].stored_label());
                    if replaced {
                        let map = if pid == WIRED {
                            &mut app.library.stored_slots
                        } else {
                            &mut app.library.products.get_mut(&model).unwrap().stored_slots
                        };
                        map.get_mut(&4).unwrap().identity = Some([9; 16]);
                    }
                    match route {
                        "tray" => app.choose_tray_item(item),
                        "shortcut" => {
                            app.run_shortcut(
                                &ctx,
                                Chord { mods: 3, usage: 67 },
                                destination,
                                std::time::Instant::now(),
                                None,
                            );
                            app.poll_switches(&ctx);
                        }
                        _ => {
                            app.shortcuts.devices = Devices::capture(&app);
                            let action = Action::Profile {
                                model,
                                name: "Work".into(),
                                slot: fourth.clone(),
                                bluetooth: None,
                                scene: None,
                            };
                            assert_eq!(app.issue_macro_control(&action, true).is_ok(), !replaced);
                        }
                    }
                    if replaced {
                        assert!(script.next_request().is_none());
                    } else {
                        let Some((_, Job::Switch(ticket), _)) = script.next_request() else {
                            panic!("{pid:04x} {route}: {}", app.msg);
                        };
                        assert_eq!(ticket.target, fourth);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn delayed_navigation_follows_intentional_slots_but_not_a_new_receiver() -> Result<()> {
        use crate::pairing::DOCK_PRO;
        let mut app = App::workspace(&Context::default());
        let pid = 0x00a8; // Naga V2 Pro through Mouse Dock Pro
        let model = PRODUCTS[&pid].model;
        let output = Output::Product(model);
        app.hardware.connected = vec![DOCK_PRO, pid];
        app.hardware.radios.insert(pid, DOCK_PRO);
        let receiver = |n| Unit::new(DOCK_PRO, b"dock", n);
        app.hardware.arrivals.insert(DOCK_PRO, receiver(1));
        let profiles = app.library.products.entry(model).or_default();
        for (id, name) in [(1, "One"), (2, "Two")] {
            profiles.entries.insert(name.into(), Default::default());
            profiles.link_slot(id, None, name.into());
        }
        let action = Action::Navigate {
            model,
            backward: false,
            wrap: true,
        };
        app.library.macros = vec![
            Sequence {
                name: "Next".into(),
                steps: vec![Step::Delay(250), Step::Switch(Box::new(action.clone()))],
            },
            Sequence {
                name: "Nested".into(),
                steps: vec![Step::Macro("Next".into())],
            },
            Sequence {
                name: "Tap".into(),
                steps: vec![Step::Down(4), Step::Up(4)],
            },
        ];
        let choices = app.stored_choices();
        assert_eq!(choices.len(), 2);
        app.switching.observe(pid, 1, Some(choices[0].slot.clone()));
        app.refresh_shortcut_inputs();
        let at = Instant::now() + Duration::from_millis(1);
        app.shortcuts.devices = app.macro_devices("Nested", at);
        assert!(app.macro_devices("Tap", at).units.is_empty());
        assert!(app.macro_devices("Next", at).accepts(&app, output));
        // Advance the first row, then resolve the second against the new slot.
        app.switching.observe(pid, 2, Some(choices[1].slot.clone()));
        let active = app.switching.identities[&pid].clone();
        assert_eq!(navigate(&choices, active, false, true)?.slot.id, 1);
        assert!(app.shortcuts.devices.accepts(&app, output));
        app.hardware.arrivals.insert(DOCK_PRO, receiver(2));
        assert_eq!(
            app.issue_macro_control(&action, true)
                .unwrap_err()
                .to_string(),
            "The profile or device changed. Choose a stored profile again."
        );
        assert!(app.pending.is_none() && !app.switching_busy());
        // Restoring the original receiver elsewhere cannot authorize a direct USB route.
        app.hardware.arrivals.insert(DOCK_PRO, receiver(1));
        app.hardware.radios.clear();
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"direct", 1));
        assert!(!app.shortcuts.devices.accepts(&app, output));
        Ok(())
    }

    #[test]
    fn profile_and_lighting_steps_recheck_the_same_paired_mouse() -> Result<()> {
        let mut app = App::workspace(&Context::default());
        let dir = tempfile::tempdir()?;
        let scene = Light::default();
        let prefs = serde_json::json!({"scenes":{"Desk":scene}});
        std::fs::write(dir.path().join("desktop.json"), serde_json::to_vec(&prefs)?)?;
        app.test_desktop(&dir);
        app.online = true;
        app.pid = DOCK;
        app.snap.slot = 1;
        app.hardware.connected.push(DOCK);
        app.hardware.paired_routes.insert(DOCK);
        let dock = Unit::new(DOCK, b"desk", 1);
        app.hardware.arrivals.insert(DOCK, dock);
        app.shortcuts.devices = Devices::capture(&app);
        let revision = scene_revision(&crate::studio::Program::Preset(scene))?;
        for target in [Output::Mouse, Output::Dock] {
            app.checked_macro_scene(target, "Desk", revision)?;
        }
        // A slot change and an unrelated hotplug leave both targets intact.
        app.snap.slot = 2;
        app.hardware.connected.push(0x008f);
        app.hardware
            .arrivals
            .insert(0x008f, Unit::new(0x008f, b"other", 1));
        app.checked_macro_scene(Output::Mouse, "Desk", revision)?;
        app.hardware.paired_routes.clear();
        assert!(
            app.checked_macro_scene(Output::Dock, "Desk", revision)
                .is_err()
        );
        app.hardware.paired_routes.insert(DOCK);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"new", 1));
        let link = crate::bindings::switch::Scene {
            target: Output::Mouse,
            name: "Desk".into(),
            revision,
        };
        let profile = Action::Profile {
            model: WIRED,
            slot: Slot::named(2, "Work"),
            bluetooth: None,
            name: "Work".into(),
            scene: Some(link.clone()),
        };
        for action in [profile.clone(), link.action()] {
            assert_eq!(
                app.issue_macro_control(&action, true)
                    .unwrap_err()
                    .to_string(),
                "Lighting target changed. Refresh the device"
            );
            assert!(app.pending.is_none());
        }
        // Giving up the replacement dock skips its scene, but still
        // validates the slot. A stale assignment cannot bypass either check.
        let new = app.hardware.arrival(DOCK).unwrap();
        app.set_device_lighting(&[new.folder()].into());
        assert!(app.output_paused(Output::Dock) && app.output_paused(Output::Mouse));
        assert_eq!(
            app.issue_macro_control(&profile, true)
                .unwrap_err()
                .to_string(),
            "The selected onboard profile changed or the device is offline."
        );
        assert!(app.pending.is_none());
        Ok(())
    }

    #[test]
    fn macro_navigation_respects_boundaries_and_identity() -> Result<()> {
        let choices = [1, 3].map(|id| switching::Selection {
            pid: 7,
            model: 7,
            name: id.to_string(),
            slot: Slot::named(id, "linked"),
            origin: switching::Origin::Manual,
            from: None,
        });
        let a = choices[0].slot.clone();
        let b = choices[1].slot.clone();
        assert_eq!(navigate(&choices, a.clone(), false, false)?.slot, b);
        assert_eq!(navigate(&choices, b.clone(), false, true)?.slot, a);
        assert_eq!(navigate(&choices, a.clone(), true, true)?.slot, b);
        assert!(navigate(&choices, b, false, false).is_err());
        assert!(navigate(&choices, a, true, false).is_err());
        assert!(navigate(&choices, Slot::named(1, "other"), true, true).is_err());
        Ok(())
    }
}

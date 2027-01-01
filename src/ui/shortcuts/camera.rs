//! View shortcuts are explicit global keys only. A replacement unit,
//! profile switch or changed saved position retires queued key presses.
use super::*;
use crate::catalog::{
    Control, Value,
    camera::{Framing, Property, Views, shortcut::Action},
    units::Unit,
};
use std::time::Instant;

pub(super) const RECALL: &str = "This key changes the camera framing without starting a preview. Reassign it after editing the saved view.";

pub(super) fn title(action: &Action) -> String {
    format!(
        "{} · {} · {} {}",
        games::device_name(action.pid),
        action.profile,
        tr("Preset"),
        action.slot
    )
}

#[derive(Clone)]
pub(super) struct Registration {
    unit: Unit,
    action: Action,
    since: Instant,
}

impl App {
    fn camera_bank(&self, pid: u16) -> Option<(Unit, &str, Views)> {
        let h = &self.hardware;
        if !cfg!(any(windows, target_os = "linux"))
            || Framing::draft(pid).is_none()
            || self.catalog_preview(pid)
            || !h.connected.iter().copied().filter(|p| *p == pid).eq([pid])
            || h.radios.contains_key(&pid)
        {
            return None;
        }
        let unit = h.arrival(pid)?;
        if unit.pid != pid || unit.bluetooth || h.units.iter().any(|&u| u.pid == pid && u != unit) {
            return None;
        }
        let profiles = self.library.products.get(&PRODUCTS.get(&pid)?.model)?;
        let name = &profiles.selected;
        profiles.entries.get(name)?;
        Some((unit, name, Views::get(pid, profiles.preferences.get(name))))
    }

    fn current_frame(&self, pid: u16) -> Option<Framing> {
        if self.hardware.selected != Some(pid) {
            return None;
        }
        self.hardware.readings.iter().find_map(|r| match r {
            (Control::Camera(Property::View), Ok(Value::Framing(v)), _) => Some(*v),
            _ => None,
        })
    }
    pub(super) fn camera_target(&self, action: &Action) -> Option<(Unit, Views)> {
        let (unit, profile, bank) = self.camera_bank(action.pid)?;
        if let Some(frame) = self.current_frame(action.pid) {
            bank.recall(frame, action.slot)?;
        }
        action.current(unit, profile, bank).then_some((unit, bank))
    }

    pub(super) fn camera_destinations(&self, actions: &mut Vec<(Destination, String)>) {
        for &pid in &self.hardware.connected {
            let Some((unit, profile, bank)) = self.camera_bank(pid) else {
                continue;
            };
            for slot in 1..=5 {
                if let Some(a) = Action::new(unit, profile, bank, slot)
                    && self.camera_target(&a).is_some()
                {
                    actions.push((Destination::CameraView(a.clone()), title(&a)));
                }
            }
        }
    }

    pub(in crate::ui) fn camera_view_shortcuts(&mut self, ui: &mut Ui, pid: u16) {
        let Some((unit, profile, bank)) = self.camera_bank(pid) else {
            return;
        };
        let views: Vec<_> = (1..=5)
            .filter_map(|slot| Action::new(unit, profile, bank, slot))
            .collect();
        if views.is_empty() {
            return;
        }
        let frame = self.current_frame(pid);
        ui.separator();
        caption(ui, tr(RECALL));
        for action in views {
            ui.push_id(("camera-shortcut", pid, action.slot), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let label = ui.label(format!("{} {}", tr("Preset"), action.slot));
                    if let Some(base) = frame {
                        let Some(view) = bank.recall(base, action.slot) else {
                            caption(
                                ui,
                                tr("This saved view is outside the current camera range."),
                            );
                            return;
                        };
                        label.on_hover_text(notice(view.label()));
                    }
                    self.preset_shortcut(ui, Destination::CameraView(action));
                });
            });
        }
    }

    pub(super) fn refresh_camera_shortcuts(&mut self, keys: &BTreeSet<Chord>, capturing: bool) {
        let mut active = BTreeMap::new();
        if !capturing {
            for link in self.global_links() {
                let Destination::CameraView(action) = &link.action else {
                    continue;
                };
                if link.enabled
                    && keys.contains(&link.chord)
                    && let Some((unit, _)) = self.camera_target(action)
                {
                    let since = self
                        .shortcuts
                        .camera
                        .get(&link.chord)
                        .filter(|r| r.unit == unit && &r.action == action)
                        .map_or_else(Instant::now, |r| r.since);
                    active.insert(
                        link.chord,
                        Registration {
                            unit,
                            action: action.clone(),
                            since,
                        },
                    );
                }
            }
        }
        self.shortcuts.camera = active;
    }

    pub(super) fn run_camera_shortcut(&mut self, key: Chord, action: Action, at: PressTime) {
        if !self.scene_ready()
            || !self.shortcuts.waiting.is_empty()
            || at.elapsed() >= crate::hotkeys::TRIGGER_LIFETIME
            || !self.global_links().iter().any(|l| {
                l.enabled
                    && l.chord == key
                    && matches!(&l.action, Destination::CameraView(a) if a == &action)
            })
        {
            return;
        }
        if let Some((unit, bank)) = self.camera_target(&action)
            && let Some(generation) = self.input_generation()
            && self
                .shortcuts
                .camera
                .get(&key)
                .is_some_and(|r| r.unit == unit && r.action == action && r.since <= at.instant())
            && let Some(request) = action.request(unit, &action.profile, bank)
        {
            self.send(Job::CameraView {
                action: request,
                generation,
            });
        }
    }

    pub(in crate::ui) fn camera_view_received(
        &mut self,
        unit: Unit,
        result: Result<Framing, String>,
    ) {
        if self.hardware.arrival(unit.pid) != Some(unit) {
            return;
        }
        self.msg = match result {
            Ok(view) => format!(
                "{} · {} {} · {}",
                games::device_name(unit.pid),
                tr("Preset"),
                view.preset,
                view.label()
            ),
            Err(message) => message,
        };
        // The live editor's comparison handle was invalidated. Never save
        // this reply into the profile, even when a different view was active.
        if self.hardware.selected == Some(unit.pid) && !self.catalog_preview(unit.pid) {
            self.hardware.queue_read(unit.pid);
        }
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use unsynapsed_engine::simulation::with_library_root;

    fn connect(app: &mut App, unit: Unit) -> Action {
        let pid = unit.pid;
        app.hardware.connected = vec![pid];
        app.hardware.arrivals.insert(pid, unit);
        let profiles = app
            .library
            .products
            .entry(PRODUCTS[&pid].model)
            .or_default();
        let prefs = profiles
            .preferences
            .entry(profiles.selected.clone())
            .or_default();
        let mut frame = Framing::draft(pid).unwrap();
        frame.preset = 5;
        frame.axes[0].value = 120;
        Views::save(pid, prefs, frame);
        Action::new(unit, &profiles.selected, Views::get(pid, Some(prefs)), 5).unwrap()
    }
    #[test]
    fn camera_view_is_an_explicit_key_and_never_a_startup_or_profile_action() {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let mut app = Box::new(App::workspace(&ctx));
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let unit = Unit::new(0xe08, b"one", 4);
            let action = connect(&mut app, unit);
            let key = Chord {
                usage: 105,
                mods: 0,
            };
            let dest = Destination::CameraView(action.clone());
            let link = Link {
                chord: key,
                action: dest.clone(),
                enabled: true,
            };
            assert_eq!(
                serde_json::from_slice::<Link>(&serde_json::to_vec(&link).unwrap()).unwrap(),
                link
            );
            assert!(!Link::valid(&[
                link.clone(),
                Link {
                    chord: Chord {
                        usage: 104,
                        mods: 0
                    },
                    ..link.clone()
                }
            ]));
            let before = app.library.clone();
            assert!(app.save_global_links(vec![link]));
            let mut choices = Vec::new();
            app.camera_destinations(&mut choices);
            assert_eq!(choices, [(dest, title(&action))]);
            assert!(
                !app.destinations()
                    .iter()
                    .any(|(a, _)| matches!(a, Destination::CameraView(_)))
            );
            crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                app.camera_view_shortcuts(ui, unit.pid)
            });
            let early = Instant::now() - crate::hotkeys::TRIGGER_LIFETIME;
            let keys = app.active_shortcuts().0;
            assert_eq!(keys, BTreeSet::from([key]));
            app.refresh_camera_shortcuts(&keys, true);
            app.run_camera_shortcut(key, action.clone(), PressTime::now());
            app.refresh_camera_shortcuts(&keys, false);
            app.run_camera_shortcut(key, action.clone(), early.into());
            assert!(script.next_request().is_none());
            app.run_camera_shortcut(key, action.clone(), PressTime::now());
            app.run_camera_shortcut(key, action, PressTime::now());
            let Some((id, Job::CameraView { action, .. }, arrival)) = script.next_request() else {
                panic!("expected a single view request")
            };
            assert_eq!((action.unit(), arrival), (unit, Some(unit)));
            assert!(script.next_request().is_none());
            script.deliver(
                Some(id),
                Reply::CameraView(unit, Ok(Framing::draft(unit.pid).unwrap())),
            );
            app.replies();
            assert_eq!(app.library, before);
            assert!(script.next_request().is_none());
        });
    }

    #[test]
    fn camera_view_rejects_duplicates_replacements_and_edited_positions() {
        let ctx = Context::default();
        let mut app = Box::new(App::workspace(&ctx));
        for pid in [0xe08, 0xe0a, 0xe0b, 0xe0c] {
            let unit = Unit::new(pid, b"one", 4);
            let action = connect(&mut app, unit);
            assert!(app.camera_target(&action).is_some());
            app.hardware.units = vec![Unit::new(pid, b"two", 5)];
            assert!(app.camera_target(&action).is_none());
            app.hardware.units.clear();
            app.hardware.arrivals.insert(pid, Unit::new(pid, b"two", 6));
            assert!(app.camera_target(&action).is_none());
            app.hardware.arrivals.insert(pid, unit);
            let p = app.library.products.get_mut(&PRODUCTS[&pid].model).unwrap();
            let mut frame = Framing::draft(pid).unwrap();
            frame.preset = 5;
            Views::save(pid, p.preferences.get_mut(&p.selected).unwrap(), frame);
            assert!(app.camera_target(&action).is_none());
            assert_eq!(app.camera_bank(pid).unwrap().0, unit);
        }
    }
}

use super::*;
pub(super) use crate::catalog::sensitivity::{FLY_ENABLED, FLY_STEP};
use crate::catalog::sensitivity::{shared_wheel_source, wheel_choices};
use std::sync::Arc;
use std::time::Instant;
mod wheel;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) use wheel::WheelAccess;
pub(in crate::ui) use wheel::WheelButton;
pub(super) use wheel::WheelReadings;
pub(super) const WHEEL_KEYS: &str = if cfg!(target_os = "macos") {
    "Choose F13–F20 without modifiers."
} else {
    "Choose F13–F24 without modifiers."
};

/// A saved shortcut can move between platforms. Editing it on this
/// desktop also requires a key the local hotkey backend can register.
fn held_key(key: Chord) -> bool {
    key.mods == 0
        && matches!(key.usage, 58..=68 | 104..=115)
        && crate::catalog::onboard::local::supports_key(key.usage)
}
pub(super) fn label(model: u16, action: Adjustment) -> String {
    format!("{} · {}", games::device_name(model), notice(action.label()))
}

pub(super) fn choices(sensor: Sensor, held: bool, wheel: bool) -> impl Iterator<Item = Adjustment> {
    use Adjustment::*;
    [
        Next,
        Previous,
        CycleUp,
        CycleDown,
        Increase,
        Decrease,
        Clutch([800; 2]),
        OnTheFly,
    ]
    .into_iter()
    .filter(move |&action| match action {
        OnTheFly => held && wheel && sensor.accepts(action),
        Clutch(_) => held && sensor.accepts(action),
        _ => sensor.accepts(action),
    })
}
pub(super) fn valid(model: u16, action: Adjustment, key: Chord) -> bool {
    if action == Adjustment::OnTheFly && !(104..=115).contains(&key.usage) {
        return false;
    }
    if matches!(action, Adjustment::Clutch(_) | Adjustment::OnTheFly) && key.mods != 0 {
        return false;
    }
    if model == WIRED {
        return Sensor::new(model).is_some_and(|s| s.accepts(action));
    }
    PRODUCTS
        .values()
        .filter(|p| p.model == model)
        .filter_map(|p| Sensor::new(p.pid))
        .any(|s| s.model == model && s.accepts(action))
}
pub(super) fn can_bind(d: &Destination, key: Chord) -> bool {
    match d {
        Destination::WheelButton(button) => button.valid(key) && held_key(key),
        Destination::Sensitivity { model, action } => {
            valid(*model, *action, key)
                && (!matches!(action, Adjustment::Clutch(_) | Adjustment::OnTheFly)
                    || held_key(key))
        }
        _ => true,
    }
}

/// Pin every sensitivity press and edit to one active profile. The sensor
/// includes the selected software stage table, including its active row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    pub sensor: Sensor,
    pub generation: u64,
    pub unit: crate::catalog::units::Unit,
    pub plate: Option<u8>,
    pub slot: u8,
    pub key: Option<Slot>,
    pub profile: String,
}

// The desktop listener queues chord IDs and timestamps. It need not
// re-register when a replacement mouse has the same shortcut.
pub(super) struct Registration {
    scope: Scope,
    action: Adjustment,
    lease: Arc<()>,
    pub since: Instant,
}
impl Registration {
    pub fn bind(scope: Scope, action: Adjustment, previous: Option<&Self>) -> Self {
        let prior = previous.filter(|p| p.scope == scope && p.action == action);
        Self {
            scope,
            action,
            lease: prior.map(|p| p.lease.clone()).unwrap_or_default(),
            since: prior.map_or_else(Instant::now, |p| p.since),
        }
    }
    pub fn current(&self, scope: &Scope, action: Adjustment, at: Instant) -> bool {
        at >= self.since && self.scope == *scope && self.action == action
    }
    pub fn trigger(&self, usage: u8, press: DevicePress) -> crate::catalog::sensitivity::Trigger {
        crate::catalog::sensitivity::Trigger::Registered(usage, Arc::downgrade(&self.lease), press)
    }
}

impl App {
    fn registered_press(&self, link: &Link, at: Instant) -> Option<Scope> {
        let (_, action) = link.action.sensitivity()?;
        let registration = self.shortcuts.sensitivity.get(&link.chord)?;
        let scope = self.registration_scope(link)?;
        registration.current(&scope, action, at).then_some(scope)
    }

    pub(super) fn run_sensitivity_press(
        &mut self,
        key: Chord,
        destination: Destination,
        press: DevicePress,
    ) {
        let at = press.at();
        let Some(link) = self
            .global_links()
            .iter()
            .find(|link| link.enabled && link.chord == key && link.action == destination)
        else {
            return;
        };
        let Some(scope) = self.registered_press(link, at.instant()) else {
            return;
        };
        let Some((_, action)) = destination.sensitivity() else {
            return;
        };
        if action == Adjustment::OnTheFly {
            self.start_fly(link.clone(), scope, at);
            return;
        }
        let registration = &self.shortcuts.sensitivity[&key];
        #[cfg(target_os = "linux")]
        let trigger = if crate::hotkeys::wayland::session() {
            let Some(hold) = self.shortcuts.registry.portal_hold(key, at.instant()) else {
                return;
            };
            crate::catalog::sensitivity::Trigger::Portal(
                hold,
                Arc::downgrade(&registration.lease),
                press,
            )
        } else {
            registration.trigger(key.usage, press)
        };
        #[cfg(not(target_os = "linux"))]
        let trigger = registration.trigger(key.usage, press);
        self.send(Job::Sensitivity(crate::catalog::sensitivity::Request {
            sensor: scope.sensor,
            action,
            trigger,
            expected: Some(scope.slot),
            expected_key: scope.key,
            power_generation: scope.generation,
        }));
    }

    pub(super) fn fly_shared_source(&self, sensor: Sensor) -> bool {
        self.hardware.arrival(sensor.pid).is_some_and(|unit| {
            shared_wheel_source(
                sensor.pid,
                unit.pid,
                self.hardware.shared_dock,
                &self.hardware.radios,
                self.hardware.receiver_slots.get(&unit.pid),
            )
        })
    }

    pub(super) fn sensitivity_scope(&self, sensor: Sensor) -> Option<Scope> {
        let generation = self.input_generation()?;
        let pid = sensor.pid;
        let unit = self.hardware.arrival(pid)?;
        let sensor = self.shortcut_sensor(sensor.model)?;
        if self.switching_busy()
            || self.load_error.is_some()
            || self.hardware.inventory_failed()
            || self.closing
            || self.stopped
            || self.exit_after_io
            || unit.bluetooth
            || unit.pid != self.hardware.radios.get(&pid).copied().unwrap_or(pid)
            || sensor.pid != pid
        {
            return None;
        }
        let (slot, key, profile) = if sensor.model == WIRED {
            if self.mouse_preview() && !self.live_mouse() {
                return None;
            }
            let key = self.current_mouse_slot()?;
            (
                key.id,
                Some(key),
                self.profile_label(crate::model::Target::Mouse).to_owned(),
            )
        } else {
            if self.catalog_inactive(pid, false)
                || (self.product.opened(pid) && self.product.preview)
            {
                return None;
            }
            let profile = self
                .library
                .products
                .get(&sensor.model)
                .map_or("Default", |p| p.selected.as_str())
                .to_owned();
            if sensor.banked() {
                let id = self.active_catalog_slot(pid)?;
                if !(1..=crate::catalog::onboard::spec(pid)?.slots).contains(&id) {
                    return None;
                }
                let key = self
                    .switching
                    .identities
                    .get(&pid)
                    .cloned()
                    .or_else(|| (id == 1).then(|| Slot::named(1, "Default")))?;
                (id, Some(key), profile)
            } else {
                (1, None, profile)
            }
        };
        if key
            .as_ref()
            .is_some_and(|key| key.id != slot || !key.identifies_bank())
        {
            return None;
        }
        Some(Scope {
            sensor,
            generation,
            unit,
            plate: self.hardware.plates.get(&pid).copied(),
            slot,
            key,
            profile,
        })
    }
    pub(super) fn sensors(&self) -> Vec<Sensor> {
        let mut result = vec![];
        if self.online
            && let Some(s) = Sensor::new(self.pid)
        {
            result.push(s);
        }
        let mut seen = std::collections::BTreeMap::new();
        for &pid in &self.hardware.connected {
            if let Some(s) = Sensor::new(pid)
                && s.model != WIRED
            {
                seen.entry(s.model)
                    .and_modify(|item| *item = None)
                    .or_insert(Some(s));
            }
        }
        result.extend(seen.into_values().flatten());
        result
    }
    pub(super) fn shortcut_sensor(&self, model: u16) -> Option<Sensor> {
        let sensor = self.sensors().into_iter().find(|s| s.model == model)?;
        if crate::catalog::local_stages(sensor.pid)
            && !self.catalog_inactive(sensor.pid, false)
            && !(self.product.opened(sensor.pid) && self.product.preview)
            && let Some(group) = self.library.products.get(&model)
            && let Some(name) = self
                .active_catalog_slot(sensor.pid)
                .and_then(|id| group.onboard.get(&id))
                .or_else(|| group.onboard.is_empty().then_some(&group.selected))
            && let Some(stages) = group
                .stage_options
                .get(name)
                .and_then(|s| s.get(&sensor.pid))
        {
            return Some(sensor.with_local_table(stages));
        }
        Some(sensor)
    }
}
pub(super) fn editor(ui: &mut Ui, d: &mut Destination, key: Chord) -> bool {
    editor_layout(ui, d, key, false)
}

pub(super) fn card_editor(ui: &mut Ui, d: &mut Destination, key: Chord) -> bool {
    editor_layout(ui, d, key, true)
}

fn editor_layout(ui: &mut Ui, d: &mut Destination, key: Chord, card: bool) -> bool {
    if let Destination::Sensitivity {
        model,
        action: Adjustment::OnTheFly,
    } = d
    {
        ui.horizontal_wrapped(|ui| crate::ui::style::FeatureDisclosure::fly().show(ui));
        caption(ui, tr(HOLD_KEY));
        caption(ui, tr(WHEEL_SCOPE));
        if !valid(*model, Adjustment::OnTheFly, key) || !held_key(key) {
            caption(ui, tr(WHEEL_KEYS));
            return false;
        }
        return true;
    }
    let Destination::Sensitivity {
        model,
        action: Adjustment::Clutch(xy),
    } = d
    else {
        return true;
    };
    let Some(f) = crate::panels::sensitivity(*model) else {
        return false;
    };
    let range = f.min as u16..=f.max as u16;
    let step = f.input_step.map(i32::from).unwrap_or(f.step);
    let id = ui.make_persistent_id(("dpi-clutch-split", *model));
    let mut split = xy[0] != xy[1] || ui.data(|d| d.get_temp::<bool>(id).unwrap_or(false));
    if card {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Clutch sensitivity"));
            if f.xy == Some(true) {
                ui.checkbox(&mut split, tr("Enable X/Y"));
            }
        });
        ui.add_space(5.);
        ui.horizontal_wrapped(|ui| {
            let width = if split {
                ((ui.available_width() - 64.) / 2.).clamp(80., 180.)
            } else {
                ui.available_width().clamp(80., 180.)
            };
            if split {
                ui.label("X");
            }
            ui.add_sized(
                vec2(width, 30.),
                numeric_drag(&mut xy[0], range.clone(), |field| {
                    field.speed(step).suffix(" DPI")
                }),
            );
            if split {
                ui.label("Y");
                ui.add_sized(
                    vec2(width, 30.),
                    numeric_drag(&mut xy[1], range, |field| field.speed(step).suffix(" DPI")),
                );
            } else {
                xy[1] = xy[0];
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Hold for"));
            ui.add(numeric_drag(&mut xy[0], range.clone(), |field| {
                field.speed(step).suffix(" DPI")
            }));
            if f.xy == Some(true) {
                ui.checkbox(&mut split, tr("Enable X/Y"));
            }
            if split {
                ui.label("Y");
                ui.add(numeric_drag(&mut xy[1], range, |field| {
                    field.speed(step).suffix(" DPI")
                }));
            } else {
                xy[1] = xy[0];
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(id, split));
    if !held_key(key) {
        caption(
            ui,
            tr("Choose a function key without modifiers for a held action."),
        );
        return false;
    }
    if !valid(*model, Adjustment::Clutch(*xy), key) {
        caption(
            ui,
            trf!("Use a multiple of {0} DPI in the sensor range.", step),
        );
        return false;
    }
    true
}

pub(super) const HOLD_KEY: &str = if cfg!(target_os = "macos") {
    "Hold F13–F20 and scroll to change DPI."
} else {
    "Hold F13–F24 and scroll to change DPI."
};
pub(in crate::ui) const WHEEL_SCOPE: &str = if cfg!(target_os = "macos") {
    "While held, any mouse wheel can adjust this mouse’s DPI. Continuous and horizontal scrolling pass through."
} else if cfg!(target_os = "linux") {
    "Only this mouse’s vertical wheel adjusts DPI. Apps still scroll. UnSynapsed needs read access to this mouse’s input events."
} else {
    "Hold the shortcut and turn this mouse’s wheel. With multiple mice, apps also scroll."
};
pub(super) fn fly_steps(model: u16) -> Vec<u16> {
    crate::panels::sensitivity(model)
        .into_iter()
        .flat_map(wheel_choices)
        .collect()
}
pub(in crate::ui) fn fly_enabled(app: &App, model: u16) -> bool {
    let saved = app
        .library
        .products
        .get(&model)
        .and_then(|p| p.preferences.get(&p.selected))
        .and_then(|p| p.get(FLY_ENABLED));
    // An explicitly saved global link is sufficient on a mouse with no
    // per-profile switch. Respect a subsequent local opt-out.
    match saved {
        Some(crate::product::Preference::Toggle(on)) => *on,
        None => app
            .global_links()
            .iter()
            .any(|link| app.fly_link(model, link)),
        _ => false,
    }
}
pub(super) fn fly_step(app: &App, model: u16) -> i32 {
    let Some(f) = crate::panels::sensitivity(model) else {
        return 0;
    };
    let saved = app
        .library
        .products
        .get(&model)
        .and_then(|p| p.preferences.get(&p.selected))
        .and_then(|p| p.get(FLY_STEP));
    let offered = |n| wheel_choices(f).any(|step| i32::from(step) == n);
    let default = f.wheel_step.map(i32::from).unwrap_or(f.step);
    match saved {
        Some(crate::product::Preference::Number(n)) if offered(*n) => *n,
        _ if offered(default) => default,
        _ => 0,
    }
}

#[cfg(test)]
fn wheel_slots(receiver: u16, data: [u8; 7]) -> crate::pairing::Inventory {
    let mut link = unsynapsed_engine::simulation::dock(data);
    link.pid = receiver;
    crate::pairing::Inventory::read(&mut link).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shared_receiver_does_not_prove_wheel_ownership() {
        let mouse = 0xa8;
        let keyboard = 0x25c;
        let dock = crate::model::DOCK;
        for receiver in [dock, 0xcf] {
            let mut radios = crate::pairing::radio::Routes::from([(mouse, receiver)]);
            let single = wheel_slots(receiver, [2, 1, 0, 0xa8, 0, 255, 255]);
            let blocked = |slots: Option<&crate::pairing::Inventory>| {
                shared_wheel_source(mouse, receiver, false, &radios, slots)
            };
            assert!(!blocked(Some(&single)));
            assert!(blocked(None));
            for data in [
                [2, 1, 0, 0xa8, 0, 2, 0x5c],  // sleeping keyboard
                [2, 1, 0, 0xa8, 1, 2, 0x5c],  // filtered keyboard
                [2, 0, 0, 0xa8, 0, 255, 255], // sleeping mouse
                [2, 1, 0, 0xab, 0, 255, 255], // different child
            ] {
                assert!(blocked(Some(&wheel_slots(receiver, data))));
            }
            radios.insert(keyboard, receiver);
            assert!(shared_wheel_source(
                mouse,
                receiver,
                false,
                &radios,
                Some(&single)
            ));
            assert!(!shared_wheel_source(mouse, mouse, true, &radios, None));
        }
        let radios = crate::pairing::radio::Routes::new();
        let single = wheel_slots(dock, [2, 1, 0, 0xe8, 0, 255, 255]);
        assert!(!shared_wheel_source(
            dock,
            dock,
            false,
            &radios,
            Some(&single)
        ));
        assert!(shared_wheel_source(
            dock,
            dock,
            true,
            &radios,
            Some(&single)
        ));
        assert!(shared_wheel_source(dock, dock, false, &radios, None));
    }

    #[test]
    fn held_shortcuts_discard_notifications_from_a_previous_binding() {
        use crate::catalog::units::Unit;
        let pid = 0x67;
        let scope = Scope {
            sensor: Sensor::new(pid).unwrap(),
            generation: 0,
            unit: Unit::new(pid, b"mouse", 1),
            plate: None,
            slot: 1,
            key: Some(Slot::named(1, "Default")),
            profile: "Default".into(),
        };
        let action = Adjustment::OnTheFly;
        let queued = Instant::now() - Duration::from_millis(50);
        let prior = Registration {
            scope: scope.clone(),
            action,
            since: queued,
            lease: Arc::new(()),
        };
        let bind = |s, a| Registration::bind(s, a, Some(&prior)).since;
        assert_eq!(bind(scope.clone(), action), queued);
        assert!(bind(scope.clone(), Adjustment::Clutch([800; 2])) > queued);
        let mut updated = scope.clone();
        updated.profile = "Other".into();
        assert!(bind(updated, action) > queued);
        let mut updated = scope.clone();
        updated.unit = Unit::new(pid, b"mouse", 2);
        assert!(bind(updated, action) > queued);
    }

    #[test]
    fn desktop_sensitivity_uses_each_mouse_once_and_clutches_only_on_held_sources() {
        use Adjustment::*;
        let mut app = App::workspace(&Context::default());
        for pid in [
            0x0046, 0x0050, 0x0053, 0x005c, 0x0063, 0x006a, 0x006b, 0x006e, 0x0071, 0x0074,
        ] {
            app.hardware.connected = vec![pid, pid];
            assert!(app.shortcut_sensor(pid).is_none());
            app.hardware.connected.pop();
            let sensor = app.shortcut_sensor(pid).unwrap();
            let held = choices(sensor, true, false).collect::<Vec<_>>();
            let pulse = choices(sensor, false, false).collect::<Vec<_>>();
            for action in [Next, Previous, CycleUp, CycleDown, Increase, Decrease] {
                assert_eq!(held.contains(&action), sensor.accepts(action));
                assert_eq!(pulse.contains(&action), sensor.accepts(action));
            }
            let clutch = Clutch([800; 2]);
            assert_eq!(held.contains(&clutch), sensor.accepts(clutch));
            assert!(!pulse.contains(&clutch));
            assert!(!held.contains(&OnTheFly));
            assert_eq!(
                choices(sensor, true, true).any(|a| a == OnTheFly),
                sensor.accepts(OnTheFly)
            );
            app.hardware.connected.clear();
            assert!(app.shortcut_sensor(pid).is_none());
        }
    }

    #[test]
    fn every_stage_and_step_press_expires_on_bank_replacement_or_reconnect() {
        use crate::catalog::units::Unit;
        let dir = tempfile::tempdir().unwrap();
        let pid = 0xa8;
        let model = PRODUCTS[&pid].model;
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        app.open_product(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 1));
        app.switching.observed.insert(pid, 2);
        let links = [
            Adjustment::Next,
            Adjustment::Previous,
            Adjustment::CycleUp,
            Adjustment::CycleDown,
            Adjustment::Increase,
            Adjustment::Decrease,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, action)| Link {
            enabled: true,
            chord: Chord {
                usage: 104 + i as u8,
                mods: 0,
            },
            action: Destination::Sensitivity { model, action },
        })
        .collect::<Vec<_>>();
        assert!(app.save_global_links(links.clone()));
        assert!(app.available_chords().is_empty());
        for identity in [None, Some([0; 16]), Some([255; 16])] {
            app.switching.identities.insert(
                pid,
                Slot {
                    id: 2,
                    label: "A".into(),
                    identity,
                },
            );
            assert!(app.available_chords().is_empty());
            assert!(app.sensitivity_scope(Sensor::new(pid).unwrap()).is_none());
        }
        app.switching.identities.insert(
            pid,
            Slot {
                id: 2,
                label: "A".into(),
                identity: Some([1; 16]),
            },
        );
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        let queued = Instant::now();
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_some())
        );
        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_none())
        );
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_none())
        );
        let queued = Instant::now();
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_some())
        );
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 2));
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_none())
        );
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        assert!(
            links
                .iter()
                .all(|l| app.registered_press(l, queued).is_none())
        );
        app.product.preview = true;
        assert!(app.available_chords().is_empty());
        app.product.preview = false;
        app.load_error = Some("test".into());
        assert!(app.available_chords().is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn software_stage_preview_and_a_changed_table_cannot_consume_a_queued_press() {
        use crate::catalog::{sensitivity::Trigger, units::Unit};
        let dir = tempfile::tempdir().unwrap();
        let pid = 0x46;
        let model = PRODUCTS[&pid].model;
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"mouse", 1));
        app.open_product(pid);
        let set = app.library.products.entry(model).or_default();
        let name = set.selected.clone();
        set.stage_options.entry(name.clone()).or_default().insert(
            pid,
            crate::product::StageOptions {
                local: vec![[800; 2], [1600; 2]],
                active: 0,
                ..Default::default()
            },
        );
        let link = Link {
            enabled: true,
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            action: Destination::Sensitivity {
                model,
                action: Adjustment::Next,
            },
        };
        assert!(app.save_global_links(vec![link.clone()]));
        assert_ne!(app.shortcut_sensor(model), Sensor::new(pid));
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        let queued = Instant::now();
        assert!(app.registered_press(&link, queued).is_some());
        let at = DevicePress::Key(PressTime::now());
        let Trigger::Registered(_, lease, received) =
            app.shortcuts.sensitivity[&link.chord].trigger(link.chord.usage, at)
        else {
            panic!("Expected a scoped trigger");
        };
        assert_eq!(received, at);
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        assert!(lease.upgrade().is_some());
        app.library
            .products
            .get_mut(&model)
            .unwrap()
            .stage_options
            .get_mut(&name)
            .unwrap()
            .get_mut(&pid)
            .unwrap()
            .active = 1;
        assert!(app.registered_press(&link, queued).is_none());
        app.shortcuts.sensitivity = app.active_shortcuts().1;
        assert!(lease.upgrade().is_none());
        app.product.preview = true;
        assert!(app.available_chords().is_empty());
        assert_eq!(app.shortcut_sensor(model), Sensor::new(pid));
        assert!(app.pending.is_none());
    }

    #[test]
    fn wheel_shortcuts_are_portable_but_editing_requires_a_mapped_function_key() {
        let model = PRODUCTS[&0x67].model;
        let action = Adjustment::OnTheFly;
        let destination = Destination::Sensitivity { model, action };
        for usage in 104..=115 {
            let key = Chord { usage, mods: 0 };
            assert!(valid(model, action, key));
            assert_eq!(
                can_bind(&destination, key),
                !cfg!(target_os = "macos") || usage <= 111
            );
            assert!(!can_bind(&destination, Chord { usage, mods: 1 }));
        }
        assert!(!can_bind(&destination, Chord { usage: 58, mods: 0 }));
    }

    #[test]
    fn a_wheel_draft_never_activates_a_shortcut_and_settings_follow_the_profile() {
        use crate::product::Preference;
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x67];
        let model = p.model;
        assert_eq!(fly_steps(model), [50, 100, 200, 500]);
        let draft = Link {
            chord: Chord {
                usage: 104,
                mods: 0,
            },
            action: Destination::Sensitivity {
                model,
                action: Adjustment::OnTheFly,
            },
            enabled: true,
        };
        app.shortcuts.inline.link = Some(draft);
        assert!(!fly_enabled(&app, model));
        let profiles = app.library.products.entry(model).or_default();
        profiles
            .preferences
            .entry("Other".into())
            .or_default()
            .extend([
                (FLY_ENABLED.into(), Preference::Toggle(true)),
                (FLY_STEP.into(), Preference::Number(500)),
            ]);
        assert!(!fly_enabled(&app, model));
        assert_eq!(fly_step(&app, model), 50);
        app.library.products.get_mut(&model).unwrap().selected = "Other".into();
        assert!(fly_enabled(&app, model));
        assert_eq!(fly_step(&app, model), 500);
        assert!(app.pending.is_none());
    }

    fn set_test_step(app: &mut App, model: u16, value: crate::product::Preference) {
        let profiles = app.library.products.entry(model).or_default();
        profiles
            .preferences
            .entry(profiles.selected.clone())
            .or_default()
            .insert(FLY_STEP.into(), value);
    }

    #[test]
    fn invalid_wheel_choices_use_the_model_default_without_rewriting_the_profile() {
        use crate::product::Preference::{Number, Toggle};
        let mut app = App::workspace(&Context::default());
        let model = 0x62;
        assert_eq!(fly_steps(model), [100, 200, 500]);
        let invalid = [-1, 0, 50, 65_536 + 100].map(Number);
        for value in invalid.into_iter().chain([Toggle(true)]) {
            set_test_step(&mut app, model, value.clone());
            assert_eq!(fly_step(&app, model), 200);
            let profiles = &app.library.products[&model];
            assert_eq!(profiles.preferences[&profiles.selected][FLY_STEP], value);
        }
        assert!(app.pending.is_none());
    }

    #[test]
    fn wheel_choices_follow_the_sensor_grid_for_every_route() {
        use crate::product::Preference::Number;
        let mut app = App::workspace(&Context::default());
        let mut models = BTreeSet::new();
        for pid in PRODUCTS.keys() {
            let Some(s) = Sensor::new(*pid).filter(|s| s.accepts(Adjustment::OnTheFly)) else {
                continue;
            };
            let f = crate::panels::sensitivity(s.model).unwrap();
            let grid = f.input_step.map(i32::from).unwrap_or(f.step);
            let steps = fly_steps(s.model);
            let expected: &[u16] = match grid {
                1 => &[1, 10, 25, 50, 100, 200, 500],
                50 => &[50, 100, 200, 500],
                100 => &[100, 200, 500],
                _ => panic!("Unreviewed DPI grid for {pid:04x}"),
            };
            assert_eq!(steps, expected, "{pid:04x}");
            assert!(steps.iter().all(|&n| i32::from(n) <= f.max - f.min));
            if !models.insert(s.model) {
                continue;
            }
            // Synapse 4 DeviceInfo.dpiStep differs from the slider on these
            // models. Naga X (0096) cannot use 50 with its 100-DPI grid.
            let expected = match s.model {
                0x46 | 0x59 | 0xbe | 0xc0 | 0xcc | 0xd6 | 0xe5 | 0xe7 | 0xef | 0xb005 | 0xb00a => {
                    50
                }
                0x73 | 0x96 | 0xa3 => 100,
                0x62 => 200,
                0xb007 => 10,
                _ => f.step,
            };
            assert_eq!(fly_step(&app, s.model), expected, "{pid:04x}");
            assert!(steps.contains(&(expected as u16)), "{pid:04x}");
            for step in steps {
                set_test_step(&mut app, s.model, Number(step.into()));
                assert_eq!(fly_step(&app, s.model), i32::from(step), "{pid:04x}");
            }
        }
        assert_eq!(models.len(), 77);
        assert!(fly_steps(0).is_empty());
        assert_eq!(fly_step(&app, 0), 0);
        assert!(app.pending.is_none());
    }
}

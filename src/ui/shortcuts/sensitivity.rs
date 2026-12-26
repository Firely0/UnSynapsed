use super::*;
use std::time::Instant;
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
        Destination::Sensitivity { model, action } => {
            valid(*model, *action, key)
                && (!matches!(action, Adjustment::Clutch(_) | Adjustment::OnTheFly)
                    || held_key(key))
        }
        _ => true,
    }
}

/// Pin a held shortcut or an in-progress DPI edit to one active profile.
/// A different profile can replace a slot without changing its number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Scope {
    pub pid: u16,
    pub unit: crate::catalog::units::Unit,
    pub slot: u8,
    pub key: Option<Slot>,
    pub profile: String,
}

// The desktop listener queues chord IDs and timestamps. It need not
// re-register when a replacement mouse has the same shortcut.
pub(super) struct Registration {
    scope: Scope,
    action: Adjustment,
    pub since: Instant,
}
impl Registration {
    pub fn bind(scope: Scope, action: Adjustment, previous: Option<&Self>) -> Self {
        let since = previous
            .filter(|p| p.scope == scope && p.action == action)
            .map_or_else(Instant::now, |p| p.since);
        Self {
            scope,
            action,
            since,
        }
    }
}

// A receiver can multiplex a keyboard or another mouse's wheel onto the
// same Windows mouse collection. Neither input backend can distinguish those children.
fn shared_wheel_source(
    pid: u16,
    receiver: u16,
    shared_dock: bool,
    radios: &crate::pairing::radio::Routes,
) -> bool {
    (shared_dock && receiver == crate::model::DOCK)
        || radios
            .iter()
            .any(|(&child, &master)| master == receiver && child != pid)
}

impl App {
    pub(super) fn fly_shared_source(&self, sensor: Sensor) -> bool {
        self.hardware.arrival(sensor.pid).is_some_and(|unit| {
            shared_wheel_source(
                sensor.pid,
                unit.pid,
                self.hardware.shared_dock,
                &self.hardware.radios,
            )
        })
    }

    pub(super) fn sensitivity_scope(&self, sensor: Sensor) -> Option<Scope> {
        self.sensitivity_scope_checked(sensor).ok()
    }

    pub(super) fn sensitivity_scope_checked(&self, sensor: Sensor) -> Result<Scope, &'static str> {
        let pid = sensor.pid;
        let unit = self
            .hardware
            .arrival(pid)
            .ok_or("Device arrival unavailable")?;
        if self.switching_busy() {
            return Err("Profile switch pending");
        }
        if unit.bluetooth {
            return Err("Bluetooth route unsupported");
        }
        if unit.pid != self.hardware.radios.get(&pid).copied().unwrap_or(pid) {
            return Err("Receiver route mismatch");
        }
        if self.shortcut_sensor(sensor.model).map(|s| s.pid) != Some(pid) {
            return Err("Mouse route missing or ambiguous");
        }
        let (slot, key, profile) = if sensor.model == WIRED {
            if self.mouse_preview() && !self.live_mouse() {
                return Err("Profile preview or inactive profile");
            }
            let key = self
                .current_mouse_slot()
                .ok_or("Active mouse slot unavailable")?;
            (
                key.id,
                Some(key),
                self.profile_label(crate::model::Target::Mouse).to_owned(),
            )
        } else {
            if self.catalog_inactive(pid, false) {
                return Err("Selected profile is not the verified active profile");
            }
            if self.product.opened(pid) && self.product.preview && !self.live_catalog_profile(pid) {
                return Err("Profile preview is open");
            }
            let profile = self
                .library
                .products
                .get(&sensor.model)
                .map_or("Default", |p| p.selected.as_str())
                .to_owned();
            if sensor.banked() {
                let id = self
                    .active_catalog_slot(pid)
                    .ok_or("Active catalog slot unavailable")?;
                if !(1..=crate::catalog::onboard::spec(pid)
                    .ok_or("Profile specification unavailable")?
                    .slots)
                    .contains(&id)
                {
                    return Err("Active slot outside supported range");
                }
                let key = self
                    .switching
                    .identities
                    .get(&pid)
                    .cloned()
                    .or_else(|| (id == 1).then(|| Slot::named(1, "Default")))
                    .ok_or("Active slot identity unavailable")?;
                (id, Some(key), profile)
            } else {
                (1, None, profile)
            }
        };
        if key
            .as_ref()
            .is_some_and(|key| key.id != slot || (slot > 1 && key.identity.is_none()))
        {
            return Err("Active slot identity mismatch or missing identity");
        }
        Ok(Scope {
            pid,
            unit,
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
        caption(
            ui,
            if cfg!(target_os = "macos") {
                tr("Hold F13–F20 and scroll to change DPI.")
            } else {
                tr("Hold F13–F24 and scroll to change DPI.")
            },
        );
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
                DragValue::new(&mut xy[0])
                    .speed(step)
                    .range(range.clone())
                    .suffix(" DPI"),
            );
            if split {
                ui.label("Y");
                ui.add_sized(
                    vec2(width, 30.),
                    DragValue::new(&mut xy[1])
                        .speed(step)
                        .range(range)
                        .suffix(" DPI"),
                );
            } else {
                xy[1] = xy[0];
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Hold for"));
            ui.add(
                DragValue::new(&mut xy[0])
                    .speed(step)
                    .range(range.clone())
                    .suffix(" DPI"),
            );
            if f.xy == Some(true) {
                ui.checkbox(&mut split, tr("Enable X/Y"));
            }
            if split {
                ui.label("Y");
                ui.add(
                    DragValue::new(&mut xy[1])
                        .speed(step)
                        .range(range)
                        .suffix(" DPI"),
                );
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

// Software-only preferences, scoped to the selected local profile.
pub(super) const FLY_STEP: &str = "on-the-fly-dpi-step";
pub(super) const FLY_ENABLED: &str = "on-the-fly-enabled";
pub(in crate::ui) const WHEEL_SCOPE: &str = if cfg!(target_os = "macos") {
    "While held, any mouse wheel can adjust this mouse’s DPI. Continuous and horizontal scrolling pass through."
} else {
    "Hold the shortcut and scroll the selected mouse. With other mouse sources, normal scrolling also works."
};
pub(super) fn fly_steps(model: u16) -> Vec<u16> {
    let Some(f) = crate::panels::sensitivity(model) else {
        return vec![];
    };
    let grid = f.input_step.map(i32::from).unwrap_or(f.step);
    [10u16, 25, 50, 100, 200, 500]
        .into_iter()
        .filter(|step| {
            grid > 0 && i32::from(*step) % grid == 0 && i32::from(*step) <= f.max - f.min
        })
        .collect()
}
pub(in crate::ui) fn fly_enabled(app: &App, model: u16) -> bool {
    let saved = app
        .library
        .products
        .get(&model)
        .and_then(|p| p.preferences.get(&p.selected))
        .and_then(|p| p.get(FLY_ENABLED));
    // Legacy assignments may have been saved before the toggle existed.
    // Only a binding in this profile can opt that profile in implicitly.
    match saved {
        Some(crate::product::Preference::Toggle(on)) => *on,
        None => app.library.products.get(&model).is_some_and(|set| {
            set.entries.get(&set.selected).is_some_and(|layers| {
                app.global_links().iter().any(|link| {
                    App::fly_link(model, link)
                        && layers
                            .iter()
                            .any(|layer| layer.values().any(|a| a.binding == link.chord.binding()))
                })
            })
        }),
        _ => false,
    }
}
pub(super) fn fly_step(app: &App, model: u16) -> i32 {
    let saved = app
        .library
        .products
        .get(&model)
        .and_then(|p| p.preferences.get(&p.selected))
        .and_then(|p| p.get(FLY_STEP));
    let steps = fly_steps(model);
    match saved {
        Some(crate::product::Preference::Number(n))
            if steps.iter().any(|v| i32::from(*v) == *n) =>
        {
            *n
        }
        _ => steps.last().copied().map(i32::from).unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shared_receiver_does_not_prove_wheel_ownership() {
        let mouse = 0xcd;
        let keyboard = 0x2b4;
        let dock = crate::model::DOCK;
        let mut radios = crate::pairing::radio::Routes::from([(mouse, dock)]);
        assert!(!shared_wheel_source(mouse, dock, false, &radios));
        assert!(shared_wheel_source(mouse, dock, true, &radios));
        radios.insert(keyboard, dock);
        assert!(shared_wheel_source(mouse, dock, false, &radios));
        assert!(!shared_wheel_source(mouse, mouse, true, &radios));
    }

    #[test]
    fn held_shortcuts_discard_notifications_from_a_previous_binding() {
        use crate::catalog::units::Unit;
        let pid = 0x67;
        let scope = Scope {
            pid,
            unit: Unit::new(pid, b"mouse", 1),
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
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let p = &PRODUCTS[&0x67];
        let model = p.model;
        let steps = fly_steps(model);
        assert!(steps.len() > 1);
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
        app.shortcuts.inline.link = Some(draft.clone());
        assert!(!fly_enabled(&app, model));
        assert!(app.save_global_links(vec![draft]));
        assert!(!fly_enabled(&app, model));
        let profiles = app.library.products.entry(model).or_default();
        profiles
            .preferences
            .entry("Other".into())
            .or_default()
            .extend([
                (FLY_ENABLED.into(), Preference::Toggle(true)),
                (FLY_STEP.into(), Preference::Number(steps[0].into())),
            ]);
        assert!(!fly_enabled(&app, model));
        assert_eq!(fly_step(&app, model), i32::from(*steps.last().unwrap()));
        app.library.products.get_mut(&model).unwrap().selected = "Other".into();
        assert!(fly_enabled(&app, model));
        assert_eq!(fly_step(&app, model), i32::from(steps[0]));
        assert!(app.pending.is_none());
    }

    #[test]
    fn wheel_choices_follow_the_sensor_grid_for_every_route() {
        for pid in PRODUCTS.keys() {
            let Some(s) = Sensor::new(*pid).filter(|s| s.accepts(Adjustment::OnTheFly)) else {
                continue;
            };
            let f = crate::panels::sensitivity(s.model).unwrap();
            let grid = f.input_step.map(i32::from).unwrap_or(f.step);
            let steps = fly_steps(s.model);
            assert!(!steps.is_empty(), "{pid:04x}");
            assert!(steps.into_iter().all(|n| i32::from(n) % grid == 0));
        }
    }
}

use super::*;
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
        Destination::Sensitivity { model, action } => valid(*model, *action, key),
        _ => true,
    }
}
impl App {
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
            "Hold the function key and turn the vertical wheel to adjust live DPI. Release to resume normal scrolling.",
        );
        if !valid(*model, Adjustment::OnTheFly, key) {
            caption(ui, "Choose F13–F24 without modifiers.");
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
    if key.mods != 0 {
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
pub(super) const FLY_STEPS: [u16; 6] = [10, 25, 50, 100, 200, 500];
pub(super) fn fly_enabled(app: &App, model: u16) -> bool {
    matches!(
        app.library
            .products
            .get(&model)
            .and_then(|p| p.preferences.get(&p.selected))
            .and_then(|p| p.get(FLY_ENABLED)),
        Some(crate::product::Preference::Toggle(true))
    )
}
pub(super) fn fly_step(app: &App, model: u16) -> i32 {
    let saved = app
        .library
        .products
        .get(&model)
        .and_then(|p| p.preferences.get(&p.selected))
        .and_then(|p| p.get(FLY_STEP));
    match saved {
        Some(crate::product::Preference::Number(n))
            if FLY_STEPS.iter().any(|v| i32::from(*v) == *n) =>
        {
            *n
        }
        _ => 500,
    }
}

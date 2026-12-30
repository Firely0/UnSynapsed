//! Only missing Standard directions may be filled in. A shifted action
//! overrides its own direction and otherwise follows Standard.
use super::*;
use crate::{
    catalog::{PRODUCTS, Product, onboard::inputs},
    game_keys::{
        depth::{Action, Mappings},
        pad::{Destination, Mapping, Port},
    },
    product::{Input, Profiles, keymaps},
    ui::product_page::assignment_text,
};

pub(super) struct Review {
    device: &'static Product,
    profile: String,
    eight: bool,
    directions: Vec<(&'static Input, u8)>,
    axes: Option<Result<Mappings, String>>,
    use_axes: bool,
}

fn mappings(set: &Profiles, name: &str) -> Mappings {
    set.preferences
        .get(name)
        .and_then(Mappings::get)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn reviews(before: &Library, after: &Library) -> Vec<Review> {
    let mut out = Vec::new();
    for (&model, set) in &after.products {
        let Some(device) = PRODUCTS.get(&model).filter(|p| keymaps::supported(p.model)) else {
            continue;
        };
        for (profile, layers) in &set.entries {
            let old = before.products.get(&model);
            let Some(eight) = inputs::stick_preference_for(device, set, profile) else {
                continue;
            };
            let saved = mappings(set, profile);
            if old.is_some_and(|s| {
                s.entries.get(profile) == Some(layers) && mappings(s, profile) == saved
            }) {
                continue;
            }
            let mut axes = saved.clone();
            let mut directions = vec![];
            let mut assigned = false;
            let mut missing = 0;
            for b in &device.layout().buttons {
                let Some((key, axis)) = inputs::stick_defaults(device, b, eight) else {
                    continue;
                };
                directions.push((b, key));
                assigned |= layers[1].contains_key(&b.id);
                if layers[0].contains_key(&b.id) || saved.0.contains_key(&b.id) {
                    assigned = true;
                    continue;
                }
                missing += 1;
                if let Some(direction) = axis {
                    axes.0.insert(
                        b.id.clone(),
                        Action::Pad(Mapping::new(model, Destination::Axis(direction))),
                    );
                }
            }
            if !assigned || missing == 0 {
                continue;
            }
            let axes = (axes.0.len() == saved.0.len() + missing).then(|| {
                axes.validate(device)
                    .map(|_| axes)
                    .map_err(|e| format!("{e:#}"))
            });
            out.push(Review {
                device,
                profile: profile.clone(),
                eight,
                directions,
                axes,
                use_axes: false,
            });
        }
    }
    out
}

impl Review {
    fn selection(&self) -> Option<&Mappings> {
        self.axes.as_ref().filter(|_| self.use_axes)?.as_ref().ok()
    }
    pub(super) fn apply(&self, after: &mut Library) -> Result<()> {
        if !self.use_axes {
            return Ok(());
        }
        let changed = "The library changed while reading. Try again.";
        let axes = self.selection().context(changed)?;
        let set = after
            .products
            .get_mut(&self.device.model)
            .context(changed)?;
        let buttons = &set.entries.get(&self.profile).context(changed)?[0];
        let saved = mappings(set, &self.profile);
        ensure!(
            saved
                .0
                .iter()
                .all(|(id, action)| axes.0.get(id) == Some(action))
                && axes
                    .0
                    .keys()
                    .all(|id| saved.0.contains_key(id) || !buttons.contains_key(id)),
            changed
        );
        axes.validate(self.device)?;
        axes.clone()
            .save(set.preferences.entry(self.profile.clone()).or_default());
        Ok(())
    }
    pub(super) fn show(&mut self, ui: &mut Ui, after: &Library, expanded: bool) {
        let set = &after.products[&self.device.model];
        let [standard, shift] = &set.entries[&self.profile];
        let mode = tr(if self.eight { "8-Way" } else { "4-Way" });
        CollapsingHeader::new(format!(
            "{} · {} · {} · {mode}",
            self.device.name,
            self.profile,
            tr("Thumbstick")
        )).id_salt(("stick-review", self.device.model, &self.profile)).default_open(expanded).show(ui, |ui| {
        if let Some(option) = &self.axes {
            caption(
                ui,
                tr(
                    "Choose an output for unassigned directions. Existing assignments stay the same.",
                ),
            );
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.use_axes, false, tr("Keyboard navigation"));
                ui.add_enabled_ui(option.is_ok(), |ui| {
                    ui.radio_value(&mut self.use_axes, true, tr("Joystick"));
                });
            });
            if let Err(reason) = option {
                caption(ui, notice(reason));
            } else if self.use_axes {
                caption(ui, tr(Port::Joystick.backend()));
            }
        }
        let current = set.preferences.get(&self.profile).and_then(Mappings::get);
        let output = self.selection().or(current);
        for &(b, key) in &self.directions {
            let base = if let Some(a) = standard.get(&b.id) {
                assignment_text(a, self.device)
            } else if let Some(a) = output.and_then(|m| m.0.get(&b.id)) {
                format!("{} · {}", tr(a.title()), notice(a.summary()))
            } else {
                format!("{} · {} · {}", tr("Keyboard"), key_name(key), tr("Default"))
            };
            let held = shift.get(&b.id).map(|a| assignment_text(a, self.device));
            ui.label(format!(
                "{} · {} → {base} · Hypershift → {}",
                input_caption(&b.label),
                tr("Standard"),
                held.as_deref().unwrap_or(&base)
            ));
        }
        });
        ui.add_space(8.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{game_keys::pad::Direction, product::Assignment};

    fn key(n: u16) -> Assignment {
        Assignment {
            binding: Binding {
                value: n,
                ..Binding::new(ActionKind::Shortcut)
            },
            name: None,
        }
    }

    #[test]
    fn inferred_axes_are_optional_and_keep_the_other_layer_and_explicit_output() -> Result<()> {
        for (pid, eight) in [(0x22b, true), (0x244, true), (0x2eb, true), (0x2eb, false)] {
            let mut lib = Library::default();
            let set = lib.products.entry(pid).or_default();
            let (up, down, left, other, direction) = if eight {
                (
                    "KEY_UP_DPAD",
                    "KEY_DOWN_DPAD",
                    "KEY_LEFT_DPAD",
                    "KEY_UP_RIGHT_ARROW",
                    Direction::Ne,
                )
            } else {
                (
                    "KEY_UP_ARROW",
                    "KEY_DOWN_ARROW",
                    "KEY_LEFT_ARROW",
                    "KEY_RIGHT_ARROW",
                    Direction::Right,
                )
            };
            let layers = set.entries.get_mut("Default").unwrap();
            layers[0].insert(up.into(), key(4));
            layers[1].insert(left.into(), key(5));
            let explicit = Action::Pad(Mapping::new(pid, Destination::Button(8)));
            let mut m = Mappings::default();
            m.0.insert(down.into(), explicit.clone());
            m.save(set.preferences.entry("Default".into()).or_default());
            let original = lib.clone();
            let mut choices = reviews(&Library::default(), &lib);
            assert_eq!(choices.len(), 1);
            let r = &mut choices[0];
            assert_eq!(r.eight, eight);
            assert!(
                r.axes.as_ref().is_some_and(|v| v.is_ok()),
                "{pid:04X} {:?}",
                r.axes
            );
            if eight {
                assert!(
                    r.directions
                        .iter()
                        .any(|(b, n)| b.id == other && *n == 0x4b)
                );
            }
            let ctx = eframe::egui::Context::default();
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(320.);
                r.show(ui, &lib, true);
            });
            let rows = output.shapes.iter().filter(|s| {
                matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("Hypershift →"))
            }).count();
            assert_eq!(rows, r.directions.len());
            r.apply(&mut lib)?;
            assert_eq!(lib, original);
            r.use_axes = true;
            r.apply(&mut lib)?;
            let new = mappings(&lib.products[&pid], "Default");
            assert!(!new.0.contains_key(up));
            assert_eq!(new.0[down], explicit);
            assert_eq!(
                new.0[other].mapping().unwrap().target,
                Destination::Axis(direction)
            );
            assert_eq!(lib.products[&pid].entries, original.products[&pid].entries);
            assert!(reviews(&lib, &lib).is_empty());
        }
        Ok(())
    }

    #[test]
    fn conflicting_axis_and_late_edits_cannot_replace_another_output() {
        let mut lib = Library::default();
        let pid = 0x22b;
        let set = lib.products.entry(pid).or_default();
        let mut axes = Mappings::default();
        axes.0.insert(
            "KEY_UP_DPAD".into(),
            Action::Pad(Mapping::new(pid, Destination::Axis(Direction::Left))),
        );
        axes.save(set.preferences.entry("Default".into()).or_default());
        assert!(
            reviews(&Library::default(), &lib)[0]
                .axes
                .as_ref()
                .unwrap()
                .is_err()
        );
        let set = lib.products.get_mut(&pid).unwrap();
        set.preferences.clear();
        set.entries.get_mut("Default").unwrap()[0].insert("KEY_UP_DPAD".into(), key(4));
        let mut choices = reviews(&Library::default(), &lib);
        choices[0].use_axes = true;
        lib.products
            .get_mut(&pid)
            .unwrap()
            .entries
            .get_mut("Default")
            .unwrap()[0]
            .insert("KEY_LEFT_DPAD".into(), key(5));
        assert!(choices[0].apply(&mut lib).is_err());
        assert!(lib.products[&pid].preferences.is_empty());
    }
}

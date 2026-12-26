//! Saved Studio timelines on the device Lighting tab. Showing the selector
//! may request a read, but only the Play button can start a live effect.
use super::*;

#[cfg(test)]
mod tests;

// Filtering can validate and route every layer in every saved timeline.
// Keep only names and the result of the input check between frames. Clicks
// always load and recheck the current saved program before acting.
pub(super) struct Picker {
    scope: Id,
    panel: Option<Panel>,
    names: BTreeMap<String, bool>,
}

impl App {
    fn compatible_timelines(&mut self, target: Output) -> &BTreeMap<String, bool> {
        let scope = self.scene_scope(target);
        let panel = match target {
            Output::Product(model) => self.panel(model),
            _ => None,
        };
        if !self
            .studio
            .picker
            .as_ref()
            .is_some_and(|p| p.scope == scope && p.panel.as_ref() == panel)
        {
            let names = self
                .timelines()
                .iter()
                .filter_map(|(name, t)| {
                    let program = Program::Layers(t.clone());
                    self.scene_supported(&program, target)
                        .then(|| (name.clone(), program.startup_safe(target)))
                })
                .collect();
            self.studio.picker = Some(Picker {
                scope,
                panel: panel.cloned(),
                names,
            });
        }
        &self.studio.picker.as_ref().unwrap().names
    }

    // A pointer press must still refer to the same connection and profile
    // on release. Include the Studio probe even in an unopened device editor.
    pub(super) fn scene_scope(&self, target: Output) -> Id {
        let id = Id::new(("studio-scene", target, self.scene_route(target)));
        let slot = |s: &Slot| Id::new((s.id, &s.label, s.identity));
        match target {
            Output::Product(model) => self.panel(model).map_or(id, |panel| {
                id.with((
                    self.card_scope(&PRODUCTS[&panel.pid]),
                    panel.slot().map(slot),
                ))
            }),
            Output::Mouse | Output::Dock => id.with((
                self.current_mouse_slot().as_ref().map(slot),
                target
                    .dedicated()
                    .and_then(|t| self.selected_profile(t))
                    .map(|p| &p.name),
                self.live_mouse(),
            )),
        }
    }

    pub(in crate::ui) fn device_scene_controls(&mut self, ui: &mut Ui, target: Output, pid: u16) {
        let Some(unit) = self.scene_unit(pid) else {
            return;
        };
        match target {
            Output::Product(model)
                if !scenes::candidate(pid)
                    || self.hardware.profile_connection(model) != Some(pid)
                    || !self.product.opened(pid) =>
            {
                return;
            }
            Output::Mouse | Output::Dock if !self.online || route(self.pid).pid != pid => return,
            _ => {}
        }
        let active = self.studio.running(target);
        if active.is_none()
            && (self.timelines().is_empty()
                || target == Output::Mouse && self.mouse_preview() && !self.live_mouse())
        {
            return;
        }
        // One model can be attached over two connections. This page must
        // never play on, stop, or replace the other connection's scene.
        if active.is_some_and(|(_, run)| run.routes.get(&target) != Some(&(pid, unit))) {
            caption(ui, tr("Another lighting session is active"));
            return;
        }
        let scope = self.scene_scope(target);
        ui.push_id(scope, |ui| {
            if target == Output::Mouse {
                card(ui, |ui| self.saved_scene_picker(ui, target, pid, unit));
            } else {
                self.saved_scene_picker(ui, target, pid, unit);
            }
        });
    }

    fn saved_scene_picker(&mut self, ui: &mut Ui, target: Output, pid: u16, unit: Unit) {
        let playing = self
            .studio
            .running(target)
            .map(|(id, run)| (id, run.title.clone()));
        if let Some((id, title)) = &playing {
            ui.push_id(id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(GREEN, trf!("Playing “{0}”", title));
                    if ui
                        .add_enabled(self.pending.is_none(), Button::new(tr("Stop")))
                        .clicked()
                    {
                        self.stop_playing_on(target);
                    }
                })
            });
        }
        if self.timelines().is_empty() {
            return;
        }
        if let Output::Product(model) = target {
            if self.catalog_preview(pid) && !self.live_catalog_profile(pid) {
                return;
            }
            if self.panel(model).is_none() {
                self.studio.wanted = Some((pid, unit));
                self.studio.show_panel_error(ui, pid);
                return;
            }
        } else if target == Output::Mouse && self.mouse_preview() && !self.live_mouse() {
            return;
        }
        if !self.can_play_target(target) || self.scene_route(target) != Some((pid, unit)) {
            return;
        }
        let saved = self
            .startup_lighting()
            .get(&target)
            .filter(|s| s.endpoint == unit.endpoint(pid).folder())
            .map(|s| s.name.clone());
        let names = self.compatible_timelines(target);
        let id = ui.make_persistent_id("device-scene");
        let Some(mut name) = ui
            .data(|d| d.get_temp::<String>(id))
            .filter(|name| names.contains_key(name))
            .or_else(|| {
                playing
                    .map(|(_, name)| name)
                    .filter(|name| names.contains_key(name))
            })
            .or_else(|| saved.filter(|name| names.contains_key(name)))
            .or_else(|| names.keys().next().cloned())
        else {
            caption(ui, tr("Save a compatible scene in Gamer Room first."));
            return;
        };
        caption(
            ui,
            tr("Play live until stopped or the active slot changes. Stored lighting stays intact."),
        );
        ComboBox::from_id_salt(id)
            .width(ui.available_width().min(220.))
            .truncate()
            .selected_text(name.as_str())
            .show_ui(ui, |ui| {
                for n in names.keys() {
                    ui.selectable_value(&mut name, n.clone(), n);
                }
            })
            .response
            .on_hover_text(&name);
        ui.data_mut(|d| d.insert_temp(id, name.clone()));
        let safe = names[&name];
        let label = match target {
            Output::Mouse => tr("Play on mouse").to_owned(),
            Output::Dock => tr("Play on dock").to_owned(),
            Output::Product(_) => trf!("Play on {0}", output_name(target)),
        };
        ui.push_id((id, &name, self.studio.revision), |ui| {
            if ui
                .add_enabled(self.scene_ready(), Button::new(label).wrap())
                .clicked()
            {
                let program = Program::Layers(self.timelines()[&name].clone());
                self.start_scene(name.clone(), [(target, program)].into(), false);
            }
        });
        self.startup_checkbox(ui, target, Some(&name), safe);
    }
}

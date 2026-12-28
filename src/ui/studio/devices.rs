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
    // Studio can address several devices while none of their editors is open.
    // A fresh panel can prove the active slot, but cannot authorize a preview.
    pub(super) fn panel_playback_profile(&self, panel: &Panel) -> Option<(&str, bool)> {
        let pid = panel.pid;
        let model = PRODUCTS.get(&pid)?.model;
        let slot = panel.slot();
        let local = self.live_catalog_profile(pid);
        if self.product.opened(pid) && self.catalog_preview(pid) && !local
            || crate::catalog::restore::multi_slot(pid) && slot.is_none()
            || slot.is_some_and(|key| {
                self.active_catalog_slot(pid).is_some_and(|id| id != key.id)
                    || self
                        .switching
                        .identities
                        .get(&pid)
                        .is_some_and(|s| s != key)
            })
        {
            return None;
        }
        let set = self.library.products.get(&model);
        let selected = set.map_or("Default", |set| set.selected.as_str());
        if set.is_some_and(|set| !set.entries.contains_key(selected))
            || !local
                && (self.catalog_inactive(pid, false)
                    || slot.is_some_and(|key| {
                        set.is_some_and(|set| set.onboard.contains_key(&key.id))
                    }))
                && slot.is_none_or(|key| self.catalog_slot_profile(pid, key) != Some(selected))
        {
            return None;
        }
        Some((selected, local))
    }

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
                    let program = saved_playback(t);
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
    pub(in crate::ui) fn scene_scope(&self, target: Output) -> Id {
        let route = self.scene_route(target);
        let allowed = route.is_some_and(|(pid, unit)| {
            self.hardware.allows_lighting(pid) && self.hardware.allows_lighting(unit.pid)
        });
        let id = Id::new(("studio-scene", target, route, allowed));
        let slot = |s: &Slot| Id::new((s.id, &s.label, s.identity));
        match target {
            Output::Product(model) => self.panel(model).map_or(id, |panel| {
                id.with((
                    self.card_scope(&PRODUCTS[&panel.pid]),
                    panel.slot().map(slot),
                    panel.lighting_map(),
                    crate::catalog::strips::spec(panel.pid)
                        .and_then(|_| self.prepared_panel(model)?.port_map()),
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

    pub(super) fn scene_command_scope(&self, targets: impl IntoIterator<Item = Output>) -> Id {
        let state = self.studio.playback_scope().with(self.studio.revision);
        targets
            .into_iter()
            .fold(state, |id, t| id.with(self.scene_scope(t)))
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
            .filter(|s| s.scope.endpoint == unit.endpoint(pid).folder())
            .map(|s| s.name.clone());
        let current = self.studio.running(target).and_then(|(_, run)| {
            let timeline = self.timelines().get(&run.title)?;
            same_playback(timeline, run.targets.get(&target)?).then(|| run.title.clone())
        });
        let names = self.compatible_timelines(target);
        let id = ui.make_persistent_id("device-scene");
        let Some(mut name) = ui
            .data(|d| d.get_temp::<String>(id))
            .filter(|name| names.contains_key(name))
            .or_else(|| current.filter(|name| names.contains_key(name)))
            .or_else(|| saved.filter(|name| names.contains_key(name)))
            .or_else(|| names.keys().next().cloned())
        else {
            caption(ui, tr("Save a compatible scene in Chroma Studio first."));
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
        ui.push_id(
            (
                id,
                &name,
                self.studio.revision,
                self.studio.playback_scope(),
            ),
            |ui| {
                if ui
                    .add_enabled(self.scene_ready(), Button::new(label).wrap())
                    .clicked()
                {
                    let program = saved_playback(&self.timelines()[&name]);
                    self.start_scene(name.clone(), [(target, program)].into(), false);
                }
            },
        );
        self.startup_checkbox(ui, target, Some(&name), safe);
    }
}

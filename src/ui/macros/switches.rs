use super::*;
use crate::bindings::switch::{Action, Scene, scene_revision};
use std::collections::BTreeMap;

impl App {
    pub(super) fn macro_target(&self, ui: &mut Ui, selected: &Action) -> Option<Step> {
        if let Action::Choose { source, .. } = selected
            && !source.is_null()
        {
            caption(
                ui,
                tr(
                    "Choose the local target for this imported action. List positions can change between installations.",
                ),
            );
            for (key, title) in [
                ("name", tr("Device")),
                ("localProfile", tr("Local profile")),
                ("localLighting", tr("Switch lighting")),
                ("guid", tr("Profile ID")),
                ("DPIndex", tr("Device index")),
                ("RadioIndex", tr("Option")),
                ("PIndex", tr("Profile index")),
                ("Switch", tr("Switch lighting")),
                ("EffectIndex", tr("Effect index")),
                ("LIndex", tr("Lighting index")),
                ("LId", tr("Lighting ID")),
            ] {
                if let Some(value) = source
                    .get(key)
                    .or_else(|| source["Option"].get(key))
                    .filter(|v| v.is_number() || v.is_string() || v.is_boolean())
                {
                    ui.add(
                        Label::new(format!(
                            "{title} · {}",
                            value
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| value.to_string())
                        ))
                        .wrap(),
                    );
                }
            }
            ui.separator();
        }
        if let Action::Profile { scene, .. } = selected {
            let mut after = scene.clone();
            overline(ui, tr("Switch lighting with this profile"));
            let label = scene.as_ref().map_or_else(
                || tr("Off").to_owned(),
                |s| format!("{} · {}", studio::output_name(s.target), s.name),
            );
            ComboBox::from_id_salt("profile-scene")
                .width(ui.available_width().min(244.))
                .truncate()
                .selected_text(&label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut after, None, tr("Off"));
                    let scenes = self.room_scenes();
                    let mut available = false;
                    for target in self.scene_outputs() {
                        if !self.can_play_target(target) {
                            continue;
                        }
                        for (name, scene) in &scenes {
                            if !self.scene_supported(scene, target) {
                                continue;
                            }
                            let Ok(revision) = scene_revision(scene) else {
                                continue;
                            };
                            available = true;
                            let value = Scene {
                                target,
                                name: name.clone(),
                                revision,
                            };
                            ui.selectable_value(
                                &mut after,
                                Some(value),
                                format!("{} · {name}", studio::output_name(target)),
                            );
                        }
                    }
                    if !available {
                        caption(ui, tr("Save a compatible scene in Chroma Studio first."));
                    }
                })
                .response
                .on_hover_text(label);
            if &after != scene {
                let mut next = selected.clone();
                if let Action::Profile { scene, .. } = &mut next {
                    *scene = after;
                }
                return Some(Step::Switch(Box::new(next)));
            }
            ui.separator();
        }
        let mut result = None;
        let mut choice = |ui: &mut Ui, action: Action, label: String| {
            if ui
                .add(Button::selectable(*selected == action, label).wrap())
                .clicked()
            {
                result = Some(Step::Switch(Box::new(action)));
            }
        };
        if selected.lighting() {
            let mut available = false;
            let scenes = self.room_scenes();
            for target in self.scene_outputs() {
                if !self.can_play_target(target) {
                    continue;
                }
                let mut first = true;
                for (name, scene) in &scenes {
                    if !self.scene_supported(scene, target) {
                        continue;
                    }
                    let Ok(revision) = scene_revision(scene) else {
                        continue;
                    };
                    if first {
                        overline(ui, studio::output_name(target));
                        first = false;
                    }
                    available = true;
                    choice(
                        ui,
                        Action::Lighting {
                            target,
                            name: name.clone(),
                            revision,
                        },
                        name.clone(),
                    );
                }
            }
            if !available {
                caption(
                    ui,
                    tr("Connect a lighting device and save a compatible scene in Chroma Studio."),
                );
            }
        } else {
            let local = match selected {
                Action::Local(target) => Some(target.as_ref()),
                _ => None,
            };
            let source = match selected {
                Action::Choose { source, .. } => Some(source),
                _ => None,
            };
            if let Some(target) = self.local_profile_picker(ui, local, source) {
                return Some(Step::Switch(Box::new(Action::Local(target))));
            }
            let mut available = BTreeMap::new();
            for item in self.stored_choices() {
                available
                    .entry(item.model)
                    .or_insert_with(Vec::new)
                    .push(item);
            }
            if available.is_empty()
                && self.linkable_keys(false).is_empty()
                && self.linkable_keys(true).is_empty()
            {
                caption(
                    ui,
                    tr("Connect a device and store its profiles in Onboard Profiles first."),
                );
            }
            for (model, items) in available {
                overline(ui, &games::device_name(model));
                if items.len() > 1 {
                    for (backward, wrap) in
                        [(false, false), (true, false), (false, true), (true, true)]
                    {
                        let target = Action::Navigate {
                            model,
                            backward,
                            wrap,
                        };
                        let label = target.label();
                        choice(ui, target, label);
                    }
                }
                for item in items {
                    let text = if crate::catalog::onboard::bluetooth(item.pid) {
                        format!("{} · {}", item.stored_label(), tr("Bluetooth Low Energy"))
                    } else {
                        item.stored_label()
                    };
                    let Some((slot, bluetooth)) = item.macro_slot(&self.library) else {
                        ui.add_enabled(false, Label::new(text).wrap())
                            .on_disabled_hover_text(tr(
                                "Use USB or the receiver to store a profile.",
                            ));
                        continue;
                    };
                    choice(
                        ui,
                        Action::Profile {
                            model,
                            slot: slot.clone(),
                            bluetooth,
                            name: item.name,
                            scene: match selected {
                                Action::Profile {
                                    model: active,
                                    scene,
                                    ..
                                } if *active == model => scene.clone(),
                                _ => None,
                            },
                        },
                        text,
                    );
                }
            }
        }
        result
    }
}

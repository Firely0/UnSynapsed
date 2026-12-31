//! Shared review for global shortcuts, inter-device assignments and
//! desktop macro steps. Neither type of picker ever changes a game link.
use super::*;
use crate::bindings::switch::{Scene, scene_revision};

#[derive(Default, Clone)]
struct Picker {
    key: Option<LocalKeys>,
    program: Option<[u8; 32]>,
    scene: Option<Scene>,
}

impl Picker {
    fn new(selected: Option<&Local>, source: Option<&serde_json::Value>) -> Self {
        if let Some(local) = selected {
            return Self {
                key: Some(LocalKeys {
                    model: local.model,
                    profile: local.name.clone(),
                }),
                program: Some(local.program),
                scene: local.scene.clone(),
            };
        }
        // An imported, resolved name is just a suggestion. Program and
        // lighting authority can only come from an explicit local choice.
        let key = source.and_then(|source| {
            Some(LocalKeys {
                model: source["targetModel"].as_u64()?.try_into().ok()?,
                profile: source["localProfile"].as_str()?.to_owned(),
            })
        });
        Self {
            key,
            ..Default::default()
        }
    }
}

fn profile_label(k: &LocalKeys) -> String {
    format!("{} · {}", device_name(k.model), k.profile)
}

fn scene_label(s: &Scene) -> String {
    format!("{} · {}", studio::output_name(s.target), s.name)
}

impl App {
    pub(in crate::ui) fn local_profile_picker(
        &self,
        ui: &mut Ui,
        selected: Option<&Local>,
        source: Option<&serde_json::Value>,
    ) -> Option<Box<Local>> {
        let id = ui.make_persistent_id((
            "local-switch",
            selected.map(|s| s.approval),
            source.and_then(|s| s["guid"].as_str()),
        ));
        let mut result = None;
        CollapsingHeader::new(tr("Local profile"))
            .id_salt(id)
            .default_open(selected.is_some())
            .show(ui, |ui| {
                let mut draft = ui
                    .data(|data| data.get_temp::<Picker>(id))
                    .unwrap_or_else(|| Picker::new(selected, source));
                result = self.review_local_picker(ui, &mut draft);
                ui.data_mut(|data| data.insert_temp(id, draft));
            });
        result
    }

    fn review_local_picker(&self, ui: &mut Ui, draft: &mut Picker) -> Option<Box<Local>> {
        caption(
            ui,
            tr(
                "Use this profile until the selected app loses focus. Only the software controls below replace the current local mappings. Review device changes separately in Linked Games.",
            ),
        );
        let profiles = [false, true]
            .into_iter()
            .flat_map(|mouse| self.linkable_keys(mouse))
            .collect::<Vec<_>>();
        if profiles.is_empty() {
            caption(
                ui,
                tr("Connect an assignable device or create a local profile in Devices & Modules."),
            );
            return None;
        }
        ComboBox::from_id_salt("local-target")
            .width(ui.available_width().min(320.))
            .truncate()
            .selected_text(
                draft
                    .key
                    .as_ref()
                    .map_or_else(|| tr("Choose a profile").into(), profile_label),
            )
            .show_ui(ui, |ui| {
                for key in profiles {
                    let name = profile_label(&key);
                    ui.selectable_value(&mut draft.key, Some(key), name);
                }
            });
        let games = self
            .game_links()
            .iter()
            .filter_map(|(id, game)| Some((game.shortcut_id()?, id, game)))
            .collect::<Vec<_>>();
        if games.is_empty() {
            caption(ui, tr("Add an application file in Linked Games first."));
            return None;
        }
        let label = games
            .iter()
            .find(|(hash, _, _)| Some(*hash) == draft.program)
            .map_or(tr("Choose a game"), |(_, id, game)| game.title(id));
        ComboBox::from_id_salt("local-program")
            .width(ui.available_width().min(320.))
            .truncate()
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (hash, id, game) in games {
                    ui.selectable_value(&mut draft.program, Some(hash), game.title(id))
                        .on_hover_text(game.executable(id));
                }
            });
        let review = match self.local_review(draft.key.clone()?, draft.program?, None) {
            Ok(review) => review,
            Err(error) => {
                caption(ui, notice(format!("{error:#}")));
                return None;
            }
        };
        caption(ui, review.path.display().to_string());
        let c = &review.config;
        let mouse = PRODUCTS
            .get(&review.local.model)
            .is_some_and(|p| p.family == "Mouse");
        caption(ui, notice(c.warning(mouse)));
        #[cfg(target_os = "macos")]
        crate::ui::desktop::mac_permissions::local_input(ui);
        caption(ui, tr("Games using raw input may ignore these mappings."));
        for row in c.assigned() {
            ui.label(labels::assignment(row));
        }
        for [a, b] in &c.pairs {
            ui.label(trf!(
                "Snap Tap   {0} + {1}",
                crate::bindings::key_name(*a),
                crate::bindings::key_name(*b)
            ));
        }
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(desc) = c.blocked_labels() {
            ui.label(trf!("Disabled    {0}", desc));
        }
        for (model, skip) in c.skipped_by_device() {
            caption(
                ui,
                trf!(
                    "Skipped    {0} · {1}",
                    device_name(model),
                    labels::skipped(skip)
                ),
            );
        }
        let mut candidate = review.local;
        if !self.hardware.lighting_disabled || draft.scene.is_some() {
            caption(ui, tr("Switch lighting with this profile"));
            ComboBox::from_id_salt("local-scene")
                .width(ui.available_width().min(320.))
                .truncate()
                .selected_text(
                    draft
                        .scene
                        .as_ref()
                        .map_or_else(|| tr("Off").to_string(), scene_label),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut draft.scene, None, tr("Off"));
                    let scenes = self.room_scenes();
                    for target in self
                        .scene_outputs()
                        .into_iter()
                        .filter(|t| self.can_play_target(*t))
                    {
                        for (name, scene) in &scenes {
                            if self.scene_supported(scene, target)
                                && let Ok(revision) = scene_revision(scene)
                            {
                                let s = Scene {
                                    target,
                                    name: name.clone(),
                                    revision,
                                };
                                let title = scene_label(&s);
                                ui.selectable_value(&mut draft.scene, Some(s), title);
                            }
                        }
                    }
                });
            if let Some(s) = &draft.scene
                && !self.room_scenes().get(&s.name).is_some_and(|v| {
                    self.can_play_target(s.target)
                        && self.scene_supported(v, s.target)
                        && scene_revision(v).ok() == Some(s.revision)
                })
            {
                caption(
                    ui,
                    tr("The lighting scene changed. Select it again in Macro."),
                );
                return None;
            }
            candidate.scene = draft.scene.clone();
        }
        command(ui, tr("Use profile"))
            .clicked()
            .then(|| Box::new(candidate))
    }
}

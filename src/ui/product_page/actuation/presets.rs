use super::*;
use eframe::egui;
use table::presets::{self, Preset, Source};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Choice {
    Preset(Preset),
    Local(String),
}

impl Choice {
    fn label(&self) -> String {
        match self {
            Self::Local(name) => format!("{} · {name}", tr("Profile")),
            Self::Preset(preset) => match preset {
                Preset::Factory => tr("Factory Default").into(),
                Preset::Fps => tr("FPS Rapid Trigger").into(),
                Preset::Analog => tr("Analog WASD").into(),
                Preset::Racing => tr("Racing").into(),
                Preset::High => tr("High Sensitivity").into(),
                Preset::General => tr("General").into(),
                Preset::Niko => format!("NiKo · {}", tr("FPS Rapid Trigger")),
                Preset::Sentinels => format!("Sentinels · {}", tr("FPS Rapid Trigger")),
                Preset::Keymap(id) => trf!("Keymap {0}", id),
            },
        }
    }
}

fn key_values(key: Switch) -> String {
    let mut values = Vec::new();
    if let Some(point) = key.point {
        values.push(format!("{} {}", tr("Actuation Point"), mm(point)));
        if let Some(raw) = key.release {
            values.push(format!(
                "{} {:.3} mm",
                tr("Release"),
                f32::from(raw) / f32::from(table::TENTH) / 10.
            ));
        }
    }
    if let Some(r) = key.rapid {
        let state = if r.enabled { tr("On") } else { tr("Off") };
        let sensitivity = if r.up == r.down {
            mm(r.up)
        } else {
            format!(
                "{} {} · {} {}",
                tr("Upstroke"),
                mm(r.up),
                tr("Downstroke"),
                mm(r.down)
            )
        };
        values.push(format!("{} {state} · {sensitivity}", tr("Rapid Trigger")));
    }
    values.join(" · ")
}

fn show_patch(ui: &mut Ui, p: &Product, patch: &Tuning) {
    let mut groups: Vec<(Switch, Vec<String>)> = vec![];
    for b in &p.layout().buttons {
        if let Some(&key) = patch.keys.get(&b.id) {
            let label = input_caption(&b.label);
            if let Some((_, keys)) = groups.iter_mut().find(|(k, _)| *k == key) {
                keys.push(label);
            } else {
                groups.push((key, vec![label]));
            }
        }
    }
    egui::ScrollArea::vertical()
        .id_salt("switch-preview")
        .max_height(190.)
        .show(ui, |ui| {
            for (key, names) in groups {
                ui.label(key_values(key));
                caption(ui, names.join(", "));
            }
            if let Some(on) = patch.continuous {
                ui.label(format!(
                    "{} · {}",
                    tr("Continuous Rapid Trigger"),
                    if on { tr("On") } else { tr("Off") }
                ));
            }
        });
}

impl Switches {
    pub(super) fn presets(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        profiles: Option<&Profiles>,
        ready: bool,
    ) -> Option<Tuning> {
        if !table::rapid(p.pid) {
            return None;
        }
        let mut apply = None;
        ui.add_space(10.);
        egui::CollapsingHeader::new(tr("Switch presets"))
            .id_salt(("switch-presets", p.pid))
            .show(ui, |ui| {
                if self.selected.is_empty() {
                    caption(ui, tr("Select keys above to adjust the press distance."));
                    return;
                }
                let profile = profiles.map_or("Default", |set| &set.selected);
                let local_map = profiles.and_then(|set| crate::product::keymaps::member(set, profile)).map(|m|m.id);
                let live = self.live.as_deref();
                let map = live.and_then(SwitchState::active_keymap);
                if map.zip(local_map).is_some_and(|(a,b)| a != b) {
                    caption(ui,tr("Keymap changed. Refresh and review again."));
                    return;
                }
                let mut choices: Vec<_> = presets::sources(p, live, local_map).into_iter().map(Choice::Preset).collect();
                if let Some(set) = profiles {
                    for (name, prefs) in &set.preferences {
                        if set.entries.contains_key(name) && !Tuning::local(p,prefs).keys.is_empty() {
                            choices.push(Choice::Local(name.clone()));
                        }
                    }
                }
                if choices.is_empty() {
                    caption(ui, tr("No switch preset for this keymap."));
                    return;
                }
                let selection = self.preset.get_or_insert_with(|| choices[0].clone());
                if !choices.contains(selection) {
                    *selection = choices[0].clone();
                }
                let target = (p.pid, profile, map.or(local_map), self.read_generation);
                ui.push_id(target, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Preset"));
                        ComboBox::from_id_salt("source")
                            .width(ui.available_width().min(320.))
                            .truncate()
                            .selected_text(selection.label())
                            .show_ui(ui, |ui| {
                                for source in choices {
                                    let label = source.label();
                                    ui.selectable_value(selection, source, label);
                                }
                            });
                    });
                    caption(ui, tr("Only the switch settings shown below will change. Key assignments stay the same."));
                    let saved;
                    let source = match selection {
                        Choice::Preset(preset) => Source::Preset(*preset),
                        Choice::Local(name) => {
                            let Some(prefs) = profiles.and_then(|set|set.preferences.get(name)) else {return};
                            saved = Tuning::local(p,prefs);
                            Source::Saved(&saved)
                        }
                    };
                    let Some(patch) = presets::preview(p, &self.selected, source) else {
                        caption(ui,tr("No saved switch settings for these keys."));
                        return;
                    };
                    show_patch(ui,p,&patch);
                    ui.horizontal_wrapped(|ui| {
                        if ui.push_id((&*selection, &self.selected), |ui| primary(ui,tr("Apply to selected keys"),ready)).inner {
                            apply = Some(patch);
                        }
                        ui.label(format!("{} · {profile}",tr("Profile")));
                        if let Some(id) = map.or(local_map) {
                            ui.label(trf!("Keymap {0}", id));
                        }
                    });
                });
            });
        apply
    }
}

use super::*;
pub(super) fn preset_name(id: u32, name: &str) -> &str {
    if id == 1 && name == "Default Preset" {
        tr("Default Preset")
    } else {
        name
    }
}

impl State {
    pub(super) fn presets(&mut self, app: &mut App, ui: &mut Ui, bank: &mut Bank) {
        ui.horizontal_wrapped(|ui| {
            overline(ui, tr("PRESET"));
            let before = bank.current;
            ComboBox::from_id_salt("stream-mix-preset")
                .selected_text(preset_name(bank.current, &bank.presets[&bank.current].name))
                .width(220.)
                .truncate()
                .show_ui(ui, |ui| {
                    for (&id, p) in &bank.presets {
                        ui.selectable_value(&mut bank.current, id, preset_name(id, &p.name));
                    }
                });
            if bank.current != before {
                self.dialog = None;
            }
            ui.menu_button("•••", |ui| {
                for (text, copy) in [(tr("Add"), false), (tr("Duplicate"), true)] {
                    if ui.button(text).clicked() {
                        if let Err(e) = bank.add(copy) {
                            app.info(e.to_string());
                        } else {
                            self.dialog =
                                Some(Dialog::Rename(bank.presets[&bank.current].name.clone()));
                        }
                        ui.close();
                    }
                }
                if ui.button(tr("Rename")).clicked() {
                    self.dialog = Some(Dialog::Rename(bank.presets[&bank.current].name.clone()));
                    ui.close();
                }
                if ui.button(tr("Reset")).clicked() {
                    self.dialog = Some(Dialog::Reset);
                    ui.close();
                }
                if ui
                    .add_enabled(bank.presets.len() > 1, Button::new(tr("Delete")))
                    .clicked()
                {
                    self.dialog = Some(Dialog::Remove);
                    ui.close();
                }
            });
            ui.add_space(12.);
            overline(ui, tr("PRESET SHORTCUT"));
            ui.push_id(bank.current, |ui| {
                ui.add_enabled_ui(
                    app.mixer_presets().presets.contains_key(&bank.current),
                    |ui| {
                        app.preset_shortcut(ui, shortcuts::Destination::Mixer(bank.current));
                    },
                );
            });
        });
        if matches!(self.dialog, None | Some(Dialog::Start)) {
            return;
        }
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            let current = bank.current;
            match &mut self.dialog {
                Some(Dialog::Rename(name)) => {
                    let resp = ui.add(
                        TextEdit::singleline(name)
                            .char_limit(100)
                            .desired_width(200.),
                    );
                    let valid = !name.trim().is_empty()
                        && name.trim().len() <= 100
                        && !name.chars().any(char::is_control)
                        && !bank.presets.iter().any(|(&i, p)| {
                            i != current
                                && p.name.trim().to_lowercase() == name.trim().to_lowercase()
                        });
                    if !valid {
                        caption(ui, tr("Use a unique name up to 100 bytes."));
                    }
                    if primary(ui, tr("Save"), valid)
                        || valid && resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        bank.presets.get_mut(&current).unwrap().name = name.trim().into();
                        close = true;
                    }
                }
                Some(Dialog::Reset) => {
                    ui.label(tr(
                        "Reset levels and clear the audio devices in this preset?",
                    ));
                    if command(ui, tr("Reset preset")).clicked() {
                        let p = bank.presets.get_mut(&current).unwrap();
                        *p = Preset {
                            name: std::mem::take(&mut p.name),
                            ..Default::default()
                        };
                        close = true;
                    }
                }
                Some(Dialog::Remove) => {
                    ui.label(trf!(
                        "Delete {0} and its preset shortcuts?",
                        bank.presets[&current].name
                    ));
                    if command(ui, tr("Delete preset")).clicked() {
                        if let Err(e) = bank.remove() {
                            app.info(e.to_string());
                        }
                        close = true;
                    }
                }
                _ => {}
            }
            close |= command(ui, tr("Cancel")).clicked();
        });
        if close {
            self.dialog = None;
        }
    }
}

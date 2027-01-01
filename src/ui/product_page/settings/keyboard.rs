//! Local keyboard preferences. The caller keeps hardware-backed function
//! rows on the normal device-control path.
use super::*;

impl App {
    pub(super) fn typing_mode_card(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        use crate::game_input::typing;
        let field = typing::field();
        let old = typing::enabled(form.get(&field));
        let mut on = old;
        ui.horizontal_wrapped(|ui| {
            for value in [false, true] {
                radio_value(ui, &mut on, value, tr(typing::mode(value)));
            }
        });
        if old != on {
            form.set(field.clone(), Preference::Choice(typing::mode(on).into()));
            self.save_completed_preferences(p, form, &[field]);
        }
        caption(
            ui,
            tr(
                "Typing Mode pauses local assignments and keeps your custom profile. Onboard assignments stay in place.",
            ),
        );
        caption(
            ui,
            tr(
                "During live switch playback, press Fn + Ctrl + Esc in the linked game to switch modes.",
            ),
        );
    }

    pub(super) fn function_row_card(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        form: &mut Form,
        field: String,
    ) {
        let current = self.function_row(p, None);
        let labels = hardware::FUNCTION_ROW_OPTIONS;
        #[cfg(any(windows, target_os = "linux"))]
        if crate::product::function_row::software_media(p) {
            let choice = hardware::function_row_choice(ui, current.multimedia);
            let external = p.family == "Keyboard";
            if external {
                caption(
                    ui,
                    tr(
                        "Use Fn + Esc on the keyboard to switch rows if supported. Match the editor to the active row.",
                    ),
                );
                if current.multimedia {
                    caption(
                        ui,
                        tr(
                            "Only enable shortcuts if the keyboard sends F1–F10. They apply to all keyboards while UnSynapsed runs and can open apps. Fn, F11 and F12 stay unchanged.",
                        ),
                    );
                }
            } else {
                caption(
                    ui,
                    tr(
                        "Multimedia Keys registers F1–F11 without modifiers on all keyboards while UnSynapsed runs. Existing shortcuts take priority. Fn and F12 keep their normal behavior.",
                    ),
                );
            }
            if let Some(choice) = choice {
                form.set(field.clone(), Preference::Choice(labels[choice].into()));
                if self.save_completed_preferences(p, form, &[field])
                    && !self.product.preview
                    && (!external || choice == 0)
                    && (choice == 0 || self.media_connection(p.pid).is_some())
                    && let Some(s) = self.library.products.get(&p.model)
                {
                    self.approve_media(p.pid, s.selected.clone(), choice == 1);
                }
            } else if current.multimedia
                && !self.product.preview
                && let Some(s) = self.library.products.get(&p.model)
            {
                let approved = self.media_approved(p.pid, &s.selected);
                if !approved && self.media_connection(p.pid).is_none() {
                    caption(
                        ui,
                        if external {
                            tr("Connect and wake the keyboard first.")
                        } else {
                            tr(
                                "Could not identify the built-in controller. Refresh the device list.",
                            )
                        },
                    );
                    return;
                }
                let label = if approved {
                    tr("Pause multimedia shortcuts")
                } else {
                    tr("Enable multimedia shortcuts")
                };
                if command(ui, label).clicked() {
                    self.approve_media(p.pid, s.selected.clone(), !approved);
                }
                match self.media_unavailable(p.pid) {
                    None if approved => caption(ui, tr("Multimedia shortcut unavailable.")),
                    Some(unavailable) if !unavailable.is_empty() => caption(
                        ui,
                        trf!("Unavailable shortcuts · {0}", unavailable.join(", ")),
                    ),
                    _ => {}
                }
            }
            return;
        }
        self.local_gesture(ui, p, form, |ui, form| {
            let multimedia = match form.get(&field) {
                Some(Preference::Choice(name)) => name == labels[1],
                _ => current.multimedia,
            };
            if let Some(choice) = hardware::function_row_choice(ui, multimedia) {
                form.set(field, Preference::Choice(labels[choice].into()))
            }
        });
        caption(
            ui,
            if p.model == 0x0277 {
                tr(
                    "Use Fn + Esc on the keyboard to switch rows if supported. Match the editor to the active row.",
                )
            } else {
                tr("This changes the editor layout only. Both layers keep their assignments.")
            },
        );
    }
}

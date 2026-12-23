//! One shared setting for the two Hypershift side switches.
use super::*;
use crate::launcher::Launch;
use crate::product::boss::{self, Action};

impl App {
    pub(super) fn boss_card(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        let local = Profiles::default();
        let set = self.library.products.get(&p.model).unwrap_or(&local);
        let prefs = set.preferences.get(&set.selected);
        let selected = prefs.and_then(Action::selected).unwrap_or(Action::Minimize);
        let keys = boss::BUTTONS
            .into_iter()
            .filter(|id| boss::eligible(set, id))
            .collect::<Vec<_>>();
        let message = match keys.as_slice() {
            [] => {
                "Both Hypershift buttons have custom actions. Clear a local assignment to use Boss Key."
            }
            ["Button4"] => "Hypershift + Mouse button 4",
            [_] => "Hypershift + Mouse button 5",
            _ => "Hypershift + Mouse buttons 4 and 5",
        };
        caption(ui, notice(message));
        let editing = self.assignment_pending() || self.product.assigning();
        let online = p.pid == boss::MODEL
            && !self.catalog_preview(p.pid)
            && self.hardware.selected == Some(p.pid)
            && self.hardware.connected.contains(&p.pid)
            && self.hardware.readings.iter().any(|(k, r, _)| {
                matches!(
                    (k, r),
                    (
                        crate::catalog::Control::Dpi { .. },
                        Ok(crate::catalog::Value::Dpi(..))
                    )
                )
            });
        if !online && !keys.is_empty() {
            caption(
                ui,
                tr("Editing this profile locally. Store it on the mouse to use these shortcuts."),
            );
        }
        if editing {
            caption(ui, tr("Finish the open assignment to edit Boss Key."));
        }
        let draft = ui.id().with(("boss-url", p.pid, &set.selected));
        let mut url = ui.data_mut(|d| d.remove_temp::<String>(draft));
        let mut picked = None;
        let mut site = None;
        let previous = keys.iter().find_map(|key| {
            let b = &set.entries.get(&set.selected)?[1].get(*key)?.binding;
            self.website_for_button(b)
        });
        ui.add_enabled_ui(
            !keys.is_empty() && !editing && self.pending.is_none(),
            |ui| {
                for a in Action::ALL {
                    if ui
                        .radio(
                            if url.is_some() {
                                a == Action::Website
                            } else {
                                a == selected
                            },
                            tr(a.label()),
                        )
                        .clicked()
                    {
                        if a == Action::Website {
                            url.get_or_insert_with(|| previous.clone().unwrap_or_default());
                        } else {
                            picked = Some(a);
                            url = None;
                        }
                    }
                    if a == Action::Website && (url.is_some() || selected == a && picked.is_none())
                    {
                        if let Some(input) = url.as_mut() {
                            ui.add(
                                TextEdit::singleline(input)
                                    .hint_text("https://")
                                    .char_limit(4096)
                                    .desired_width(ui.available_width()),
                            );
                            let valid = Launch::approve(input.trim(), true).ok();
                            ui.horizontal_wrapped(|ui| {
                                if primary(ui, tr("Save"), valid.is_some()) {
                                    site = valid;
                                    picked = Some(a);
                                }
                                if command(ui, tr("Cancel")).clicked() {
                                    url = None;
                                }
                            });
                        } else {
                            if let Some(ref address) = previous {
                                ui.label(address);
                            } else {
                                caption(ui, tr("Choose a website to enable this action."));
                            }
                            if ui.link(tr("Edit website")).clicked() {
                                url = Some(previous.clone().unwrap_or_default());
                            }
                        }
                        caption(ui, tr("Opens in your browser while UnSynapsed is running."));
                    }
                }
            },
        );
        if let Some(input) = url {
            ui.data_mut(|data| data.insert_temp(draft, input));
        }
        let Some(choice) = picked else { return };
        let binding = if let Some(site) = site {
            let Some(b) = self.propose(shortcuts::Destination::Launch(site)) else {
                self.info("Choose a free key in App Shortcuts first.");
                return;
            };
            b
        } else {
            self.reset_assignment_link();
            let Some(b) = choice.shortcut() else {
                return;
            };
            if self.linked_action(&b).is_some() {
                self.info("This shortcut is already used by App Shortcuts.");
                return;
            }
            b
        };
        let mut next = self.library.clone();
        let saved = next.products.entry(p.model).or_default();
        let Some(change) = boss::assign(saved, choice, &binding) else {
            self.reset_assignment_link();
            return;
        };
        let success = self.commit_button_link(Some(&binding), Some(next));
        self.reset_assignment_link();
        if !success {
            return;
        }
        ui.data_mut(|data| data.remove::<String>(draft));
        form.draft.remove(&Action::key());
        form.saved
            .insert(Action::key(), Preference::Choice(choice.label().into()));
        if online {
            self.send(Job::Boss(change));
        } else {
            self.hardware.message = "Boss Key saved locally.".into();
        }
    }
}

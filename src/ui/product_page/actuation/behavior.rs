//! Customize settings use the same verified slot as the Actuation tab.
use super::*;
use crate::game_keys::interrupt;
use std::collections::BTreeMap;
use table::behavior::{Interrupt, Zone, interrupts};

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<Interrupt>,
}
impl Editor {
    fn interruption(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        values: &Tuning,
        snapshot: Option<&SwitchState>,
        ready: bool,
    ) -> Option<Interrupt> {
        let mut edit = None;
        let local = interrupt::supported(p.pid);
        card(ui, |ui| {
            if let Some(e) = snapshot.and_then(|s| s.interruption_error.as_ref()) {
                heading(ui, tr("MACRO & KEYSTROKE INTERRUPTION"));
                caption(
                    ui,
                    trf!("Unable to read interruption settings. {0}", notice(e)),
                );
                return;
            }
            let mixed = snapshot.is_some_and(|s| s.mixed_interruption);
            let original = values.interruption.clone().unwrap_or_default();
            let mut rule = self.pending.take().unwrap_or_else(|| original.clone());
            let header = CardHeaderSwitch::reserve(ui, tr("MACRO & KEYSTROKE INTERRUPTION"), None);
            caption(
                ui,
                if local {
                    tr(
                        "Stops local macros and dynamic keystrokes. Other keyboards can send the same key. Onboard playback is unchanged.",
                    )
                } else {
                    tr("Stop a macro or dynamic keystroke by pressing another key.")
                },
            );
            if mixed {
                ui.label(tr("The two interruption lists differ. Save replaces both with the macro list shown here."));
            }
            let mut cancel = false;
            ui.add_enabled_ui(ready, |ui| {
                header.show(ui, &mut rule.enabled, tr("Enable interruption"));
                ui.add_enabled_ui(rule.enabled, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if radio_value(ui, &mut rule.dedicated, false, tr("Any key")).changed() {
                            rule.keys.clear();
                        }
                        radio_value(ui, &mut rule.dedicated, true, tr("Dedicated keys"));
                    });
                });
                let keys: BTreeMap<_, _> = if local {
                    interrupt::keys(p)
                } else {
                    p.layout()
                        .buttons
                        .iter()
                        .filter_map(|b| Some((table::address(p, b)?, b.label.as_str())))
                        .collect()
                };
                if rule.dedicated {
                    ui.add_enabled_ui(rule.enabled, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let mut remove = None;
                            for (i, key) in rule.keys.iter().enumerate() {
                                if ui
                                    .button(format!("{}  ×", keys.get(key).unwrap_or(&"?")))
                                    .on_hover_text(tr("Remove key"))
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            }
                            if let Some(i) = remove {
                                rule.keys.remove(i);
                            }
                            if rule.keys.len() < 4 {
                                ComboBox::from_id_salt("add-interruption-key")
                                    .selected_text(tr("Add key"))
                                    .width(116.)
                                    .show_ui(ui, |ui| {
                                        for (&id, &name) in &keys {
                                            if !rule.keys.contains(&id)
                                                && ui.selectable_label(false, name).clicked()
                                            {
                                                rule.keys.push(id);
                                                ui.close();
                                            }
                                        }
                                    });
                            }
                        });
                        caption(ui, tr("Choose up to four keys on this keyboard."));
                    });
                }
                let valid = if local {
                    interrupt::validate(p, &rule)
                } else {
                    rule.validate(p.pid, &keys)
                };
                if let Err(e) = &valid {
                    caption(ui, notice(e.to_string()));
                }
                let dirty = rule != original;
                ui.horizontal_wrapped(|ui| {
                    if primary(
                        ui,
                        if local {
                            tr("SAVE LOCALLY")
                        } else {
                            tr("Save")
                        },
                        (mixed || dirty) && valid.is_ok(),
                    ) {
                        edit = Some(rule.clone());
                    }
                    cancel = ui.add_enabled(dirty, Button::new(tr("Cancel"))).clicked();
                });
            });
            if edit.is_none() && !cancel && rule != original {
                self.pending = Some(rule);
            }
        });
        edit
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        values: &Tuning,
        snapshot: Option<&SwitchState>,
        ready: bool,
        free: bool,
    ) -> Option<Tuning> {
        let mut delta = Tuning::default();
        let can_interrupt = if interrupt::supported(p.pid) {
            free
        } else {
            ready
        };
        if !table::behavior::zones(p.pid) {
            delta.interruption = self.interruption(ui, p, values, snapshot, can_interrupt);
            return (!delta.empty()).then_some(delta);
        }
        let have_keys = interrupts(p.pid) || interrupt::supported(p.pid);
        let split = have_keys || super::super::controller::available(p);
        shared_card_columns(ui, if have_keys { 2 } else { 1 }, split, |ui, index| {
            if index == 0 {
                card(ui, |ui| {
                    heading(ui, tr("SWITCH DEAD-ZONE"));
                    if let Some(e) = snapshot.and_then(|s| s.zone_error.as_ref()) {
                        caption(ui, trf!("Unable to read switch dead-zone. {0}", notice(e)));
                        return;
                    }
                    caption(
                        ui,
                        tr("Choose how the switches respond near the bottom of a press."),
                    );
                    ui.add_enabled_ui(ready, |ui| {
                        let zone = values.dead_zone.unwrap_or_default();
                        let labels = Zone::ALL.map(|v| tr(v.label()));
                        if let Some(index) = option_strip(ui, &labels, zone as usize) {
                            delta.dead_zone = Some(Zone::ALL[index]);
                        }
                    });
                });
            } else {
                delta.interruption = self.interruption(ui, p, values, snapshot, can_interrupt);
            }
        });
        (!delta.empty()).then_some(delta)
    }
}

//! Customize settings use the same verified slot as the Actuation tab.
use super::*;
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
        card(ui, |ui| {
            heading(ui, tr("MACRO & KEYSTROKE INTERRUPTION"));
            if let Some(e) = snapshot.and_then(|s| s.interruption_error.as_ref()) {
                caption(
                    ui,
                    trf!("Unable to read interruption settings. {0}", notice(e)),
                );
                return;
            }
            let mixed = snapshot.is_some_and(|s| s.mixed_interruption);
            let original = values.interruption.clone().unwrap_or_default();
            let mut rule = self.pending.take().unwrap_or_else(|| original.clone());
            caption(
                ui,
                tr("Stop a macro or dynamic keystroke by pressing another key."),
            );
            if mixed {
                ui.label(tr("The two interruption lists differ. Save replaces both with the macro list shown here."));
            }
            let mut cancel = false;
            ui.add_enabled_ui(ready, |ui| {
                ui.checkbox(&mut rule.enabled, tr("Enable interruption"));
                ui.add_enabled_ui(rule.enabled, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .radio_value(&mut rule.dedicated, false, tr("Any key"))
                            .changed()
                        {
                            rule.keys.clear();
                        }
                        ui.radio_value(&mut rule.dedicated, true, tr("Dedicated keys"));
                    });
                });
                let keys: BTreeMap<_, _> = p
                    .layout()
                    .buttons
                    .iter()
                    .filter_map(|b| Some((table::address(p, b)?, b.label.as_str())))
                    .collect();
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
                let valid = rule.validate(p.pid, &keys);
                if let Err(e) = &valid {
                    caption(ui, notice(e.to_string()));
                }
                let dirty = rule != original;
                ui.horizontal_wrapped(|ui| {
                    if primary(ui, tr("Save"), (mixed || dirty) && valid.is_ok()) {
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
    ) -> Option<Tuning> {
        let mut delta = Tuning::default();
        if !table::behavior::zones(p.pid) {
            delta.interruption = self.interruption(ui, p, values, snapshot, ready);
            return (!delta.empty()).then_some(delta);
        }
        let have_keys = interrupts(p.pid);
        ui.columns(if have_keys { 2 } else { 1 }, |cols| {
            card(&mut cols[0], |ui| {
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
                    ui.horizontal_wrapped(|ui| {
                        let mut zone = values.dead_zone.unwrap_or_default();
                        for v in Zone::ALL {
                            if ui.selectable_value(&mut zone, v, v.label()).changed() {
                                delta.dead_zone = Some(zone);
                            }
                        }
                    });
                });
            });
            if have_keys {
                delta.interruption = self.interruption(&mut cols[1], p, values, snapshot, ready);
            }
        });
        (!delta.empty()).then_some(delta)
    }
}

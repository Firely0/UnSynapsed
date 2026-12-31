//! The blocked shortcuts use the same physical switch IDs as key priority.
//! Save changes to all three custom combinations as one table.
use super::*;
use std::collections::BTreeMap;
use table::gaming::{self, Combo, Combos, Filter};

#[derive(Default)]
pub(super) struct Editor {
    pending: Option<Combos>,
}
fn key(ui: &mut Ui, id: &str, value: &mut u8, keys: &BTreeMap<u8, &str>, optional: bool) {
    let placeholder = if optional {
        tr("None")
    } else {
        tr("Select key")
    };
    ComboBox::from_id_salt(id)
        .width(118.)
        .selected_text(*keys.get(value).unwrap_or(&placeholder))
        .show_ui(ui, |ui| {
            if optional {
                ui.selectable_value(value, 0, tr("None"));
            }
            for (&code, &name) in keys {
                ui.selectable_value(value, code, name);
            }
        });
}
impl Editor {
    fn combinations(&mut self, ui: &mut Ui, p: &Product, original: Combos) -> Option<Combos> {
        let mut save = false;
        let mut cancel = false;
        let keys = p
            .layout()
            .buttons
            .iter()
            .filter_map(|b| Some((table::address(p, b)?, b.label.as_str())))
            .collect::<BTreeMap<_, _>>();
        let mut choices = self.pending.take().unwrap_or(original);
        for (i, entry) in choices.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mut enabled = entry.is_some();
                    if check_option(ui, &mut enabled, trf!("Disable combination {0}", i + 1))
                        .changed()
                    {
                        *entry = enabled.then(Combo::default);
                    }
                    if let Some(pair) = entry {
                        key(ui, "first", &mut pair.first, &keys, false);
                        ui.label("+");
                        let mut second = pair.second.unwrap_or_default();
                        key(ui, "second", &mut second, &keys, true);
                        pair.second = (second != 0).then_some(second);
                    }
                });
            });
        }
        let result = Filter {
            combos: Some(choices),
            ..Default::default()
        }
        .validate(p.pid, &keys);
        if let Err(e) = &result {
            caption(ui, notice(e.to_string()));
        }
        let dirty = choices != original;
        ui.horizontal_wrapped(|ui| {
            save = primary(ui, tr("Save"), dirty && result.is_ok());
            cancel = ui.add_enabled(dirty, Button::new(tr("Cancel"))).clicked();
        });
        if dirty && !save && !cancel {
            self.pending = Some(choices);
        }
        save.then_some(choices)
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        values: &Tuning,
        snapshot: Option<&SwitchState>,
        ready: bool,
    ) -> Filter {
        let mut delta = Filter::default();
        card(ui, |ui| {
            heading(
                ui,
                &format!("{} · {}", tr("GAMING MODE SHORTCUTS"), tr("On keyboard")),
            );
            if let Some(e) = snapshot.and_then(|s| s.gaming_error.as_ref()) {
                caption(ui, trf!("Unable to read Gaming Mode. {0}", notice(e)));
                return;
            }
            if gaming::available(p.pid) {
                caption(
                    ui,
                    tr(
                        "Choose which shortcuts to block when Gaming Mode is on. The Windows preset includes the Windows and Menu keys.",
                    ),
                );
            }
            ui.add_enabled_ui(ready, |ui| {
                if gaming::available(p.pid) {
                    ui.horizontal_wrapped(|ui| {
                        for (name, value, target) in [
                            ("Alt + Tab", values.gaming.tab, &mut delta.tab),
                            ("Alt + F4", values.gaming.f4, &mut delta.f4),
                            ("Alt + Space", values.gaming.space, &mut delta.space),
                        ] {
                            if name == "Alt + Space" && !gaming::space(p.pid) {
                                continue;
                            }
                            let mut on = value.unwrap_or_default();
                            if check_option(ui, &mut on, trf!("Disable {0}", name)).changed() {
                                *target = Some(on);
                            }
                        }
                    });
                }
                if gaming::custom(p.pid) {
                    ui.add_space(8.);
                    if let Some(e) = snapshot.and_then(|s| s.combo_error.as_ref()) {
                        caption(
                            ui,
                            trf!("Unable to read custom combinations. {0}", notice(e)),
                        );
                    } else {
                        if table::active_table_only(p.pid) {
                            super::live_only_hint(ui);
                        }
                        delta.combos =
                            self.combinations(ui, p, values.gaming.combos.unwrap_or_default());
                    }
                }
            });
        });
        delta
    }
}

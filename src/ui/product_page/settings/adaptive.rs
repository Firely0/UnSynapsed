//! Idle and motion settings. Profiles keep the local choices. A change
//! enables just that option on the verified current connection. Starting
//! all saved rules requires the explicit Start action.
use super::*;
use crate::catalog::{
    onboard,
    scenes::{
        self,
        adaptive::{Options, Request, Settings, options, wireless},
    },
};

const OFF: &str = "Switch Off Lighting";
const DIM: &str = "Smart Dimming";
pub(super) fn panel(pid: u16, name: &str) -> bool {
    matches!(name, OFF | DIM) && scenes::adaptive::candidate(pid)
}
fn pref(group: &str, label: &str) -> String {
    key("Lighting", group, label)
}
fn merge(mut active: Options, saved: Options, keys: &[String]) -> Options {
    if keys.contains(&pref(OFF, "Display Off")) {
        active.display = saved.display;
    }
    if keys.contains(&pref(OFF, "Idle")) || keys.contains(&pref(OFF, "Idle Timeout")) {
        active.minutes = saved.minutes;
    }
    if keys.contains(&pref(DIM, "Enabled")) || keys.contains(&pref(DIM, "Dimming")) {
        active.moving = saved.moving;
    }
    active
}
impl App {
    fn rule_target(&self, p: &Product, values: &Preferences) -> Option<Settings> {
        if !self.hardware.connected.contains(&p.pid)
            || self.product.preview
            || self.catalog_preview(p.pid)
        {
            return None;
        }
        let slot = if onboard::spec(p.pid).is_some_and(|s| s.slots > 1) {
            let slot = self.switching.identities.get(&p.pid)?;
            if Some(slot.id) != self.active_catalog_slot(p.pid) {
                return None;
            }
            Some(slot.clone())
        } else {
            None
        };
        Some(Settings {
            profile: self
                .library
                .products
                .get(&p.model)
                .map(|s| s.selected.clone())
                .unwrap_or_else(|| "Default".into()),
            options: options(p.model, values, wireless(p.pid, &self.hardware.radios)),
            slot,
        })
    }
    pub(super) fn lighting_preferences_changed(
        &mut self,
        p: &Product,
        values: &Preferences,
        keys: &[String],
    ) {
        if self.hardware.lighting_disabled
            || crate::catalog::system::dual_power(p.pid)
            || !scenes::adaptive::candidate(p.pid)
            || self.pending.is_some()
        {
            return;
        }
        let Some(mut target) = self.rule_target(p, values) else {
            return;
        };
        let status = self.hardware.lighting_rules.get(&p.pid);
        let previous = status
            .filter(|old| old.profile == target.profile && old.slot == target.slot)
            .map(|r| r.options)
            .unwrap_or_default();
        target.options = merge(previous, target.options, keys);
        if target.options != previous {
            self.send(Job::LightingRule(Request {
                pid: p.pid,
                target: target.options.enabled().then_some(target),
            }));
        }
    }
    pub(super) fn light_rule_card(&mut self, ui: &mut Ui, p: &Product, g: &Group, form: &mut Form) {
        let dim = g.name == DIM;
        let motion = wireless(p.pid, &self.hardware.radios);
        self.local_gesture(ui, p, form, |ui, form| {
            for field in &g.fields {
                let k = pref(g.name, &field.label);
                let enabled = match field.label.as_str() {
                    "Idle Timeout" => {
                        matches!(form.get(&pref(OFF, "Idle")), Some(Preference::Toggle(true)))
                    }
                    "Dimming" => matches!(
                        form.get(&pref(DIM, "Enabled")),
                        Some(Preference::Toggle(true))
                    ),
                    _ => true,
                };
                let default = Preference::Choice("25%".into());
                ui.push_id(&k, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        let value = form
                            .get(&k)
                            .or_else(|| (field.label == "Dimming").then_some(&default));
                        let changed = match (g.name, field.label.as_str(), field.kind.as_str()) {
                            (DIM, "Enabled", "toggle") => {
                                let mut on = matches!(value, Some(Preference::Toggle(true)));
                                let changed = ui
                                    .horizontal(|ui| {
                                        ui.label(
                                            RichText::new(tr("SMART DIMMING"))
                                                .size(15.)
                                                .color(GREEN),
                                        );
                                        field_switch(ui, &mut on, "").changed()
                                    })
                                    .inner;
                                caption(ui, tr("Dim lighting during wireless use to save power."));
                                changed.then_some(Preference::Toggle(on))
                            }
                            (OFF, "Display Off" | "Idle", "toggle") => {
                                let mut on = matches!(value, Some(Preference::Toggle(true)));
                                let label = if field.label == "Idle" {
                                    tr("When idle for (minutes)")
                                } else {
                                    tr("When display is turned off")
                                };
                                check_option(ui, &mut on, label)
                                    .changed()
                                    .then_some(Preference::Toggle(on))
                            }
                            (OFF, "Idle Timeout", _) | (DIM, "Dimming", _) => {
                                edit(ui, field, value, true)
                            }
                            _ => edit(ui, field, value, false),
                        };
                        if let Some(v) = changed {
                            form.set(k.clone(), v);
                        }
                    })
                });
            }
        });
        if dim {
            caption(
                ui,
                if motion {
                    tr("Normal brightness returns after three seconds without cursor movement.")
                } else {
                    tr("Smart Dimming is saved for the wireless connection.")
                },
            );
        }
        let current = self.hardware.lighting_rules.get(&p.pid).cloned();
        let wanted = self.rule_target(p, &form.saved);
        let can_start = wanted
            .as_ref()
            .is_some_and(|t| t.options.enabled() && current.as_ref() != Some(t));
        if wanted.is_none() {
            caption(
                ui,
                tr(
                    "Saved locally. Connect the device and read its active profile to run lighting rules.",
                ),
            );
        } else if current.is_none() {
            caption(ui, tr("Lighting rules run while UnSynapsed is open."));
        }
        if dim {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let free = self.pending.is_none() && !self.stopped;
            let mut change = None;
            if let Some(running) = &current {
                ui.colored_label(GREEN, trf!("Running · {0}", running.profile));
                if ui
                    .add_enabled(free, Button::new(tr("Stop rules")))
                    .clicked()
                {
                    change = Some(None);
                }
            }
            if can_start
                && primary(
                    ui,
                    if current.is_some() {
                        tr("Use saved rules")
                    } else {
                        tr("Start saved rules")
                    },
                    free,
                )
            {
                change = Some(wanted);
            }
            if let Some(target) = change {
                self.send(Job::LightingRule(Request { pid: p.pid, target }));
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_edits_do_not_start_an_imported_display_or_movement_rule() {
        let mut saved = BTreeMap::from([
            (pref(OFF, "Idle"), Preference::Toggle(true)),
            (pref(OFF, "Idle Timeout"), Preference::Number(8)),
            (pref(OFF, "Display Off"), Preference::Toggle(true)),
            (pref(DIM, "Enabled"), Preference::Toggle(true)),
            (pref(DIM, "Dimming"), Preference::Choice("50%".into())),
        ]);
        let all = options(175, &saved, true);
        assert_eq!(
            all,
            Options {
                minutes: Some(8),
                display: true,
                moving: Some(50)
            }
        );
        assert_eq!(options(175, &saved, false).moving, None);
        let active = merge(Options::default(), all, &[pref(OFF, "Idle Timeout")]);
        assert_eq!(
            active,
            Options {
                minutes: Some(8),
                ..Default::default()
            }
        );
        assert_eq!(merge(active, all, &[pref("Effects", "Color")]), active);
        saved.insert(pref(OFF, "Idle Timeout"), Preference::Number(48));
        assert_eq!(options(563, &saved, false).minutes, Some(48));
        assert_eq!(options(70, &saved, false).minutes, Some(15));
        assert_eq!(options(126, &saved, false).minutes, None);
    }
}

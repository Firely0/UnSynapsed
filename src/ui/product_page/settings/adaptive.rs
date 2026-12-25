//! Lighting rules. Profiles keep the local choices. A change
//! enables just that option on the verified current connection. Saved
//! rules resume through the verified profile restore path.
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
    matches!(name, OFF | DIM)
        && scenes::adaptive::candidate(pid)
        && !(name == DIM
            && PRODUCTS.get(&pid).is_some_and(|p| {
                crate::catalog::smart_dimming::model(pid)
                    || scenes::adaptive::official_dimming(p.model)
                    || p.model == 0xaa
            }))
}
pub(super) fn supplement(p: &Product, section: &str, groups: &mut Vec<Group>) {
    if section == "Lighting" && scenes::adaptive::idle_range(p.pid).is_some() {
        static OFF_FIELDS: std::sync::LazyLock<Vec<Field>> = std::sync::LazyLock::new(|| {
            serde_json::from_str(
                r#"[{"label":"Idle","kind":"toggle"},{"label":"Idle Timeout","kind":"range","min":1,"max":15,"step":1,"unit":"min"}]"#,
            )
            .expect("Valid software lighting fields")
        });
        if let Some(group) = groups.iter_mut().find(|g| g.name == OFF) {
            for field in OFF_FIELDS.iter() {
                if !group.fields.iter().any(|f| f.label == field.label) {
                    group.fields.push(field);
                }
            }
        } else {
            groups.push(Group {
                name: OFF,
                hardware: None,
                fields: OFF_FIELDS.iter().collect(),
                model_fields: vec![],
            });
        }
    }
    if section != "Lighting"
        || !scenes::adaptive::unofficial_dimming(p.pid)
        || groups.iter().any(|g| g.name == DIM)
    {
        return;
    }
    // Reuse the same fields and preference keys as the existing software rule.
    static FIELDS: std::sync::LazyLock<Vec<Field>> = std::sync::LazyLock::new(|| {
        serde_json::from_str(
            r#"[{"label":"Enabled","kind":"toggle"},{"label":"Dimming","kind":"choice","options":["0%","25%","50%"]}]"#,
        )
        .expect("Valid Smart Dimming fields")
    });
    groups.push(Group {
        name: DIM,
        hardware: None,
        fields: FIELDS.iter().collect(),
        model_fields: vec![],
    });
}
fn pref(group: &str, label: &str) -> String {
    key("Lighting", group, label)
}
#[cfg(any(target_os = "windows", target_os = "macos", test))]
fn power_label(caps: unsynapsed_base::power_events::Capabilities) -> Option<&'static str> {
    match (caps.sleep, caps.shutdown) {
        (true, true) => Some("Sleep or Shutdown"),
        (true, false) => Some("Sleep"),
        (false, true) => Some("Shutdown"),
        (false, false) => None,
    }
}

fn merge(mut active: Options, saved: Options, keys: &[String]) -> Options {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    if keys.contains(&pref(OFF, "Sleep or Shutdown")) {
        active.sleep = saved.sleep;
    }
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
        let options = options(p.pid, values, wireless(p.pid, &self.hardware.radios));
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        let options = Options {
            sleep: options.sleep
                && scenes::adaptive::desktop_power_supported(
                    p.pid,
                    self.hardware.desktop_power_capabilities,
                ),
            ..options
        };
        Some(Settings {
            profile: self
                .library
                .products
                .get(&p.model)
                .map(|s| s.selected.clone())
                .unwrap_or_else(|| "Default".into()),
            options,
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
            .or_else(|| self.saved_lighting_options(p.pid, &target))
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
        #[cfg(target_os = "linux")]
        let power = (!dim).then_some("Sleep or Shutdown");
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        let power = if !dim
            && !crate::catalog::system::dual_power(p.pid)
            && scenes::adaptive::desktop_power_supported(
                p.pid,
                self.hardware.desktop_power_capabilities,
            ) {
            power_label(self.hardware.desktop_power_capabilities)
        } else {
            None
        };
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let power: Option<&str> = None;
        self.local_gesture(ui, p, form, |ui, form| {
            if let Some(label) = power {
                // Keep the original preference key on every platform.
                let k = pref(OFF, "Sleep or Shutdown");
                let mut on = matches!(form.get(&k), Some(Preference::Toggle(true)));
                ui.push_id(&k, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let response = check_option(ui, &mut on, tr(label));
                        if response.changed() {
                            form.set(k.clone(), Preference::Toggle(on));
                        }
                        response.on_hover_text(tr(match label {
                            "Sleep" => "Turn off lighting before sleep. Brightness returns on wake.",
                            "Shutdown" => "Turn off lighting before shutdown.",
                            _ => "Turn off lighting before sleep or shutdown. Brightness returns on wake.",
                        }));
                        crate::ui::style::FeatureDisclosure::native(true).show(ui);
                    });
                });
            }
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
                                let changed = ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 7.;
                                    let changed = field_switch(ui, &mut on, tr("SMART DIMMING")).changed();
                                    crate::ui::style::FeatureDisclosure::software_dimming(p.model).show(ui);
                                    changed
                                }).inner;
                                caption(ui, tr("Auto-dim mouse lighting during use in wireless mode to conserve battery."));
                                changed.then_some(Preference::Toggle(on))
                            }
                            (OFF, "Display Off" | "Idle", "toggle") => {
                                let mut on = matches!(value, Some(Preference::Toggle(true)));
                                let label = if field.label == "Idle" {
                                    tr("When idle for (minutes)")
                                } else {
                                    tr("When display is turned off")
                                };
                                let changed = if field.label == "Idle"
                                    && scenes::adaptive::idle_fallback(p.pid)
                                {
                                    ui.horizontal_wrapped(|ui| {
                                        let changed = check_option(ui, &mut on, label).changed();
                                        crate::ui::style::FeatureDisclosure::software_with_origin(true, true).show(ui);
                                        changed
                                    }).inner
                                } else {
                                    check_option(ui, &mut on, label).changed()
                                };
                                changed.then_some(Preference::Toggle(on))
                            }
                            (DIM, "Dimming", _) => {
                                let selected = match value {
                                    Some(Preference::Choice(v)) if v == "0%" => 0,
                                    Some(Preference::Choice(v)) if v == "50%" => 2,
                                    _ => 1,
                                };
                                option_strip(ui, &["0%", "25%", "50%"], selected)
                                    .map(|i| Preference::Choice(["0%", "25%", "50%"][i].into()))
                            }
                            (OFF, "Idle Timeout", _) => edit(ui, field, value, true),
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
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn power_labels_follow_listener_capabilities() {
        use unsynapsed_base::power_events::Capabilities;
        for (sleep, shutdown, expected) in [
            (false, false, None),
            (true, false, Some("Sleep")),
            (false, true, Some("Shutdown")),
            (true, true, Some("Sleep or Shutdown")),
        ] {
            assert_eq!(power_label(Capabilities { sleep, shutdown }), expected);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sleep_rule_is_visible_without_starting_or_saving_a_preview() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &crate::catalog::PRODUCTS[&0xf52];
        app.open_product(p.pid);
        let before = app.library.clone();
        let cards = groups(&app, p, "Lighting");
        let g = cards.iter().find(|g| g.name == OFF).unwrap();
        let original = crate::i18n::Language::current();
        for &language in crate::i18n::Language::ALL {
            language.activate();
            let label = tr("Sleep or Shutdown");
            if language != crate::i18n::Language::English {
                assert_ne!(label, "Sleep or Shutdown");
            }
            for width in [280., 520.] {
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(width);
                    app.light_rule_card(ui, p, g, &mut Form::default());
                });
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape, Shape::Text(t)
                    if t.galley.text() == label && t.galley.size().x < width))
                );
            }
        }
        original.activate();
        assert_eq!(app.library, before);
        assert!(app.pending.is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn sleep_rule_is_independent_of_idle_and_display() {
        let key = pref(OFF, "Sleep or Shutdown");
        let prefs = Preferences::from([
            (key.clone(), Preference::Toggle(true)),
            (pref(OFF, "Display Off"), Preference::Toggle(true)),
        ]);
        let saved = options(0xf52, &prefs, false);
        let active = merge(Options::default(), saved, &[key]);
        assert!(active.enabled());
        assert!(!active.display);
        assert_eq!(
            merge(active, Options::default(), &[pref(OFF, "Display Off")]),
            active
        );
    }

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
                moving: Some(50),
                #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
                sleep: false,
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
        assert_eq!(scenes::adaptive::idle_range(563), None);
        assert_eq!(options(175, &saved, false).minutes, Some(15));
        assert_eq!(options(126, &saved, false).minutes, Some(15));
    }
}

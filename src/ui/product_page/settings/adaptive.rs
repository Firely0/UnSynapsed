//! Lighting rules. Profiles keep the local choices. A change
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
pub(super) fn panel(pid: u16, g: &Group) -> bool {
    (g.name == OFF || (g.name == DIM && g.hardware.is_none())) && scenes::adaptive::candidate(pid)
}
impl App {
    // Keep the existing local policy editable until the user turns it off.
    // An unsupported firmware reply must not remove a working motion rule.
    pub(in crate::ui) fn prefer_local_dimming(&self, p: &Product) -> bool {
        if !p.controls.contains(&crate::catalog::Control::SmartDimming)
            || !scenes::adaptive::candidate(p.pid)
        {
            return false;
        }
        if !crate::catalog::smart_dimming::available(
            p.pid,
            self.hardware.radios.get(&p.pid).copied(),
        ) {
            return true;
        }
        let active = self
            .hardware
            .lighting_rules
            .get(&p.pid)
            .is_some_and(|r| r.options.moving.is_some());
        let enabled = self
            .library
            .products
            .get(&p.model)
            .and_then(|set| set.preferences.get(&set.selected))
            .is_some_and(|prefs| {
                matches!(
                    prefs.get(&pref(DIM, "Enabled")),
                    Some(Preference::Toggle(true))
                )
            });
        // A partial read can omit the native row entirely.
        let missing = self.hardware.selected == Some(p.pid)
            && !self.hardware.readings.is_empty()
            && !self.hardware.readings.iter().any(|row| {
                matches!(
                    row,
                    (
                        crate::catalog::Control::SmartDimming,
                        Ok(crate::catalog::Value::SmartDimming(..)),
                        _
                    )
                )
            });
        active || enabled || missing
    }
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
        || !(scenes::adaptive::unofficial_dimming(p.pid)
            || (p.controls.contains(&crate::catalog::Control::SmartDimming)
                && scenes::adaptive::candidate(p.pid)))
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
// The card heading already discloses the software backend.
fn show_rule_beta(ui: &mut Ui) {
    use crate::ui::style::{BETA_TOOLTIP, beta_galley, beta_size, paint_beta};
    let galley = beta_galley(ui);
    let (rect, response) = ui.allocate_exact_size(beta_size(&galley), eframe::egui::Sense::hover());
    paint_beta(ui, rect, galley);
    response.on_hover_text(tr(BETA_TOOLTIP));
}

fn pref(group: &str, label: &str) -> String {
    key("Lighting", group, label)
}
pub(in crate::ui) fn power_description(label: &str) -> &'static str {
    match label {
        "Sleep" => "Turn off lighting before sleep. On wake, try to restore brightness.",
        "Shutdown" => "Turn off lighting before shutdown.",
        _ => "Turn off lighting before sleep or shutdown. On wake, try to restore brightness.",
    }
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
        if !self.hardware.allows_lighting(p.pid)
            || self.hardware.lighting_arrival(p.pid).is_none()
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
        if !self.hardware.allows_lighting(p.pid)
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
    pub(super) fn power_event_label(&self, pid: u16) -> Option<&'static str> {
        if crate::catalog::system::dual_power(pid) {
            return None;
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        if !scenes::adaptive::desktop_power_supported(pid, self.hardware.desktop_power_capabilities)
        {
            return None;
        }
        self.session_power_label()
    }

    pub(in crate::ui) fn session_power_label(&self) -> Option<&'static str> {
        #[cfg(target_os = "linux")]
        return Some("Sleep or Shutdown");
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        return power_label(self.hardware.desktop_power_capabilities);
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        None
    }

    pub(super) fn light_rule_card(&mut self, ui: &mut Ui, p: &Product, g: &Group, form: &mut Form) {
        let dim = g.name == DIM;
        let motion = wireless(p.pid, &self.hardware.radios);
        let power = if dim {
            None
        } else {
            self.power_event_label(p.pid)
        };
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
                        response.on_hover_text(tr(power_description(label)));
                        show_rule_beta(ui);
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
                                let changed = header_row(ui, |ui| {
                                    ui.spacing_mut().item_spacing.x = 7.;
                                    let changed = leading_header_switch(ui, &mut on, tr("SMART DIMMING")).changed();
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
                                        show_rule_beta(ui);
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
            let free = self.pending.is_none()
                && !self.stopped
                && self.hardware.allows_lighting(p.pid)
                && self.hardware.lighting_arrival(p.pid).is_some();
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

    #[test]
    fn software_dimming_keeps_the_saved_rules_controls() {
        let mut app = App::workspace(&Context::default());
        for p in PRODUCTS
            .values()
            .filter(|p| scenes::adaptive::candidate(p.pid))
        {
            app.hardware.selected = Some(p.pid);
            if p.controls.contains(&crate::catalog::Control::SmartDimming) {
                app.hardware.readings = vec![(
                    crate::catalog::Control::SmartDimming,
                    Err("unsupported".into()),
                    None,
                )];
            } else {
                app.hardware.readings.clear();
            }
            let cards = groups(&app, p, "Lighting");
            if cards.iter().any(|g| g.name == DIM && panel(p.pid, g)) {
                assert!(
                    cards.iter().any(|g| g.name == OFF && panel(p.pid, g)),
                    "{:04x}",
                    p.pid
                );
            }
        }
    }

    #[test]
    fn dimming_ownership_is_shared_with_devices_and_modules() {
        use crate::catalog::{Control, Value};
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xb0];
        app.hardware.selected = Some(p.pid);
        app.hardware.connected.push(p.pid);
        app.hardware.received(
            p.pid,
            Ok(vec![(
                Control::SmartDimming,
                Ok(Value::SmartDimming(false, 25)),
            )]),
        );
        let has_native = |app: &mut App| {
            let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(560.);
                app.product_controls(ui, p.pid, None);
            });
            assert!(app.pending.is_none() && app.confirmation.is_none());
            out.shapes.iter().any(
                |s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("SMART DIMMING")),
            )
        };
        assert!(has_native(&mut app));
        app.hardware.lighting_rules.insert(
            p.pid,
            Settings {
                profile: "Default".into(),
                slot: None,
                options: Options {
                    moving: Some(25),
                    ..Default::default()
                },
            },
        );
        assert!(!has_native(&mut app));
        app.hardware.lighting_rules.remove(&p.pid);
        let set = app.library.products.entry(p.model).or_default();
        set.preferences
            .entry(set.selected.clone())
            .or_default()
            .insert(pref(DIM, "Enabled"), Preference::Toggle(true));
        assert!(!has_native(&mut app));
    }

    #[test]
    fn the_original_receiver_needs_a_verified_dock_for_the_native_card() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0xab];
        assert!(app.prefer_local_dimming(p));
        app.hardware.radios.insert(p.pid, 0xa4);
        assert!(!app.prefer_local_dimming(p));
    }

    #[test]
    fn unavailable_dimming_preserves_one_usable_motion_card() {
        use crate::catalog::{Control, Value};
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0xb0];
        app.hardware.selected = Some(p.pid);
        let local = |app: &App| {
            let cards = groups(app, p, "Lighting");
            let dim: Vec<_> = cards.iter().filter(|g| g.name == DIM).collect();
            assert_eq!(dim.len(), 1);
            panel(p.pid, dim[0]) && dim[0].fields.iter().any(|f| f.label == "Enabled")
        };
        let c = Control::SmartDimming;
        assert!(!local(&app));
        app.hardware.readings = vec![(
            Control::Zone { tx: 31, zone: 4 },
            Ok(Value::Brightness(128)),
            None,
        )];
        assert!(local(&app));
        app.hardware.readings = vec![(c, Err("unsupported".into()), None)];
        assert!(local(&app));
        app.hardware.readings = vec![(c, Ok(Value::SmartDimming(false, 25)), None)];
        assert!(!local(&app));
        let set = app.library.products.entry(p.model).or_default();
        set.preferences
            .entry(set.selected.clone())
            .or_default()
            .insert(pref(DIM, "Enabled"), Preference::Toggle(true));
        assert!(local(&app));
        assert!(app.pending.is_none());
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

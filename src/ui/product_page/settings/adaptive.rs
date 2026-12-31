//! Lighting rules. Profiles keep the local choices. A change
//! enables just that option on the verified current connection. Starting
//! all saved rules requires the explicit Start action.
use super::*;
use crate::catalog::{
    onboard,
    scenes::{
        self,
        adaptive::{Options, Request, Settings, display_key, options, wireless},
    },
};

const OFF: &str = "Switch Off Lighting";
const DIM: &str = "Smart Dimming";
pub(super) fn panel(pid: u16, g: &Group) -> bool {
    (g.name == OFF && scenes::adaptive::supports_rules(pid))
        || (g.name == DIM && g.hardware.is_none() && scenes::adaptive::candidate(pid))
}
pub(super) fn hidden_idle(pid: u16) -> bool {
    // These profiles define idle values but hide the timer. The V4 Pro's
    // hub shares the USB headset's setting. Indicate the app-only option.
    matches!(
        pid,
        0x055c | 0x0560 | 0x0568 | 0x059f | 0x05ad | 0x05b9 | 0x0f19
    )
}
fn headset_note() -> &'static str {
    tr("Turn on a supported headset effect first. Editing headset lighting stops these rules.")
}
pub(super) fn unavailable(pid: u16, g: &Group) -> bool {
    g.name == OFF && g.hardware.is_none() && !power_sources::panel(pid, g.name) && !panel(pid, g)
}
pub(super) fn unavailable_note() -> &'static str {
    tr(
        "Automatic dimming is unavailable on this connection. UnSynapsed cannot safely restore the previous lighting.",
    )
}
pub(super) fn other_controller(pid: u16) -> Option<String> {
    let controller = match pid {
        0x0521 => PRODUCTS[&0x0f19].name.to_owned(),
        0x0567 => {
            let p = &PRODUCTS[&0x0568];
            format!("{} · {}", p.name, tr(p.variant))
        }
        _ => return None,
    };
    Some(trf!(
        "For automatic dimming, select {0} in the device list.",
        controller
    ))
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
    if section == "Lighting"
        && let Some(panel) = scenes::adaptive::companion_switch(p.model)
        && !groups.iter().any(|g| g.name == OFF)
    {
        groups.push(Group {
            name: OFF,
            hardware: None,
            fields: panel.fields.iter().collect(),
            model_fields: vec![],
        });
    }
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

/// The existing software-lighting rows are shared by catalog, dedicated,
/// Wi-Fi and dual-power editors. Each caller owns its settings and writes.
pub(in crate::ui) fn switch_off_rows(
    ui: &mut Ui,
    pid: Option<u16>,
    sleep: Option<(&str, &mut bool)>,
    display: Option<&mut bool>,
    idle: Option<&mut bool>,
    timeout: impl FnOnce(&mut Ui, bool),
) {
    if let Some((label, on)) = sleep {
        ui.horizontal_wrapped(|ui| {
            check_option(ui, on, tr(label)).on_hover_text(tr(power_description(label)));
            show_rule_beta(ui);
        });
    }
    // The shared control layout must not erase connection-specific disclosures.
    let experimental = pid.is_some_and(|id| {
        scenes::adaptive::headset_effect(id) || scenes::adaptive::playback_only(id)
    });
    if let Some(on) = display {
        ui.horizontal_wrapped(|ui| {
            check_option(ui, on, tr("When display is turned off"));
            if experimental {
                show_rule_beta(ui);
            }
        });
    }
    let enabled = idle.is_some_and(|on| {
        ui.horizontal_wrapped(|ui| {
            check_option(ui, on, tr("When idle for (minutes)"));
            if pid.is_some_and(hidden_idle) {
                FeatureDisclosure::UNOFFICIAL_SOFTWARE_BETA.show_inline(ui);
            } else if experimental || pid.is_some_and(scenes::adaptive::idle_fallback) {
                show_rule_beta(ui);
            }
        });
        *on
    });
    timeout(ui, enabled);
}

/// Adapt legacy stored lighting options without handing them to catalog writes.
pub(in crate::ui) fn profile_switch_off_card(
    ui: &mut Ui,
    p: &mut crate::model::LightOptions,
    sleep_label: Option<&str>,
) {
    shared_catalog_card(
        ui,
        None,
        tr("Configure lighting rules for display power and inactivity."),
        |ui| {
            software_heading(ui, tr("Switch Off Lighting"));
            let was_idle = p.idle;
            let mut minutes = p.minutes.max(1);
            let mut edited = false;
            switch_off_rows(
                ui,
                None,
                sleep_label.map(|label| (label, &mut p.sleep_off)),
                Some(&mut p.display),
                Some(&mut p.idle),
                |ui, enabled| {
                    edited = amount(ui, "idle", &mut minutes, 1..=15, 1, " min", enabled);
                },
            );
            // Opening an existing profile must not repair its stored timeout.
            // Initialize a missing timeout only when the rule is enabled by the user.
            if edited || (!was_idle && p.idle && p.minutes == 0) {
                p.minutes = minutes;
            }
            caption(ui, tr("Lighting rules run while UnSynapsed is open."));
        },
    );
}

fn off_fields(ui: &mut Ui, p: &Product, g: &Group, form: &mut Form, power: Option<&str>) {
    let toggle = |label: &str| {
        g.fields
            .iter()
            .any(|f| f.label == label && f.kind == "toggle")
    };
    let sleep_key = pref(OFF, "Sleep or Shutdown");
    let display_key = display_key(p.pid);
    let idle_key = pref(OFF, "Idle");
    let on = |key: &str| matches!(form.get(key), Some(Preference::Toggle(true)));
    let before = [on(&sleep_key), on(&display_key), on(&idle_key)];
    let [mut sleep, mut display, mut idle] = before;
    switch_off_rows(
        ui,
        Some(p.pid),
        power.map(|label| (label, &mut sleep)),
        toggle("Display Off").then_some(&mut display),
        toggle("Idle").then_some(&mut idle),
        |ui, enabled| {
            for field in g.fields.iter().filter(|f| f.label == "Idle Timeout") {
                let k = pref(OFF, &field.label);
                ui.push_id(&k, |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        if let Some(v) = edit(ui, field, form.get(&k), true) {
                            form.set(k.clone(), v);
                        }
                    });
                });
            }
        },
    );
    for ((key, old), new) in [sleep_key, display_key, idle_key]
        .into_iter()
        .zip(before)
        .zip([sleep, display, idle])
    {
        if old != new {
            form.set(key, Preference::Toggle(new));
        }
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

fn merge(pid: u16, mut active: Options, saved: Options, keys: &[String]) -> Options {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    if keys.contains(&pref(OFF, "Sleep or Shutdown")) {
        active.sleep = saved.sleep;
    }
    if keys.contains(&display_key(pid)) {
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
    fn ambiguous_headset(&self, pid: u16) -> bool {
        crate::catalog::nxp::known(pid)
            && self
                .hardware
                .connected
                .iter()
                .copied()
                .filter(|p| crate::catalog::nxp::known(*p))
                .count()
                > 1
    }
    fn rule_target(&self, p: &Product, values: &Preferences) -> Option<Settings> {
        if !self.hardware.allows_lighting(p.pid)
            || self.ambiguous_headset(p.pid)
            || self.hardware.lighting_arrival(p.pid).is_none()
            || (scenes::adaptive::playback_only(p.pid) && self.lighting_rule_scene(p.pid).is_none())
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
            || !scenes::adaptive::supports_rules(p.pid)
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
        target.options = merge(p.pid, previous, target.options, keys);
        if target.options != previous {
            self.send(Job::LightingRule(Request {
                pid: p.pid,
                scene: self.playback_rule_token(p.pid),
                target: target.options.enabled().then_some(target),
            }));
        }
    }
    fn playback_rule_token(&self, pid: u16) -> Option<u64> {
        if scenes::adaptive::playback_only(pid) {
            self.lighting_rule_scene(pid)
        } else {
            None
        }
    }
    pub(super) fn power_event_label(&self, pid: u16) -> Option<&'static str> {
        if !scenes::adaptive::power_rule(pid) {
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
        let playback = scenes::adaptive::playback_only(p.pid);
        let headset = scenes::adaptive::headset_effect(p.pid);
        if playback {
            caption(
                ui,
                tr(
                    "Start a lighting effect in UnSynapsed first. These rules affect only that playback and end when it stops or changes.",
                ),
            );
        } else if headset {
            caption(ui, headset_note());
        }
        let motion = wireless(p.pid, &self.hardware.radios);
        let power = if dim {
            None
        } else {
            self.power_event_label(p.pid)
        };
        self.local_gesture(ui, p, form, |ui, form| {
            if !dim {
                off_fields(ui, p, g, form, power);
            }
            for field in &g.fields {
                if !dim
                    && (field.label == "Idle Timeout"
                        || (matches!(field.label.as_str(), "Display Off" | "Idle")
                            && field.kind == "toggle"))
                {
                    continue;
                }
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
                                let changed = dimming_header(
                                    ui, &mut on, Some(FeatureDisclosure::software_dimming(p.model)), true,
                                );
                                caption(ui, tr("Auto-dim mouse lighting during use in wireless mode to conserve battery."));
                                changed.then_some(Preference::Toggle(on))
                            }
                            (DIM, "Dimming", _) => {
                                let selected = match value {
                                    Some(Preference::Choice(v)) if v == "0%" => 0,
                                    Some(Preference::Choice(v)) if v == "50%" => 2,
                                    _ => 1,
                                };
                                dimming_amount(ui, selected)
                                    .map(|i| Preference::Choice(["0%", "25%", "50%"][i].into()))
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
        if self.ambiguous_headset(p.pid) {
            caption(ui, tr("Connect just one USB audio device of this model."));
        } else if wanted.is_none() && !playback {
            caption(
                ui,
                tr(
                    "Saved locally. Connect the device and read its active profile to run lighting rules.",
                ),
            );
        } else if current.is_none() && !playback {
            caption(ui, tr("Lighting rules run while UnSynapsed is open."));
        }
        if dim {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let free = self.pending.is_none()
                && !self.stopped
                && !self.ambiguous_headset(p.pid)
                && self.hardware.allows_lighting(p.pid)
                && self.hardware.lighting_arrival(p.pid).is_some()
                && (!playback || self.playback_rule_token(p.pid).is_some());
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
                self.send(Job::LightingRule(Request {
                    pid: p.pid,
                    target,
                    scene: self.playback_rule_token(p.pid),
                }));
            }
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_switch_off_rows_keep_supported_options_in_order() {
        let ctx = Context::default();
        for (power, display_supported, idle_supported) in [
            (Some("Sleep or Shutdown"), true, true),
            (Some("Sleep"), false, true),
            (None, true, true),
            (None, true, false),
        ] {
            let (mut sleep, mut display, mut idle) = (true, false, false);
            let mut timeout_enabled = true;
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                switch_off_rows(
                    ui,
                    None,
                    power.map(|label| (label, &mut sleep)),
                    display_supported.then_some(&mut display),
                    idle_supported.then_some(&mut idle),
                    |_, enabled| timeout_enabled = enabled,
                );
            });
            let row = |label: &str| {
                frame.shapes.iter().find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr(label) => Some(t.pos.y),
                    _ => None,
                })
            };
            let display_row = row("When display is turned off");
            let idle_row = row("When idle for (minutes)");
            assert_eq!(display_row.is_some(), display_supported);
            assert_eq!(idle_row.is_some(), idle_supported);
            if let Some(label) = power {
                let sleep_row = row(label).expect("supported power rule");
                if let Some(next) = display_row.or(idle_row) {
                    assert!(sleep_row < next);
                }
            } else {
                assert!(row("Sleep or Shutdown").is_none());
            }
            if let (Some(a), Some(b)) = (display_row, idle_row) {
                assert!(a < b);
            }
            assert!(!timeout_enabled);
            assert_eq!((sleep, display, idle), (true, false, false));
        }
    }

    #[test]
    fn shared_profile_switch_off_card_preserves_existing_options_on_draw() {
        let ctx = Context::default();
        for sleep_label in [None, Some("Sleep"), Some("Sleep or Shutdown")] {
            for (display, idle, minutes) in [
                (false, false, 0),
                (true, true, 7),
                (true, true, 0),
                (false, true, 20),
            ] {
                let mut options = crate::model::LightOptions {
                    display,
                    idle,
                    minutes,
                    sleep_off: true,
                    dim: true,
                    percent: 2,
                };
                let before = options.clone();
                crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(520.);
                    profile_switch_off_card(ui, &mut options, sleep_label);
                });
                assert_eq!(options, before);
            }
        }
    }

    #[test]
    fn shared_catalog_off_fields_do_not_save_missing_defaults_on_draw() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        let p = &PRODUCTS[&0xf52];
        let cards = groups(&app, p, "Lighting");
        let g = cards.iter().find(|g| g.name == OFF).unwrap();
        let mut form = Form::default();
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(520.);
            off_fields(ui, p, g, &mut form, Some("Sleep"));
        });
        assert!(form.draft.is_empty());
        assert!(form.saved.is_empty());
    }

    #[test]
    fn shared_rules_keep_headset_and_playback_disclosures() {
        let ctx = Context::default();
        let app = App::workspace(&ctx);
        for pid in [0x0560, 0x0568, 0x055a] {
            let p = &PRODUCTS[&pid];
            let cards = groups(&app, p, "Lighting");
            let g = cards.iter().find(|g| g.name == OFF).unwrap();
            assert!(panel(pid, g));
            let mut form = Form::default();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(520.);
                off_fields(ui, p, g, &mut form, None);
            });
            let count = |label: &str| {
                frame
                    .shapes
                    .iter()
                    .filter(|s| {
                        matches!(&s.shape,
                Shape::Text(t) if t.galley.text() == label)
                    })
                    .count()
            };
            assert_eq!(count(tr("When display is turned off")), 1);
            assert_eq!(count("BETA"), 1 + count(tr("When idle for (minutes)")));
            assert_eq!(count(tr("Unofficial")), usize::from(hidden_idle(pid)));
            assert!(form.draft.is_empty());
        }
    }

    #[test]
    fn reviewed_switch_off_cards_only_offer_rules_with_a_reversible_path() {
        use crate::i18n::Language;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let initial = Language::current();
        let playback = tr(
            "Start a lighting effect in UnSynapsed first. These rules affect only that playback and end when it stops or changes.",
        );
        let mut live = 0;
        // All 41 primary review rows, two receivers and the original
        // Kitty's separate Chroma controller.
        for pid in [
            0x0046, 0x0050, 0x0053, 0x0203, 0x0209, 0x0211, 0x0216, 0x0221, 0x028e, 0x030a, 0x051a,
            0x051c, 0x0521, 0x0526, 0x0527, 0x052c, 0x052d, 0x0533, 0x0537, 0x0549, 0x0554, 0x055a,
            0x055c, 0x0560, 0x0562, 0x0567, 0x0568, 0x056b, 0x056d, 0x0574, 0x057e, 0x057f, 0x0587,
            0x059f, 0x05ab, 0x05ad, 0x05b6, 0x05b9, 0x0c00, 0x0f19, 0x0f36, 0x0f51, 0x0f59, 0x1013,
        ] {
            let p = &PRODUCTS[&pid];
            let tab = scenes::adaptive::display_tab(pid);
            let cards = groups(&app, p, tab);
            let card = cards
                .iter()
                .find(|g| g.name == OFF)
                .unwrap_or_else(|| panic!("Missing switch for {pid:04X}"));
            assert!(app.rule_target(p, &Preferences::new()).is_none());
            let active = panel(pid, card);
            assert_eq!(
                active,
                matches!(pid, 0x0f19 | 0x0f59 | 0x0527 | 0x052c | 0x052d | 0x0560)
                    || scenes::adaptive::playback_only(pid),
                "{pid:04X}"
            );
            if !matches!(pid, 0x0f19 | 0x0f59) {
                assert!(app.power_event_label(pid).is_none());
            }
            assert_ne!(active, unavailable(pid, card));
            live += usize::from(active);
            let text = if matches!(pid, 0x0f19 | 0x0f59) {
                tr(
                    "Saved locally. Connect the device and read its active profile to run lighting rules.",
                )
            } else if scenes::adaptive::headset_effect(pid) {
                headset_note()
            } else if active {
                playback
            } else {
                unavailable_note()
            };
            let f = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(280.);
                app.render_group(ui, p, tab, card, &mut Form::default(), false);
            });
            assert!(
                f.shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text)),
                "{pid:04X}"
            );
        }
        assert_eq!(live, 14);
        for &language in Language::ALL {
            language.activate();
            crate::ui::configure_fonts(&ctx);
            let notes = [
                unavailable_note(),
                headset_note(),
                tr(
                    "Start a lighting effect in UnSynapsed first. These rules affect only that playback and end when it stops or changes.",
                ),
            ];
            let f = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(244.);
                for note in notes {
                    caption(ui, note);
                }
            });
            for note in notes {
                assert!(f.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == note && t.galley.size().x <= 245.)), "{language:?} {note}");
            }
        }
        initial.activate();
        assert!(app.pending.is_none());
    }

    #[test]
    fn separate_headset_routes_keep_their_own_card_and_identity() {
        use crate::i18n::Language;
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let initial = Language::current();
        for &language in Language::ALL {
            language.activate();
            crate::ui::configure_fonts(&ctx);
            for (pid, other) in [(0x0521, 0x0f19), (0x0567, 0x0568)] {
                let p = &PRODUCTS[&pid];
                let source = groups(&app, p, "Lighting");
                let origin = source.iter().find(|g| g.name == OFF).unwrap();
                assert!(unavailable(pid, origin));
                let target = groups(&app, &PRODUCTS[&other], "Lighting");
                assert_eq!(
                    target
                        .iter()
                        .filter(|g| g.name == OFF && panel(other, g))
                        .count(),
                    1
                );
                let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(260.);
                    app.render_group(ui, p, "Lighting", origin, &mut Form::default(), false);
                });
                let text = other_controller(pid).unwrap();
                assert!(text.contains(PRODUCTS[&other].name));
                assert!(frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == text && t.galley.size().x <= 261.)), "{language:?} {text}");
            }
        }
        initial.activate();
        assert!(app.pending.is_none());
    }

    #[test]
    fn a_headset_rule_uses_one_connection_without_power_or_reconnect_rights() {
        let mut app = App::workspace(&Context::default());
        for pid in [0x0527, 0x052c, 0x052d, 0x0560] {
            let p = &PRODUCTS[&pid];
            let prefs = Preferences::from([
                (pref(OFF, "Display Off"), Preference::Toggle(true)),
                (pref(OFF, "Idle"), Preference::Toggle(true)),
                (pref(OFF, "Sleep or Shutdown"), Preference::Toggle(true)),
            ]);
            let unit = crate::catalog::units::Unit::new(pid, b"headset", 1);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            let active = app.rule_target(p, &prefs).unwrap();
            assert!(active.options.display);
            assert_eq!(active.options.minutes.is_some(), pid != 0x0527);
            #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
            assert!(!active.options.sleep);
            assert!(app.playback_rule_token(pid).is_none());
            if crate::catalog::nxp::known(pid) {
                app.hardware.connected.push(pid ^ 1);
                assert!(app.rule_target(p, &prefs).is_none());
                app.lighting_preferences_changed(p, &prefs, &[display_key(pid)]);
                assert!(app.pending.is_none());
            }
        }
    }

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
        let active = merge(0xf52, Options::default(), saved, &[key]);
        assert!(active.enabled());
        assert!(!active.display);
        assert_eq!(
            merge(
                0xf52,
                active,
                Options::default(),
                &[pref(OFF, "Display Off")]
            ),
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
        let active = merge(175, Options::default(), all, &[pref(OFF, "Idle Timeout")]);
        assert_eq!(
            active,
            Options {
                minutes: Some(8),
                ..Default::default()
            }
        );
        assert_eq!(merge(175, active, all, &[pref("Effects", "Color")]), active);
        saved.insert(pref(OFF, "Idle Timeout"), Preference::Number(48));
        assert_eq!(scenes::adaptive::idle_range(563), None);
        assert_eq!(options(175, &saved, false).minutes, Some(15));
        assert_eq!(options(126, &saved, false).minutes, Some(15));
    }
}

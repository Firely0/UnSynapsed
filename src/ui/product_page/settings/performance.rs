//! Performance presets are per source. A click edits only its own
//! property. Applying the two complete banks is always a reviewed action.
use super::*;
use crate::catalog::{
    Change, Control, Value,
    system::{
        banks::Source,
        cooling::{
            self, Limits, Mode, Setting, hyperboost,
            profile::{self, Control as Fan, Plan, Tuning},
            session::{Policy, Request},
        },
    },
};
pub(super) mod graph;

pub(super) fn panel(pid: u16, title: &str) -> bool {
    title == "Performance Modes" && !cooling::modes(pid).is_empty()
        || title == "Fan Control" && profile::graph(pid)
}
fn presets(ui: &mut Ui, pid: u16, battery: bool, bank: &mut profile::Bank) {
    let choices = cooling::modes(pid)
        .iter()
        .filter(|m| m.shown(battery) && !m.pad)
        .collect::<Vec<_>>();
    let labels = choices.iter().map(|m| tr(m.name)).collect::<Vec<_>>();
    let selected = choices
        .iter()
        .position(|m| bank.mode == m.code(false))
        .unwrap_or(choices.len());
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |_| true) {
        bank.mode = choices[i].code(false);
    }
    let Ok(m) = bank.definition(pid, battery) else {
        return;
    };
    if m.levels {
        let mut tune = bank.tuning();
        let mut pair = tune.levels.unwrap_or([1, 1]);
        for (idx, kind) in ["CPU", "GPU"].into_iter().enumerate() {
            ui.push_id(kind, |ui| {
                ui.label(kind);
                let names = m.level_names(idx).iter().map(|s| tr(s)).collect::<Vec<_>>();
                if let Some(i) = option_strip(ui, &names, usize::from(pair[idx])) {
                    pair[idx] = i as u8;
                    tune.levels = Some(pair);
                }
            });
        }
        if tune != bank.tuning() {
            bank.settings.insert(bank.mode, tune);
        }
    }
}
fn fans(ui: &mut Ui, pid: u16, m: &Mode, battery: bool, limits: Option<Limits>, tune: &mut Tuning) {
    if battery || !m.fixed {
        ui.label(tr("Auto (Default)"));
        let manual = cooling::modes(pid)
            .iter()
            .filter(|mode| mode.fixed && !mode.pad && mode.shown(false))
            .map(|mode| tr(mode.name))
            .collect::<Vec<_>>();
        caption(
            ui,
            trf!(
                "Select Plugged In for manual fan speed. Available modes are {0}.",
                manual.join(", ")
            ),
        );
        return;
    }
    let bounds = limits.unwrap_or(m.reference);
    let factory = profile::factory(pid, m.code(false));
    let items: &[&str] = if factory.is_some() {
        &["Auto (Default)", "Fixed Fan Speed", "Manual Fan Curve"]
    } else {
        &["Auto (Default)", "Fixed Fan Speed"]
    };
    let available = [Fan::Auto, Fan::Fixed, Fan::Curve];
    let labels = items.iter().map(|name| tr(name)).collect::<Vec<_>>();
    let selected = available[..items.len()]
        .iter()
        .position(|kind| tune.control == *kind)
        .unwrap_or(items.len());
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |_| true) {
        let kind = available[i];
        tune.control = kind;
        if kind == Fan::Fixed {
            tune.fixed.get_or_insert(u16::from(bounds.default) * 100);
        }
        if kind == Fan::Curve && tune.curve.is_none() {
            tune.curve = factory.cloned();
        }
    }
    match tune.control {
        Fan::Auto => {
            caption(ui, tr("The system adjusts fan speeds automatically."));
        }
        Fan::Fixed => {
            let rpm = tune.fixed.get_or_insert(u16::from(bounds.default) * 100);
            let mut display =
                (*rpm).clamp(u16::from(bounds.min) * 100, u16::from(bounds.max) * 100);
            ui.label(tr("FAN SPEED"));
            if amount(
                ui,
                "fixed-fans",
                &mut display,
                u16::from(bounds.min) * 100..=u16::from(bounds.max) * 100,
                100,
                " RPM",
                true,
            ) {
                *rpm = display
            }
            if *rpm != display {
                ui.label(trf!(
                    "Saved speed {0} RPM is outside the current range.",
                    *rpm
                ));
                if small(ui, tr("Use recommended speed")).clicked() {
                    *rpm = u16::from(bounds.default) * 100;
                }
            }
            caption(
                ui,
                tr("Lower speeds can increase temperatures during extended use."),
            );
        }
        Fan::Curve => {
            if let Some(c) = &mut tune.curve {
                graph::edit(ui, pid, m.code(false), limits, c);
                #[cfg(windows)]
                if c.source.cpu() {
                    caption(
                        ui,
                        tr(
                            "CPU temperature needs a running LibreHardwareMonitor with its WMI sensors enabled. GPU temperature uses Windows.",
                        ),
                    );
                }
                #[cfg(target_os = "linux")]
                caption(
                    ui,
                    tr("Requires local hardware temperature readings from hwmon."),
                );
                #[cfg(not(any(windows, target_os = "linux")))]
                caption(
                    ui,
                    tr(
                        "Curve editing is available offline. Live monitoring requires Windows or Linux.",
                    ),
                );
            }
        }
    }
    if limits.is_none() && tune.control == Fan::Fixed {
        caption(
            ui,
            tr(
                "Showing the model’s range. The device will verify its limits in the selected mode.",
            ),
        );
    }
}

fn one(pid: u16, previous: Setting, battery: bool, before: &Plan, after: &Plan) -> Option<Change> {
    if previous.battery != battery {
        return None;
    }
    let prior = before.bank(battery);
    let now = after.bank(battery);
    let t = now.tuning();
    let old = prior.tuning();
    let target = now.definition(pid, battery).ok()?;
    let mut next = previous;
    let code = target.code(battery);
    if prior.mode != now.mode {
        next.select(code);
    } else if previous.code != code {
        return None;
    } else if old.levels != t.levels {
        let mut pair = previous.levels?;
        for (a, (was, edit)) in pair
            .iter_mut()
            .zip(old.levels.unwrap_or([1, 1]).into_iter().zip(t.levels?))
        {
            if was != edit {
                *a = edit;
            }
        }
        next.levels = Some(pair);
    } else if t.control == Fan::Auto && t.control != old.control {
        next.set_rpm(0);
    } else if t.control == Fan::Fixed && (old.control != t.control || old.fixed != t.fixed) {
        let target = (t.fixed? / 100) as u8;
        if !previous.limits?.allows(target) {
            return None;
        }
        next.set_rpm(target);
    }
    previous.validate_change(next).ok()?;
    Some(change(pid, previous, next))
}
fn change(pid: u16, previous: Setting, next: Setting) -> Change {
    Change {
        pid,
        control: Control::PerformanceMode,
        previous: Value::PerformanceMode(previous),
        next: Value::PerformanceMode(next),
    }
}
fn compatible_plan(pid: u16, form: &Form, live: Option<Setting>) -> Plan {
    let mut plan = match form.get(&profile::key()) {
        Some(Preference::Cooling(plan)) if plan.validate(pid).is_ok() => (**plan).clone(),
        _ => {
            let mut p = Plan::new(pid, live);
            if let Some(Preference::Choice(s)) =
                form.get(&key("Performance", "Performance Modes", "Performance Mode"))
                && let Some(mode) = cooling::modes(pid)
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(s) && m.shown(false) && !m.pad)
            {
                p.plugged.mode = mode.code(false);
                if mode.fixed
                    && let Some(Preference::Number(n)) =
                        form.get(&key("Performance", "Performance Modes", "Fan Speed"))
                    && (100..=25400).contains(n)
                    && n % 100 == 0
                {
                    let tune = p.plugged.settings.entry(p.plugged.mode).or_default();
                    tune.fixed = Some(*n as u16);
                    if matches!(form.get(&key("Performance","Performance Modes","Fan Control")),Some(Preference::Choice(s)) if matches!(s.as_str(),"Manual"|"Fixed Fan Speed"))
                    {
                        tune.control = Fan::Fixed;
                    }
                }
            }
            p
        }
    };
    // Switching to Custom saves the mode before its presets are readable.
    // Once those arrive, use the actual pair for the first edit. In
    // particular a GPU click must not turn CPU Boost into a saved Medium.
    if let Some(live) = live
        && let Some(pair) = live.levels
        && let Ok(m) = plan.bank(live.battery).definition(pid, live.battery)
        && m.code(live.battery) == live.code
        && m.allows_levels(pair)
    {
        let bank = plan.at(live.battery);
        bank.settings
            .entry(bank.mode)
            .or_default()
            .levels
            .get_or_insert(pair);
    }
    plan
}

fn source_changed(battery: bool, source: Option<Source>) -> bool {
    matches!(
        (battery, source),
        (true, Some(Source::Plugged)) | (false, Some(Source::Battery))
    )
}

impl App {
    pub(super) fn cooling_card(&mut self, ui: &mut Ui, p: &Product, g: &Group, form: &mut Form) {
        let pid = p.pid;
        let profile_name = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |s| s.selected.as_str())
            .to_owned();
        let full = g.name == "Performance Modes";
        let connected = self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && !self.product.preview
            && !self.catalog_preview(pid);
        let controller = self.hardware.fan_rules.get(&pid).cloned();
        if full
            && connected
            && self
                .hardware
                .message
                .starts_with("Check the current performance settings. ")
        {
            caption(ui, notice(&self.hardware.message));
        }
        let live = connected
            .then(|| {
                self.hardware.readings.iter().find_map(|(_, v, _)| {
                    if let Ok(Value::PerformanceMode(s)) = v {
                        Some(*s)
                    } else {
                        None
                    }
                })
            })
            .flatten();
        let id = Id::new(("cooling-source", pid, &profile_name));
        let supply = connected
            .then(|| super::power_sources::supply(ui).source)
            .flatten();
        let stale = live.is_some_and(|v| source_changed(v.battery, supply));
        if connected && controller.is_none() && full {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
            // Poll only the OS here. Request one fresh controller snapshot
            // on a power transition and never replay the other bank's edits.
            let refresh = id.with("refresh");
            if !stale {
                ui.data_mut(|d| d.remove::<bool>(refresh));
            } else if self.pending.is_none()
                && !self.hardware.pending_read(pid)
                && !ui.data(|d| d.get_temp::<bool>(refresh).unwrap_or_default())
            {
                self.hardware.queue_read(pid);
                ui.data_mut(|d| d.insert_temp(refresh, true));
            }
        }
        let live = live.filter(|_| !stale);
        let value = controller.as_ref().map(|s| s.setting).or(live);
        let mut plan = compatible_plan(pid, form, value);
        let actual = supply.or_else(|| {
            value.map(|v| {
                if v.battery {
                    Source::Battery
                } else {
                    Source::Plugged
                }
            })
        });
        let battery = if full {
            super::power_sources::choose(ui, id, actual) == Source::Battery
        } else {
            ui.data(|d| d.get_temp::<(Source, Option<Source>)>(id))
                .map(|(v, _)| v)
                .or(actual)
                == Some(Source::Battery)
        };
        if let Some(rpm) = controller.as_ref().and_then(|s| s.pad_rpm) {
            ui.label(trf!("HyperBoost · Cooling pad target {0} RPM", rpm));
            if command(ui, tr("Stop HyperBoost")).clicked() && self.pending.is_none() {
                self.send(Job::Cooling(Box::new(Request {
                    pid,
                    profile: profile_name,
                    plan: None,
                })));
            }
            return;
        }
        if full && !battery && hyperboost::host_supported(pid) && controller.is_none() {
            use crate::catalog::vent::PAD;
            let blade = self
                .hardware
                .arrival(pid)
                .filter(|unit| unit.pid == pid && !unit.bluetooth);
            let pad = self
                .hardware
                .arrival(PAD)
                .filter(|unit| unit.pid == PAD && !unit.bluetooth);
            let blocked = if !connected {
                Some(
                    "HyperBoost needs a powered Razer Laptop Cooling Pad, the recommended adapter and automatic laptop fans. Stop other fan rules first.",
                )
            } else if pad.is_none() {
                Some("Connect one Razer Laptop Cooling Pad directly by USB.")
            } else if self.hardware.fan_sessions.contains_key(&PAD) {
                Some("Stop the current fan rule before changing the performance mode.")
            } else if blade.is_none() {
                Some("Could not identify the built-in controller. Refresh the device list.")
            } else if live.is_none() {
                Some("Read the current fan settings.")
            } else {
                live.and_then(|v| hyperboost::blocker(pid, v))
            };
            let start = blade.zip(pad).zip(live).filter(|_| {
                blocked.is_none()
                    && !self.hardware.pending_read(pid)
                    && self.pending.is_none()
                    && self.confirmation.is_none()
            });
            ui.add_enabled_ui(start.is_some(), |ui| {
                if command(ui, tr("Start HyperBoost…")).clicked()
                    && let Some(((blade, pad), v)) = start
                {
                    self.confirmation = Some(Job::Cooling(Box::new(Request {
                        pid,
                        profile: profile_name.clone(),
                        plan: Some((Policy::HyperBoost { blade, pad }, v)),
                    })));
                }
            });
            // The Max fan warning includes the next step below the card.
            if let Some(reason) = blocked
                && Some(reason) != live.and_then(Setting::fan_warning)
                && !stale
            {
                caption(ui, tr(reason));
            }
        }
        let before = plan.clone();
        let bank = plan.at(battery);
        if full {
            ui.add_space(6.);
            presets(ui, pid, battery, bank);
        }
        if !full || !profile::graph(pid) {
            if full {
                ui.add_space(12.);
                ui.label(tr("FAN CONTROL"));
            }
            if let Ok(m) = bank.definition(pid, battery) {
                let limits = value
                    .filter(|v| v.battery == battery && v.code == m.code(battery))
                    .and_then(|v| v.limits);
                let mut tune = bank.tuning();
                ui.push_id(("tuning", m.code(false), battery), |ui| {
                    fans(ui, pid, m, battery, limits, &mut tune)
                });
                if tune != bank.tuning() {
                    bank.settings.insert(bank.mode, tune);
                }
            }
            let rpm = controller.as_ref().and_then(|s| s.readings).or_else(|| {
                connected
                    .then(|| {
                        self.hardware.readings.iter().find_map(|(_, v, _)| {
                            if let Ok(Value::SystemFans(s)) = v {
                                Some(*s)
                            } else {
                                None
                            }
                        })
                    })
                    .flatten()
            });
            if let Some(rpm) = rpm {
                caption(ui, hardware::control_value(Value::SystemFans(rpm)));
            }
        }
        let key = profile::key();
        if before != plan {
            if let Err(e) = plan.validate(pid) {
                caption(ui, notice(e.to_string()));
                return;
            }
            form.set(key.clone(), Preference::Cooling(Box::new(plan.clone())));
        }
        if let Some(old) =
            hardware::completed_edit(ui, ui.id().with(("thermal", id)), before, plan.clone())
            && old != plan
            && self.save_completed_preferences(p, form, std::slice::from_ref(&key))
            && controller.is_none()
            && let Some(v) = live
            && self.pending.is_none()
            && let Some(change) = one(pid, v, battery, &old, &plan)
        {
            self.confirmation = Some(Job::Change(change));
        }
        if controller.is_none()
            && let Some(v) = live
            && battery == v.battery
        {
            let tune = plan.bank(battery).tuning();
            if tune.control == Fan::Curve && !full {
                caption(
                    ui,
                    tr("Start Follow power changes in Performance Modes to run this curve."),
                );
            }
            match plan.next_change(v) {
                Ok(Some(next)) => {
                    let speed = next.fixed() != v.fixed() || next.target() != v.target();
                    let label = if next.code != v.code {
                        "Review performance mode"
                    } else if speed {
                        "Review fan speed"
                    } else {
                        "Review CPU or GPU preset"
                    };
                    let separate_fan_card = profile::graph(pid) && speed && next.code == v.code;
                    if full != separate_fan_card {
                        if next.code != v.code && tune.control == Fan::Fixed {
                            caption(
                                ui,
                                tr(
                                    "Switch mode first, then review the saved speed against its new limits.",
                                ),
                            );
                        }
                        if self.pending.is_none() && command(ui, tr(label)).clicked() {
                            self.confirmation = Some(Job::Change(change(pid, v, next)));
                        }
                    }
                }
                Err(e) if full || tune.control == Fan::Fixed => caption(ui, notice(e.to_string())),
                _ => (),
            }
        }
        if let Some(s) = &controller {
            if !full {
                caption(
                    ui,
                    tr("Stop following power changes before applying new fan settings."),
                );
                return;
            }
            ui.separator();
            ui.label(trf!("Following power changes  ·  {0}", s.profile));
            caption(
                ui,
                hardware::control_value(Value::PerformanceMode(s.setting)),
            );
            if s.curve {
                for (kind, t) in [("CPU", s.temps.cpu), ("GPU", s.temps.gpu)] {
                    if let Some(n) = t {
                        caption(ui, format!("{kind}  {:.1}°C", f32::from(n) / 10.));
                    }
                }
            }
            if s.profile != profile_name || plan != s.plan {
                caption(
                    ui,
                    tr("Stop following before starting with the updated settings."),
                );
            }
            if command(ui, tr("Stop following")).clicked() && self.pending.is_none() {
                self.send(Job::Cooling(Box::new(Request {
                    pid,
                    profile: profile_name,
                    plan: None,
                })));
            }
        } else if let Some(v) = live {
            caption(
                ui,
                trf!(
                    "On device  ·  {0}",
                    hardware::control_value(Value::PerformanceMode(v))
                ),
            );
            if !v.adequate() {
                caption(
                    ui,
                    tr(
                        "Only Balanced with automatic fans is available. Connect the recommended adapter and refresh fan settings.",
                    ),
                );
            }
            if v.battery != battery {
                caption(ui, tr("Edits are saved for the selected power source."));
            } else if !full
                && plan
                    .bank(battery)
                    .definition(pid, battery)
                    .is_ok_and(|m| m.code(battery) != v.code)
            {
                caption(
                    ui,
                    tr("Review the mode in Performance Modes before applying a speed."),
                );
            }
            if let Some(reason) = v.fan_warning() {
                caption(ui, notice(reason));
                if full
                    && !battery
                    && let Some(next) = v.stop_max_fan()
                    && self.pending.is_none()
                    && !self.hardware.pending_read(pid)
                    && self.confirmation.is_none()
                    && command(ui, tr("Turn off Max fan…")).clicked()
                {
                    self.confirmation = Some(Job::Change(change(pid, v, next)));
                }
            } else if full
                && command(ui, tr("Follow power changes")).clicked()
                && self.pending.is_none()
            {
                self.confirmation = Some(Job::Cooling(Box::new(Request {
                    pid,
                    profile: profile_name,
                    plan: Some((Policy::Follow(plan), v)),
                })));
            }
        } else if connected && stale {
            caption(
                ui,
                tr("Power source changed. Refreshing performance and fan settings."),
            );
        } else if connected
            && let Some(err) = self.hardware.readings.iter().find_map(|(c, r, _)| {
                (*c == Control::PerformanceMode)
                    .then(|| r.as_ref().err())
                    .flatten()
            })
        {
            caption(
                ui,
                trf!("USB {0} · {1}", format_args!("{pid:04X}"), notice(err)),
            );
            caption(
                ui,
                tr("Edits stay in this profile until you refresh and confirm a change."),
            );
        } else {
            caption(
                ui,
                if connected {
                    tr("Refresh fan settings to check this system before applying a saved change.")
                } else {
                    tr("Editing this profile only. Open the connected system to apply changes.")
                },
            );
        }
        if connected
            && controller.is_none()
            && ui
                .add_enabled_ui(
                    self.pending.is_none() && !self.hardware.pending_read(pid),
                    |ui| small(ui, tr("Refresh fan settings")),
                )
                .inner
                .clicked()
        {
            self.hardware.queue_read(pid);
        }
        if full
            && screens::laptop_rate(pid) == Some(screens::DISPLAY)
            && let Some(idx) = p.tabs().iter().position(|name| *name == "Display")
            && ui.link(tr("Screen refresh rate · Display")).clicked()
        {
            self.open_section(idx);
        }
    }
}

#[test]
fn custom_cpu_boost_is_a_single_reviewed_preset_independent_of_hyperboost() {
    const PID: u16 = 0x02b7;
    let ctx = Context::default();
    let mut live: Setting = serde_json::from_value(serde_json::json!({
        "pid": PID, "battery": false, "adapter": [18, 14], "code": 4, "max_fan": false,
        "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
        "limits": null, "levels": [2, 2]
    }))
    .unwrap();
    let mut form = Form::default();
    let mut saved = Plan::default();
    saved.plugged.mode = 4;
    form.saved
        .insert(profile::key(), Preference::Cooling(Box::new(saved)));
    let before = compatible_plan(PID, &form, Some(live));
    let mut after = before.clone();
    let mut draw = |events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(360.);
                presets(ui, PID, false, &mut after.plugged);
            },
        )
    };
    let count_boost = |f: &FullOutput| {
        f.shapes
            .iter()
            .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Boost")))
            .count()
    };
    assert_eq!(count_boost(&draw(vec![])), 1);
    super::tests::click_label(&mut draw, tr("Boost"));
    assert_eq!(after.plugged.tuning().levels, Some([3, 2]));
    let change = one(PID, live, false, &before, &after).unwrap();
    assert_eq!(change.previous, Value::PerformanceMode(live));
    live.levels = Some([3, 2]);
    assert_eq!(change.next, Value::PerformanceMode(live));
    assert_eq!(compatible_plan(PID, &form, Some(live)), after);
    let review = Request {
        pid: PID,
        profile: "Save".into(),
        plan: Some((Policy::Follow(after), live)),
    }
    .confirmation();
    assert!(review.contains("Custom · Auto · CPU Boost / GPU High"));
    for (pid, battery) in [(0x02c6, false), (PID, true)] {
        let mut bank = before.plugged.clone();
        let f = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(360.);
            presets(ui, pid, battery, &mut bank);
        });
        assert_eq!(count_boost(&f), 0);
    }
}

#[test]
fn performance_reading_expires_only_after_a_known_power_transition() {
    for battery in [false, true] {
        assert!(!source_changed(battery, None));
        assert!(!source_changed(battery, Some(Source::Shared)));
        assert_eq!(source_changed(battery, Some(Source::Plugged)), battery);
        assert_eq!(source_changed(battery, Some(Source::Battery)), !battery);
    }
}

#[test]
fn blade_cooling_cards_explain_blocked_edits_and_review_each_live_change() {
    use crate::catalog::system::banks::Supply;
    use std::time::Instant;
    const PID: u16 = 0x02e0;
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let p = &PRODUCTS[&PID];
    app.hardware.selected = Some(PID);
    app.hardware.connected = vec![PID];
    let cards = groups(&app, p, "Performance");
    let reading = |rating| -> Setting {
        serde_json::from_value(serde_json::json!({
            "pid": PID, "battery": false, "adapter": [rating, 17], "code": 0,
            "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
            "limits": {"min":33,"default":43,"max":54}, "levels": null
        })).unwrap()
    };
    let low = reading(7);
    let ac = reading(17);
    for (card, review) in [
        ("Performance Modes", "Review performance mode"),
        ("Fan Control", "Review fan speed"),
    ] {
        let group = cards.iter().find(|g| g.name == card).unwrap();
        let before = Plan::new(PID, Some(ac));
        let mut plan = before.clone();
        if card == "Performance Modes" {
            plan.plugged.mode = 2;
        } else {
            let tune = plan.plugged.settings.entry(0).or_default();
            tune.control = Fan::Fixed;
            tune.fixed = Some(4200);
        }
        assert!(one(PID, low, false, &before, &plan).is_none());
        assert!(one(PID, ac, true, &before, &plan).is_none());
        let expected = plan.next_change(ac).unwrap().unwrap();
        let edit = one(PID, ac, false, &before, &plan).unwrap();
        assert_eq!(edit.next, Value::PerformanceMode(expected));
        let mut form = Form::default();
        form.saved
            .insert(profile::key(), Preference::Cooling(Box::new(plan)));
        for (snapshot, message) in [
            (None, "Refresh fan settings"),
            (Some(Err("No reply".into())), "USB 02E0 · No reply"),
            (
                Some(Ok(Value::PerformanceMode(low))),
                "100 W, 280 W recommended",
            ),
            (Some(Ok(Value::PerformanceMode(ac))), review),
        ] {
            app.hardware.readings = snapshot
                .into_iter()
                .map(|v| (Control::PerformanceMode, v, None))
                .collect();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.data_mut(|d| {
                    d.insert_temp(
                        Id::new("current system supply"),
                        (
                            Instant::now(),
                            Supply {
                                source: Some(Source::Plugged),
                                percent: None,
                            },
                        ),
                    )
                });
                ui.set_width(360.);
                ui.push_id(card, |ui| app.cooling_card(ui, p, group, &mut form));
            });
            let has = |text: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains(text)))
            };
            assert!(has(message), "{card} missing {message}");
            assert!(has("Refresh fan settings"));
            assert_eq!(has(review), message == review);
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert!(!app.hardware.pending_read(PID));
        }
    }
}

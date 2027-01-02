//! Performance presets are per source. A click edits only its own
//! property. Applying the two complete banks is always a reviewed action.
//! Filled choices are in use on the laptop, outlined ones are only saved.
use super::*;
use crate::catalog::{
    Change, Control, Value,
    system::{
        banks::Source,
        cooling::{
            self, Limits, Mode, Setting, hyperboost,
            profile::{self, Control as Fan, Plan, Tuning},
            session::{Policy, Request, Status},
        },
    },
};
pub(super) mod graph;

pub(super) fn panel(pid: u16, title: &str) -> bool {
    title == "Performance Modes" && !cooling::modes(pid).is_empty()
        || title == "Fan Control" && profile::graph(pid)
}
/// Why this mode or power source has no manual fan speed.
fn automatic_only(pid: u16, m: &Mode, battery: bool) -> Option<String> {
    if battery {
        return Some(tr("Fans are automatic on battery.").into());
    }
    (!m.fixed).then(|| {
        let manual = cooling::modes(pid)
            .iter()
            .filter(|mode| mode.fixed && !mode.pad && mode.shown(false))
            .map(|mode| tr(mode.name))
            .collect::<Vec<_>>();
        trf!("Fixed fan speed works in {0}.", manual.join(", "))
    })
}
fn presets(ui: &mut Ui, pid: u16, battery: bool, bank: &mut profile::Bank, live: Option<Setting>) {
    let choices = cooling::modes(pid)
        .iter()
        .filter(|m| m.shown(battery) && !m.pad)
        .collect::<Vec<_>>();
    let warning = cooling::saver_warning(pid, live);
    let items = choices
        .iter()
        .map(|m| Segment {
            enabled: m.code(false) != 3 || warning.is_none(),
            ..Segment::new(tr(m.name))
        })
        .collect::<Vec<_>>();
    // A reading describes one power source. The other is only ever a plan.
    let now = live.filter(|v| v.belongs_to(pid) && v.battery == battery);
    let filled = now.and_then(|v| choices.iter().position(|m| v.code == m.code(battery)));
    let outlined = choices.iter().position(|m| bank.mode == m.code(false));
    if let Some(i) = state_strip(ui, &items, filled, outlined) {
        bank.mode = choices[i].code(false);
    }
    if battery && let Some(reason) = warning {
        caption(ui, tr(reason));
    }
    let Ok(m) = bank.definition(pid, battery) else {
        return;
    };
    if m.levels {
        let mut tune = bank.tuning();
        // A reported High/High pair can be lowered, but must not be
        // copied into a new profile or misrepresented as Medium/Medium.
        let reported = now
            .filter(|v| v.code == m.code(battery))
            .and_then(|v| v.levels);
        let before = tune
            .levels
            .or_else(|| reported.filter(|&pair| m.standard_levels(pair)));
        let mut pair = before.unwrap_or([1, 1]);
        if hardware::cooling::presets(ui, m, reported, tune.levels, &mut pair)
            && before != Some(pair)
        {
            tune.levels = Some(pair);
            bank.settings.insert(bank.mode, tune);
        }
    }
}
/// What the fans do now, for the filled segment.
#[derive(Clone, Copy, PartialEq)]
enum Running {
    Unknown,
    Fan(Fan),
    /// The speed all fans share, in RPM, if they have the same one.
    Fixed(Option<u16>),
    Max {
        can_stop: bool,
    },
}
impl Running {
    fn new(live: Option<Setting>, following: Option<&Status>) -> Self {
        let Some(v) = live else {
            return Self::Unknown;
        };
        if v.max_fan_on() {
            Self::Max {
                can_stop: following.is_none() && v.stop_max_fan().is_some(),
            }
        } else if v.fan_warning().is_some() {
            Self::Unknown
        } else if following.is_some_and(|s| s.curve) {
            Self::Fan(Fan::Curve)
        } else if v.fixed() {
            Self::Fixed(v.target().map(|n| u16::from(n) * 100))
        } else {
            Self::Fan(Fan::Auto)
        }
    }
    /// What counts for the mode in view. Another mode's fans say nothing about
    /// its saved choice. Only Max fan holds in every mode.
    fn in_mode(self, active: bool) -> Self {
        match self {
            Self::Max { .. } => self,
            _ if active => self,
            _ => Self::Unknown,
        }
    }
}
enum Edit {
    PointRemoved,
    /// An action on the laptop. The saved choice stays as it is.
    StopMaxFan,
}
fn fans(
    ui: &mut Ui,
    pid: u16,
    m: &Mode,
    battery: bool,
    limits: Option<Limits>,
    running: Running,
    tune: &mut Tuning,
) -> Option<Edit> {
    let reason = automatic_only(pid, m, battery);
    let factory = profile::factory(pid, m.code(false)).filter(|_| reason.is_none());
    let can_stop = running == Running::Max { can_stop: true };
    let mut kinds = vec![Some(Fan::Auto), Some(Fan::Fixed)];
    let mut items = vec![
        Segment {
            tip: can_stop.then(|| tr("Turn off Max fan…")),
            ..Segment::new(tr("Auto"))
        },
        Segment {
            enabled: reason.is_none(),
            tip: reason.as_deref(),
            ..Segment::new(tr("Fixed"))
        },
    ];
    if factory.is_some() || running == Running::Fan(Fan::Curve) {
        kinds.push(Some(Fan::Curve));
        items.push(Segment {
            enabled: factory.is_some(),
            ..Segment::new(tr("Curve"))
        });
    }
    if matches!(running, Running::Max { .. }) {
        kinds.push(None);
        items.push(Segment {
            enabled: false,
            ..Segment::new(tr("Max"))
        });
    }
    let find = |kind| kinds.iter().position(|k| *k == kind);
    let filled = match running {
        Running::Unknown => None,
        Running::Fan(kind) => find(Some(kind)),
        Running::Fixed(_) => find(Some(Fan::Fixed)),
        Running::Max { .. } => find(None),
    };
    let bounds = limits.unwrap_or(m.reference);
    let mut stop = None;
    if let Some(i) = state_strip(ui, &items, filled, find(Some(tune.control))) {
        match kinds[i] {
            Some(Fan::Auto) if can_stop => stop = Some(Edit::StopMaxFan),
            Some(kind) => {
                tune.control = kind;
                if kind == Fan::Fixed {
                    // Choosing what runs now must not review another speed.
                    if let Running::Fixed(Some(rpm)) = running {
                        tune.fixed = Some(rpm);
                    }
                    tune.fixed.get_or_insert(u16::from(bounds.default) * 100);
                }
                if kind == Fan::Curve && tune.curve.is_none() {
                    tune.curve = factory.cloned();
                }
            }
            None => (),
        }
    }
    if let Some(reason) = reason {
        caption(ui, reason);
        return stop;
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
                let removed = graph::edit(ui, pid, m.code(false), limits, c);
                caption(
                    ui,
                    tr(
                        "If a selected temperature is unavailable or reaches the graph limit, the curve stops and UnSynapsed requests automatic cooling.",
                    ),
                );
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
                return removed.then_some(Edit::PointRemoved).or(stop);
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
    stop
}

fn one(pid: u16, previous: Setting, battery: bool, before: &Plan, after: &Plan) -> Option<Change> {
    if !previous.belongs_to(pid) || previous.battery != battery {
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
            .zip(old.levels.or(previous.levels)?.into_iter().zip(t.levels?))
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
    let saved = match form.get(&profile::key()) {
        Some(Preference::Cooling(plan)) => {
            // Older profiles could store High/High on a single-High model.
            // Keep the rest of both banks and never replay the invalid pair.
            let mut plan = (**plan).clone();
            for mode in cooling::modes(pid) {
                if mode.standard_levels([2, 2])
                    && !mode.allows_levels([2, 2])
                    && let Some(tune) = plan.plugged.settings.get_mut(&mode.code(false))
                    && tune.levels == Some([2, 2])
                {
                    tune.levels = None;
                }
            }
            plan.validate(pid).is_ok().then_some(plan)
        }
        _ => None,
    };
    let mut plan = match saved {
        Some(plan) => plan,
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
        && live.belongs_to(pid)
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

fn boost_checks(
    ui: &mut Ui,
    pid: u16,
    live: Option<Setting>,
    blade: bool,
    pad: bool,
    running: bool,
) {
    ui.collapsing(tr("HyperBoost checks"), |ui| {
        for (label, result) in hyperboost::checks(pid, live, blade, pad, running) {
            let status = match result {
                Some(true) => tr("OK"),
                Some(false) => tr("Blocked"),
                None => tr("Unverified"),
            };
            caption(ui, format!("{} · {status}", tr(label)));
        }
    });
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
                self.hardware.display_rows().iter().find_map(|(_, v, _)| {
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
        let plan = compatible_plan(pid, form, value);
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
            if full {
                boost_checks(ui, pid, value, true, true, true);
            }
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
            boost_checks(
                ui,
                pid,
                live,
                connected && blade.is_some(),
                pad.is_some(),
                false,
            );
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
        let edit = ui.id().with(("thermal", id, battery));
        let baseline = (plan, value);
        let before = hardware::held_preview(ui, edit, &baseline).unwrap_or(baseline);
        let mut plan = before.0.clone();
        let bank = plan.at(battery);
        if full {
            ui.add_space(6.);
            presets(ui, pid, battery, bank, value);
            if battery && let Some(state) = value.and_then(Setting::battery_boost_status) {
                caption(
                    ui,
                    format!(
                        "{} · {} · {}",
                        tr("CPU Boost on battery"),
                        tr(state),
                        tr("Read only")
                    ),
                );
            }
        }
        let mut edited = None;
        if !full || !profile::graph(pid) {
            if full {
                ui.add_space(12.);
                ui.label(tr("FAN CONTROL"));
            }
            if let Ok(m) = bank.definition(pid, battery) {
                let limits = value
                    .filter(|v| v.battery == battery && v.code == m.code(battery))
                    .and_then(|v| v.limits);
                let live = value.filter(|v| v.battery == battery);
                let running = Running::new(live, controller.as_ref())
                    .in_mode(live.is_some_and(|v| v.code == m.code(battery)));
                let mut tune = bank.tuning();
                edited = ui
                    .push_id(("tuning", m.code(false), battery), |ui| {
                        fans(ui, pid, m, battery, limits, running, &mut tune)
                    })
                    .inner;
                if tune != bank.tuning() {
                    bank.settings.insert(bank.mode, tune);
                }
            }
            let rpm = controller.as_ref().and_then(|s| s.readings).or_else(|| {
                connected
                    .then(|| {
                        self.hardware.display_rows().iter().find_map(|(_, v, _)| {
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
        if before.0 != plan
            && let Err(e) = plan.validate(pid)
        {
            caption(ui, notice(e.to_string()));
            return;
        }
        let completed = hardware::completed_edit(ui, edit, before, (plan.clone(), value));
        if matches!(edited, Some(Edit::PointRemoved)) || completed.is_some() {
            form.set(key.clone(), Preference::Cooling(Box::new(plan.clone())));
            if self.save_completed_preferences(p, form, std::slice::from_ref(&key))
                && let Some((old, _)) = completed
                && controller.is_none()
                && let Some(v) = live
                && self.pending.is_none()
                && let Some(change) = one(pid, v, battery, &old, &plan)
            {
                self.confirmation = Some(Job::Change(change));
            }
        }
        if matches!(edited, Some(Edit::StopMaxFan))
            && let Some(v) = live
            && let Some(next) = v.stop_max_fan()
            && self.pending.is_none()
            && !self.hardware.pending_read(pid)
            && self.confirmation.is_none()
        {
            self.confirmation = Some(Job::Change(change(pid, v, next)));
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
                        let unit = crate::ui::cooler::fahrenheit(ui);
                        caption(
                            ui,
                            format!("{kind}  {}", crate::ui::cooler::temperature(n, unit)),
                        );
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
            } else if full && let Err(e) = plan.validate_follow(v) {
                if !battery {
                    caption(ui, notice(e.to_string()));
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
            && let Some(err) = self.hardware.display_rows().iter().find_map(|(c, r, _)| {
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
fn a_cancelled_fixed_speed_cannot_be_saved_by_the_next_fan_mode() {
    use crate::ui::test_input::{button, frame, key};
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = Context::default();
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        let p = &crate::catalog::PRODUCTS[&0x02e0];
        let g = Group {
            name: "Fan Control",
            hardware: None,
            fields: Vec::new(),
            model_fields: Vec::new(),
        };
        let mut plan = Plan::default();
        let tune = plan.plugged.settings.entry(0).or_default();
        tune.control = Fan::Fixed;
        tune.fixed = Some(4300);
        let mut form = Form::default();
        form.saved
            .insert(profile::key(), Preference::Cooling(Box::new(plan.clone())));
        let mut draw = |events| {
            frame(&ctx, 600., events, |ui| {
                app.cooling_card(ui, p, &g, &mut form)
            })
        };
        let at = draw(vec![])
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r) if r.rect.height() == 6. && r.rect.width() > 150. => {
                    Some(r.rect.right_center() - vec2(12., 0.))
                }
                _ => None,
            })
            .expect("fixed speed slider");
        draw(vec![
            Event::PointerMoved(at),
            button(at, PointerButton::Primary, true),
        ]);
        draw(vec![key(Key::Escape)]);
        draw(vec![button(at, PointerButton::Primary, false)]);
        super::tests::click_label(&mut draw, "Auto");
        let book = &app.library.products[&p.model];
        plan.plugged.settings.get_mut(&0).unwrap().control = Fan::Auto;
        assert_eq!(
            book.preferences[&book.selected][&profile::key()],
            Preference::Cooling(Box::new(plan))
        );
        assert!(form.draft.is_empty() && script.next_request().is_none());
    });
}

#[test]
fn a_saved_saver_is_visible_but_needs_local_evidence_for_selection() {
    for (pid, allowed) in [
        (0x02c5, false),
        (0x02c6, false),
        (0x02c7, false),
        (0x02e0, true),
        (0x02e1, true),
    ] {
        let ctx = Context::default();
        let mut bank = profile::Bank::default();
        let click = |bank: &mut profile::Bank, label| {
            super::tests::click_label(
                &mut |events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(360.);
                            presets(ui, pid, true, bank, None);
                        },
                    )
                },
                tr(label),
            );
        };
        click(&mut bank, "Battery Saver");
        assert_eq!(bank.mode == 3, allowed);
        bank.mode = 3;
        click(&mut bank, "Balanced");
        assert_eq!(bank.mode, 0);
    }
}

#[test]
fn single_high_editor_disables_a_conflict_but_allows_recovery_and_keeps_saved_fans() {
    for pid in [0x02c5, 0x02c6, 0x02e0] {
        let ctx = Context::default();
        let mut form = Form::default();
        let mut saved = Plan::default();
        saved.plugged.mode = 4;
        let tune = saved.plugged.settings.entry(4).or_default();
        tune.fixed = Some(4000);
        tune.levels = Some([2, 2]);
        form.saved
            .insert(profile::key(), Preference::Cooling(Box::new(saved)));
        for (pair, click, expected) in [
            ([1, 2], "High", Some([1, 2])),
            ([2, 2], "Medium", Some([1, 2])),
        ] {
            let live: Setting = serde_json::from_value(serde_json::json!({
                "pid": pid, "battery": false, "adapter": [18, 14], "code": 4,
                "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
                "limits": null, "levels": pair
            })).unwrap();
            let before = compatible_plan(pid, &form, Some(live));
            before.validate(pid).unwrap();
            assert_eq!(before.plugged.tuning().fixed, Some(4000));
            let mut after = before.clone();
            super::tests::click_label(
                &mut |events| {
                    crate::ui::offscreen_frame(
                        &ctx,
                        RawInput {
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            ui.set_width(360.);
                            presets(ui, pid, false, &mut after.plugged, Some(live));
                        },
                    )
                },
                tr(click),
            );
            assert_eq!(after.plugged.tuning().levels, expected);
            assert_eq!(
                one(pid, live, false, &before, &after).is_some(),
                pair == [2, 2]
            );
        }
    }
}

#[test]
fn custom_cpu_boost_is_a_single_reviewed_preset_independent_of_hyperboost() {
    reviewed_custom(0x02b7, "Boost", 1, 3);
}

#[test]
fn old_custom_and_max_buttons_only_edit_the_selected_processor() {
    for pid in [0x0234, 0x0245, 0x024c] {
        reviewed_custom(pid, "Low", 2, 0);
    }
    for pid in [0x02c7, 0x02e1] {
        reviewed_custom(pid, "Max", 2, 3);
    }
}

#[cfg(test)]
fn reviewed_custom(pid: u16, button: &str, count: usize, target: u8) {
    let ctx = Context::default();
    let mut live: Setting = serde_json::from_value(serde_json::json!({
        "pid": pid, "battery": false, "adapter": [18, 14], "code": 4, "max_fan": false,
        "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
        "limits": null, "levels": [2, 2]
    }))
    .unwrap();
    let mut form = Form::default();
    let mut saved = Plan::default();
    saved.plugged.mode = 4;
    form.saved
        .insert(profile::key(), Preference::Cooling(Box::new(saved)));
    let before = compatible_plan(pid, &form, Some(live));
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
                presets(ui, pid, false, &mut after.plugged, Some(live));
            },
        )
    };
    let count_button = |f: &FullOutput| {
        f.shapes
            .iter()
            .filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr(button)))
            .count()
    };
    assert_eq!(count_button(&draw(vec![])), count);
    super::tests::click_label(&mut draw, tr(button));
    assert_eq!(after.plugged.tuning().levels, Some([target, 2]));
    let change = one(pid, live, false, &before, &after).unwrap();
    assert_eq!(change.previous, Value::PerformanceMode(live));
    live.levels = Some([target, 2]);
    assert_eq!(change.next, Value::PerformanceMode(live));
    assert_eq!(compatible_plan(pid, &form, Some(live)), after);
    // A stale view after changing laptops cannot reinterpret CPU Boost
    // as Max, or seed a previously blank pair on an older controller.
    let other = if pid == 0x02c7 { 0x02b7 } else { 0x02c7 };
    assert_eq!(Plan::new(other, Some(live)), Plan::default());
    assert_eq!(
        compatible_plan(other, &form, Some(live))
            .plugged
            .tuning()
            .levels,
        None
    );
    assert!(one(other, live, false, &after, &before).is_none());
    let review = Request {
        pid,
        profile: "Save".into(),
        plan: Some((Policy::Follow(after), live)),
    }
    .confirmation();
    assert!(review.contains(&format!("Custom · Auto · CPU {button} / GPU High")));
    for battery in [false, true] {
        let mut bank = before.plugged.clone();
        if !battery {
            bank.mode = 0;
        }
        let f = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            ui.set_width(360.);
            presets(ui, pid, battery, &mut bank, None);
        });
        assert_eq!(count_button(&f), 0);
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

#[test]
fn manual_speed_hint_names_the_reason_that_applies() {
    for pid in [0x29f, 0x2c5] {
        for m in cooling::modes(pid).iter().filter(|m| !m.pad) {
            let plugged = automatic_only(pid, m, false);
            assert_eq!(plugged.is_none(), m.fixed, "{pid:04X} {}", m.name);
            if let Some(text) = plugged.filter(|_| m.shown(false)) {
                assert!(text.starts_with("Fixed fan speed works in Balanced"));
            }
            assert_eq!(
                automatic_only(pid, m, true).unwrap(),
                "Fans are automatic on battery."
            );
        }
    }
}

#[cfg(test)]
fn blade_16(code: u8, levels: Option<[u8; 2]>, max_fan: bool) -> Setting {
    serde_json::from_value(serde_json::json!({
        "pid": 0x29f, "battery": false, "adapter": [18, 14], "code": code,
        "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
        "limits": {"min":22,"default":35,"max":53}, "levels": levels, "max_fan": max_fan
    }))
    .unwrap()
}

/// The fill and the outline around a label.
#[cfg(test)]
fn states(frame: &FullOutput, label: &str) -> Vec<(bool, bool)> {
    let mut found = Vec::new();
    for s in &frame.shapes {
        let Shape::Text(t) = &s.shape else { continue };
        if t.galley.text() != label {
            continue;
        }
        let at = t.visual_bounding_rect().center();
        let boxes = frame.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Rect(r) if r.rect.height() < 36. && r.rect.contains(at) => Some(r),
            _ => None,
        });
        let (mut filled, mut outlined) = (false, false);
        for r in boxes {
            filled |= r.fill == GREEN;
            outlined |= r.stroke.color == GREEN && r.stroke.width > 0.;
        }
        found.push((filled, outlined));
    }
    found
}

#[test]
fn a_strip_shows_the_live_choice_and_the_saved_one() {
    let ctx = Context::default();
    let live = blade_16(4, Some([0, 2]), false);
    let mut bank = profile::Bank {
        mode: 4,
        ..Default::default()
    };
    bank.settings.entry(4).or_default().levels = Some([1, 2]);
    let draw = |bank: &mut profile::Bank, battery, live, events| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                ui.set_width(600.);
                presets(ui, 0x29f, battery, bank, live);
            },
        )
    };
    let frame = draw(&mut bank, false, Some(live), vec![]);
    assert_eq!(states(&frame, "Custom"), [(true, false)]);
    assert_eq!(states(&frame, "Low"), [(true, false), (false, false)]);
    assert_eq!(states(&frame, "Medium"), [(false, true), (false, false)]);
    assert_eq!(states(&frame, "High"), [(false, false), (true, false)]);
    // The live choice can be clicked to take the saved one back.
    super::tests::click_label(
        &mut |events| draw(&mut bank, false, Some(live), events),
        "Low",
    );
    assert_eq!(bank.tuning().levels, Some([0, 2]));
    // Without a reading nothing claims to be in use.
    let frame = draw(&mut bank, false, None, vec![]);
    assert_eq!(states(&frame, "Custom"), [(false, true)]);
    // A reading on AC says nothing about the battery settings.
    bank.mode = 0;
    let frame = draw(&mut bank, true, Some(blade_16(0, None, false)), vec![]);
    assert_eq!(states(&frame, "Balanced"), [(false, true)]);
}

#[test]
fn max_fan_is_shown_on_the_strip_and_auto_only_reviews_turning_it_off() {
    use crate::catalog::system::banks::Supply;
    use std::time::Instant;
    const PID: u16 = 0x029f;
    for (code, can_stop) in [(4, true), (0, false)] {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &PRODUCTS[&PID];
        app.hardware.selected = Some(PID);
        app.hardware.connected = vec![PID];
        let cards = groups(&app, p, "Performance");
        let group = cards
            .iter()
            .find(|g| g.name == "Performance Modes")
            .unwrap();
        let live = blade_16(code, None, true);
        app.hardware.readings = vec![(
            Control::PerformanceMode,
            Ok(Value::PerformanceMode(live)),
            None,
        )];
        let mut form = Form::default();
        let mut draw = |app: &mut App, events| {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500., 2000.))),
                    events,
                    ..Default::default()
                },
                |ui| {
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
                    app.cooling_card(ui, p, group, &mut form);
                },
            )
        };
        let frame = draw(&mut app, vec![]);
        assert_eq!(states(&frame, tr("Max")), [(true, false)]);
        super::tests::click_label(&mut |events| draw(&mut app, events), tr("Auto"));
        assert!(app.pending.is_none());
        match app.confirmation {
            Some(Job::Change(edit)) if can_stop => {
                let next = live.stop_max_fan().unwrap();
                assert_eq!(edit.next, Value::PerformanceMode(next));
            }
            None if !can_stop => {}
            _ => panic!("unexpected review in mode {code}"),
        }
        assert!(form.draft.is_empty());
    }
}

#[cfg(test)]
fn fan_strip(
    ctx: &Context,
    width: f32,
    running: Running,
    tune: &mut Tuning,
    events: Vec<Event>,
) -> FullOutput {
    const PID: u16 = 0x02e0;
    let m = cooling::modes(PID)
        .iter()
        .find(|m| m.name == "Balanced")
        .unwrap();
    let input = RawInput {
        events,
        ..Default::default()
    };
    crate::ui::offscreen_frame(ctx, input, |ui| {
        ui.set_width(width);
        fans(ui, PID, m, false, None, running, tune);
    })
}

#[test]
fn the_fan_strip_shows_what_runs_even_when_it_is_unknown_or_a_curve() {
    let ctx = Context::default();
    let mut tune = Tuning::default();
    for (running, filled, outlined) in [
        (Running::Unknown, None, Some("Auto")),
        (Running::Fan(Fan::Auto), Some("Auto"), None),
        (Running::Fan(Fan::Curve), Some("Curve"), Some("Auto")),
        (Running::Fixed(Some(4200)), Some("Fixed"), Some("Auto")),
    ] {
        let frame = fan_strip(&ctx, 600., running, &mut tune, vec![]);
        for label in ["Auto", "Fixed", "Curve"] {
            assert_eq!(
                states(&frame, label),
                [(filled == Some(label), outlined == Some(label))],
                "{label}"
            );
        }
    }
}

#[test]
fn choosing_the_running_fixed_speed_keeps_that_speed() {
    for (running, saved, expected) in [
        (Running::Fixed(Some(4200)), None, 4200),
        (Running::Fixed(Some(4200)), Some(3000), 4200),
        (Running::Fan(Fan::Auto), Some(3000), 3000),
    ] {
        let ctx = Context::default();
        let mut tune = Tuning {
            fixed: saved,
            ..Default::default()
        };
        super::tests::click_label(
            &mut |events| fan_strip(&ctx, 600., running, &mut tune, events),
            "Fixed",
        );
        assert_eq!(tune.control, Fan::Fixed);
        assert_eq!(tune.fixed, Some(expected));
    }
}

#[test]
fn a_mode_that_is_only_viewed_keeps_its_own_saved_speed() {
    let ctx = Context::default();
    let running = Running::Fixed(Some(5000)).in_mode(false);
    let mut tune = Tuning {
        fixed: Some(3000),
        ..Default::default()
    };
    let frame = fan_strip(&ctx, 600., running, &mut tune, vec![]);
    assert_eq!(states(&frame, "Fixed"), [(false, false)]);
    super::tests::click_label(
        &mut |events| fan_strip(&ctx, 600., running, &mut tune, events),
        "Fixed",
    );
    assert_eq!((tune.control, tune.fixed), (Fan::Fixed, Some(3000)));
    for can_stop in [true, false] {
        let max = Running::Max { can_stop };
        assert!(max.in_mode(false) == max);
    }
    let fixed = Running::Fixed(Some(5000));
    assert!(fixed.in_mode(true) == fixed);
}

#[test]
fn a_narrow_fan_strip_names_both_choices_in_its_menu() {
    for (running, label) in [
        (Running::Fan(Fan::Curve), "Curve (saved: Auto)"),
        (Running::Unknown, "Saved: Auto"),
        (Running::Fan(Fan::Auto), "Auto"),
    ] {
        let ctx = Context::default();
        let mut tune = Tuning::default();
        let mut draw = |events| fan_strip(&ctx, 150., running, &mut tune, events);
        assert_eq!(states(&draw(vec![]), label).len(), 1, "{label}");
        super::tests::click_label(&mut draw, label);
        super::tests::click_label(&mut draw, "Fixed");
        assert_eq!(tune.control, Fan::Fixed);
    }
}

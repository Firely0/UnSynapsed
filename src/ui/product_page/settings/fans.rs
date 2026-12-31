//! Fan controls share a temperature chart but keep the units, limits,
//! settings and verification for each controller and port separate.
mod dashboard;
use super::*;
use crate::catalog::{
    Control, Value,
    vent::{self, CORE, Mode, PAD, PWM, Plans, Program, Reading, session::Request},
};

fn visible_for_sampling(ui: &Ui) -> bool {
    // Some hosts keep rendering hidden windows without reporting occlusion.
    // In that case, wait for focus before requesting another measurement.
    ui.is_visible() && ui.input(|i| i.viewport().visible().unwrap_or(i.focused))
}

fn units(ui: &mut Ui, rpm: &mut bool) {
    ui.label(tr("Display"));
    let mut selected = usize::from(*rpm);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(136.), 36.), Sense::hover());
    segments(ui, r, "fan-display-units", &["%", "RPM"], &mut selected);
    *rpm = selected == 1;
}

fn presets(ui: &mut Ui, pid: u16, program: &mut Program) {
    let labels = program.options(pid).into_iter().map(tr).collect::<Vec<_>>();
    if let Some(index) = option_strip(ui, &labels, usize::from(program.index_for(pid))) {
        program.index = index as u8;
    }
}

fn curve(ui: &mut Ui, pid: u16, program: &mut Program, rpm: &mut bool, fahrenheit: Option<bool>) {
    if pid != PWM {
        ui.horizontal_wrapped(|ui| units(ui, rpm));
        presets(ui, pid, program);
    }
    ui.label(tr("Temperature"));
    let sources = vent::sources(pid);
    let labels = sources
        .iter()
        .map(|sensor| tr(sensor.name()))
        .collect::<Vec<_>>();
    let selected = sources
        .iter()
        .position(|sensor| *sensor == program.source)
        .unwrap_or(sources.len());
    if sources.len() == 1 && selected == 0 {
        ui.label(labels[0]);
    } else if let Some(i) = option_strip(ui, &labels, selected) {
        program.source = sources[i];
    }
    super::performance::graph::external(ui, pid, program, *rpm, fahrenheit);
}

fn channel(ui: &mut Ui, pid: u16, program: &mut Program, rpm: &mut bool, unit: Option<bool>) {
    if pid == PWM {
        ui.label(tr("Mode"));
    }
    let modes = vent::modes(pid);
    let labels = modes
        .iter()
        .map(|mode| tr(mode.label(pid)))
        .collect::<Vec<_>>();
    let selected = modes
        .iter()
        .position(|mode| *mode == program.mode)
        .unwrap_or(modes.len());
    if let Some(i) = option_strip(ui, &labels, selected) {
        program.mode = modes[i];
    }
    match program.mode {
        Mode::Auto if pid == CORE => {
            caption(ui, tr("The enclosure manages its fan automatically."));
        }
        Mode::Auto => {
            if pid == PWM {
                ui.label(tr("Preset"));
            }
            presets(ui, pid, program);
        }
        Mode::Fixed => {
            let (lo, hi) = vent::limits(pid);
            ui.label(tr("Speed"));
            amount(
                ui,
                "fan-duty",
                &mut program.levels[0],
                lo..=hi,
                1,
                "%",
                true,
            );
        }
        Mode::Curve => curve(ui, pid, program, rpm, unit),
        Mode::Off => (),
    }
}

impl App {
    pub(super) fn system_temperatures(&mut self, ui: &mut Ui, pid: u16) -> bool {
        if !self.stopped && !self.closing && visible_for_sampling(ui) {
            self.poll_temperatures(ui.ctx());
        }
        dashboard::system(ui, pid, &self.temperatures)
    }

    pub(super) fn fan_card(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
        if let Some(job) = self.fan_editor(ui, p, form) {
            self.send(job);
        }
    }

    /// Only direct actions leave the editor. Reviewed requests stay in
    /// confirmation until the user approves them.
    fn fan_editor(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) -> Option<Job> {
        let pid = p.pid;
        let profile = self
            .library
            .products
            .get(&p.model)
            .map_or("Default", |s| s.selected.as_str())
            .to_owned();
        let connected = self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && !self.product.preview
            && !self.catalog_preview(pid);
        let mut live = BTreeMap::new();
        let mut rpm = BTreeMap::new();
        let mut errors = BTreeMap::new();
        if connected {
            for (c, result, _) in &self.hardware.readings {
                match (c, result) {
                    (Control::Vent(i), Ok(Value::Vent(v))) => {
                        live.insert(*i, *v);
                    }
                    (Control::Fan(i), Ok(Value::FanSpeed(v))) => {
                        rpm.insert(*i, *v);
                    }
                    (Control::Vent(i), Err(err)) => {
                        errors.insert(*i, err.clone());
                    }
                    _ => (),
                }
            }
        }
        let k = vent::key(pid);
        let mut plans = match form.get(&k) {
            Some(Preference::Fans(bank)) if bank.validate_saved(pid).is_ok() => (**bank).clone(),
            _ => Plans {
                show_rpm: pid == CORE,
                ..Default::default()
            },
        };
        let session = self.hardware.fan_sessions.get(&pid).cloned();
        let id = ui.id().with(("fans", pid, &profile));
        let mut port = ui
            .data(|d| d.get_temp::<u8>(id))
            .filter(|v| vent::ports(pid).contains(v))
            .or(plans.selected)
            .unwrap_or_else(|| live.keys().next().copied().unwrap_or(1));
        if pid == PWM {
            let ports: Vec<_> = vent::ports(pid).collect();
            super::controller_grid::channels(ui, &ports, 4, 125., 8., |ui, i| {
                ui.push_id(("fan-channel", i), |ui| {
                    let mut label = notice(vent::name(pid, i));
                    if let Some(name) = plans.names.get(&i) {
                        label.push_str(&format!(" · {name}"));
                    }
                    // RPM is shown only when the current device supplied it.
                    // Otherwise show the program selected by the local editor.
                    let detail = rpm.get(&i).map_or_else(
                        || {
                            let program = plans.channels.get(&i).cloned().unwrap_or_else(|| {
                                live.get(&i)
                                    .map_or_else(|| Program::default_for(pid), |v| v.initial(pid))
                            });
                            tr(program.mode.label(pid)).to_owned()
                        },
                        |n| format!("{n} RPM"),
                    );
                    if super::controller_grid::tile(ui, &label, &detail, port == i).clicked() {
                        port = i;
                    }
                });
            });
            ui.data_mut(|d| d.insert_temp(id, port));
            ui.separator();
        }
        let current = live.get(&port).copied();
        let channel_key = id.with(port);
        let base = plans.channels.get(&port).cloned().unwrap_or_else(|| {
            current.map_or_else(|| Program::default_for(pid), |v| v.initial(pid))
        });
        let mut program = base.clone();
        let before = plans.clone();
        if pid == PWM {
            let key = channel_key.with("name");
            let mut label = ui
                .data(|d| d.get_temp::<String>(key))
                .or_else(|| plans.names.get(&port).cloned())
                .unwrap_or_else(|| notice(vent::name(pid, port)));
            ui.horizontal_wrapped(|ui| {
                overline(ui, &notice(vent::name(pid, port)));
                ui.label(tr("Fan name"));
                let response = ui.add(
                    TextEdit::singleline(&mut label)
                        .desired_width(178.)
                        .char_limit(40),
                );
                if response.changed() {
                    ui.data_mut(|d| d.insert_temp(key, label.clone()));
                }
                // Keep the translated default out of the user's saved names.
                if response.lost_focus()
                    && let Some(edited) = ui.data_mut(|d| d.remove_temp::<String>(key))
                    && !edited.trim().is_empty()
                    && !edited.chars().any(char::is_control)
                {
                    plans.names.insert(port, edited.trim().to_owned());
                }
            });
        }
        let idle =
            self.pending.is_none() && self.confirmation.is_none() && !self.stopped && !self.closing;
        let mut fahrenheit = crate::ui::cooler::fahrenheit(ui);
        if pid == PAD {
            if connected && !self.stopped && !self.closing && visible_for_sampling(ui) {
                self.poll_temperatures(ui.ctx());
            }
            let reported = session
                .as_ref()
                .and_then(|s| s.reported.get(&port))
                .copied()
                .filter(|_| connected)
                .or(current);
            if dashboard::overview(
                ui,
                reported,
                connected,
                connected.then_some(&self.temperatures),
                idle && session.is_none(),
                &mut fahrenheit,
            ) {
                return Some(Job::Inspect(PAD));
            }
        } else if connected {
            fahrenheit = self.system_temperatures(ui, pid);
        }
        let mut pad_click = false;
        ui.push_id(channel_key, |ui| {
            ui.add_enabled_ui(pid != PAD || !connected || idle, |ui| {
                if pid == PAD {
                    pad_click = dashboard::controls(
                        ui,
                        &mut program,
                        &mut plans.show_rpm,
                        current,
                        fahrenheit,
                    );
                } else {
                    channel(
                        ui,
                        pid,
                        &mut program,
                        &mut plans.show_rpm,
                        connected.then_some(fahrenheit),
                    )
                }
            });
        });
        if let Some(v) = current
            && pid != PAD
        {
            caption(ui, trf!("On device · {0}", notice(v.title())));
            if let Reading::Core { low, high, .. } = v {
                caption(ui, trf!("Available   {0}–{1} RPM", low, high));
                caption(ui, tr("Target only · No tachometer"));
            } else if pid == PWM {
                let speed = rpm.get(&port).map_or_else(
                    || tr("Fan tachometer unavailable").to_owned(),
                    |n| format!("{n} RPM"),
                );
                caption(ui, format!("{} · {speed}", tr("Measured")));
            }
        } else if let Some(e) = errors.get(&port) {
            caption(ui, notice(e));
        }
        let mut saved_all = false;
        if pid == PWM {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let linked_now =
                    check_option(ui, &mut plans.linked, tr("Link ports")).changed() && plans.linked;
                if (!plans.linked && small(ui, tr("Copy to all fans")).clicked())
                    || linked_now
                    || (plans.linked && program != base)
                {
                    for i in vent::ports(pid) {
                        plans.channels.insert(i, program.clone());
                    }
                }
            });
        }
        if before != plans || base != program {
            if pid == PWM {
                plans.selected = Some(port);
            }
            // Renaming an imported fan without a thermal plan must not add
            // a synthesized program. A speed or preset edit is independent.
            if pid != PWM || program != base || plans.channels.contains_key(&port) {
                plans.channels.insert(port, program.clone());
            }
            if let Err(e) = plans.validate_saved(pid) {
                caption(ui, notice(e.to_string()));
                return None;
            }
            form.set(k.clone(), Preference::Fans(Box::new(plans.clone())));
        }
        let direct = pid == PAD
            && session.is_none()
            && program.mode != Mode::Curve
            && matches!(
                current,
                Some(Reading::Pad { .. } | Reading::PadTargets { .. })
            );
        // An explicit preset click can matter even if the editor already
        // shows it. The two pad selectors can have different owners.
        let mut activated = pad_click && ui.input(|i| i.focused);
        // Invalidate a held drag if readback changed in the meantime.
        let original = current.filter(|_| pid == PAD);
        if let Some((old, _)) = hardware::completed_edit(
            ui,
            channel_key.with("change"),
            (before, original),
            (plans.clone(), original),
        ) {
            if !self.save_completed_preferences(p, form, std::slice::from_ref(&k)) {
                return None;
            }
            // Changing units, names or curve points is local. Only a
            // completed single-channel preset or speed edit can reach the fan.
            activated |= current.is_some_and(|v| {
                old.channels
                    .get(&port)
                    .map_or_else(|| v.initial(pid) != program, |prior| prior != &program)
            });
        }
        // First fill an absent speed locally. Applying it remains a distinct
        // button after the saved level and the live pad have been reviewed.
        if pid == PAD && program.mode == Mode::Fixed && base.unset[usize::from(program.fixed)] {
            activated = false;
        }
        let mut review = activated
            && !plans.linked
            && program.mode != Mode::Curve
            && current.is_some_and(|v| {
                v.allows(program.mode)
                    && v.target(&program, None).is_ok_and(|next| {
                        (pid == PAD && program.mode == Mode::Off) || !v.same(next)
                    })
            });
        if let Some(status) = session {
            caption(ui, trf!("Fan control active · {0}", status.profile));
            if profile != status.profile
                || status
                    .active
                    .channels
                    .get(&port)
                    .is_some_and(|v| v != &program)
            {
                caption(
                    ui,
                    tr("Stop the session and review the saved changes to use them."),
                );
            }
            if let Some(t) = status.temperature {
                let source = status
                    .active
                    .channels
                    .values()
                    .find(|v| v.mode == Mode::Curve);
                let value = crate::ui::cooler::temperature(t, fahrenheit);
                ui.horizontal_wrapped(|ui| {
                    caption(ui, trf!("Temperature   {0}", value));
                    if let Some(v) = source {
                        caption(ui, format!("{} · {}", tr("Source"), tr(v.source.name())));
                    }
                });
            }
            for (&i, v) in &status.reported {
                caption(
                    ui,
                    format!("{} · {}", notice(vent::name(pid, i)), notice(v.title())),
                );
            }
            if command(ui, tr("Stop fan session")).clicked() && self.pending.is_none() {
                return Some(Job::Fans(Box::new(Request {
                    pid,
                    profile,
                    start: None,
                })));
            }
            return None;
        }
        if !connected || live.is_empty() {
            if !errors.contains_key(&port) {
                caption(
                    ui,
                    tr("Connect the controller and read fan settings to use this profile."),
                );
            }
            return None;
        }
        if !idle {
            caption(
                ui,
                tr("Waiting for the device before reviewing fan settings."),
            );
            return None;
        }
        if direct && current.is_some_and(|v| v.allows(program.mode)) {
            if let Some(v) = current
                && let Ok(target) = v.target(&program, None)
                && !review
                && form.saved.contains_key(&k)
                && !form.draft.contains_key(&k)
                && !dashboard::reported(v, target)
            {
                review = command(ui, trf!("Apply saved {0}", notice(target.title()))).clicked();
            }
        } else {
            ui.horizontal_wrapped(|ui| {
                if pid == PAD && program.mode == Mode::Fixed && program.fixed_speed().is_none() {
                    caption(ui, tr("Missing fixed fan speed"));
                } else if pid == PWM
                    && !plans.channels.contains_key(&port)
                    && plans.names.contains_key(&port)
                {
                    caption(
                        ui,
                        tr("Only the fan name is saved. Set a mode or speed to add a fan plan."),
                    );
                } else if current.is_some_and(|v| v.allows(program.mode)) {
                    review |= command(ui, tr("Review fan settings")).clicked();
                } else if current.is_some() && !(pid == PAD && program.mode == Mode::Curve) {
                    caption(ui, tr("Check the current fan speed before changing it."));
                }
                if pid == PWM
                    && plans
                        .channels
                        .keys()
                        .filter(|n| live.contains_key(n))
                        .count()
                        > 1
                {
                    saved_all = command(ui, tr("Review connected fans")).clicked();
                }
            });
        }
        if review || saved_all {
            if saved_all {
                plans.channels.retain(|n, _| live.contains_key(n));
            } else {
                plans.channels = BTreeMap::from([(port, program)]);
            }
            live.retain(|n, _| plans.channels.contains_key(n));
            if plans.validate(pid).is_ok()
                && plans
                    .channels
                    .iter()
                    .all(|(n, p)| live.get(n).is_some_and(|v| v.allows(p.mode)))
            {
                let job = Job::Fans(Box::new(Request {
                    pid,
                    profile,
                    start: Some((plans, live)),
                }));
                if direct && !saved_all {
                    return Some(job);
                }
                self.confirmation = Some(job);
            } else {
                self.info("Check the selected fan channels and read the controller again.");
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;

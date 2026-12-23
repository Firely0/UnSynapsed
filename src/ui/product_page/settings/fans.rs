//! Fan controls share a temperature chart but keep the units, limits,
//! settings and verification for each controller and port separate.
use super::*;
use crate::catalog::{
    Control, Value,
    vent::{self, CORE, Mode, PAD, PWM, Plans, Program, Reading, session::Request},
};

fn channel(ui: &mut Ui, pid: u16, program: &mut Program, rpm: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        for &m in vent::modes(pid) {
            if ui
                .selectable_label(program.mode == m, tr(m.label(pid)))
                .clicked()
            {
                program.mode = m
            }
        }
    });
    if program.mode == Mode::Off {
        caption(
            ui,
            tr("The pad stops cooling until you select another mode or use its fan button."),
        );
        return;
    }
    if pid == PAD || pid == CORE && program.mode == Mode::Curve {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Display"));
            if ui.selectable_label(!*rpm, "%").clicked() {
                *rpm = false
            }
            if ui.selectable_label(*rpm, "RPM").clicked() {
                *rpm = true
            }
        });
    }
    if program.mode == Mode::Auto && pid == CORE {
        caption(ui, tr("The enclosure manages its fan automatically."));
        return;
    }
    if pid != PWM || program.mode == Mode::Auto {
        let labels = program.options(pid).into_iter().map(tr).collect::<Vec<_>>();
        if let Some(index) = option_strip(ui, &labels, usize::from(program.index_for(pid))) {
            if program.mode == Mode::Fixed {
                program.fixed = index as u8
            } else {
                program.index = index as u8
            }
        }
    }
    match program.mode {
        Mode::Fixed => {
            let n = &mut program.levels[program.fixed as usize];
            let (lo, hi) = vent::limits(pid);
            let unit = if pid == PWM { tr("% duty") } else { " RPM" };
            let pct = pid == PAD && !*rpm;
            let mut v = if pct {
                (u32::from(*n) * 100 / u32::from(hi)) as u16
            } else {
                *n
            };
            let [a, b] = if pct { [lo * 100 / hi, 100] } else { [lo, hi] };
            ui.scope(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 102.).max(100.);
                let step = if pid == PWM || pct { 1. } else { 50. };
                if ui
                    .add(Slider::new(&mut v, a..=b).step_by(step).suffix(if pct {
                        "%"
                    } else {
                        unit
                    }))
                    .changed()
                {
                    *n = if pct {
                        (((u32::from(v) * u32::from(hi) + 2500) / 5000 * 50) as u16).clamp(lo, hi)
                    } else {
                        v
                    };
                }
            });
            if pid == PAD {
                caption(
                    ui,
                    trf!(
                        "{0} RPM · {1}%",
                        *n,
                        (u32::from(*n) * 100 + u32::from(hi) / 2) / u32::from(hi)
                    ),
                );
            }
        }
        Mode::Curve => {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Temperature"));
                for &sensor in vent::sources(pid) {
                    if ui
                        .selectable_label(program.source == sensor, tr(sensor.name()))
                        .clicked()
                    {
                        program.source = sensor;
                    }
                }
            });
            super::performance::graph::external(ui, pid, program, *rpm);
        }
        _ => (),
    }
}

impl App {
    pub(super) fn fan_card(&mut self, ui: &mut Ui, p: &Product, form: &mut Form) {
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
            Some(Preference::Fans(bank)) if bank.validate(pid).is_ok() => (**bank).clone(),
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
            ui.horizontal_wrapped(|ui| {
                for i in vent::ports(pid) {
                    let mut label = plans
                        .names
                        .get(&i)
                        .cloned()
                        .unwrap_or_else(|| notice(vent::name(pid, i)));
                    if let Some(n) = rpm.get(&i) {
                        label.push_str(&format!(" · {n} RPM"))
                    }
                    if ui.selectable_label(i == port, label).clicked() {
                        port = i
                    }
                }
            });
            ui.data_mut(|d| d.insert_temp(id, port));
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
        let idle = self.pending.is_none() && self.confirmation.is_none();
        ui.push_id(channel_key, |ui| {
            ui.add_enabled_ui(pid != PAD || !connected || idle, |ui| {
                channel(ui, pid, &mut program, &mut plans.show_rpm)
            });
        });
        if let Some(v) = current {
            caption(ui, trf!("On device · {0}", notice(v.title())));
            if let Reading::Core { low, high, .. } = v {
                caption(ui, trf!("Available   {0}–{1} RPM", low, high));
            }
        } else if let Some(e) = errors.get(&port) {
            caption(ui, notice(e));
        }
        let mut saved_all = false;
        if pid == PWM {
            ui.horizontal_wrapped(|ui| {
                let linked_now =
                    ui.checkbox(&mut plans.linked, tr("Link ports")).changed() && plans.linked;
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
            plans.channels.insert(port, program.clone());
            if let Err(e) = plans.validate(pid) {
                caption(ui, notice(e.to_string()));
                return;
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
        let mut review = false;
        if let Some(old) =
            hardware::completed_edit(ui, channel_key.with("change"), before, plans.clone())
        {
            if !self.save_completed_preferences(p, form, std::slice::from_ref(&k)) {
                return;
            }
            // Changing units, names or curve points is local. Only a
            // completed single-channel preset or speed edit can reach the fan.
            review = !plans.linked
                && program.mode != Mode::Curve
                && current.is_some_and(|v| {
                    old.channels
                        .get(&port)
                        .map_or_else(|| v.initial(pid) != program, |prior| prior != &program)
                        && v.allows(program.mode)
                        && v.target(&program, None).is_ok_and(|next| {
                            (pid == PAD && program.mode == Mode::Off) || !v.same(next)
                        })
                });
        }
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
                caption(
                    ui,
                    trf!(
                        "Temperature   {0} °C",
                        format_args!("{:.1}", f32::from(t) / 10.)
                    ),
                );
            }
            for (&i, v) in &status.reported {
                caption(
                    ui,
                    format!("{} · {}", notice(vent::name(pid, i)), notice(v.title())),
                );
            }
            if command(ui, tr("Stop fan session")).clicked() && self.pending.is_none() {
                self.send(Job::Fans(Box::new(Request {
                    pid,
                    profile,
                    start: None,
                })));
            }
            return;
        }
        if !connected || live.is_empty() {
            if !errors.contains_key(&port) {
                caption(
                    ui,
                    tr("Connect the controller and read fan settings to use this profile."),
                );
            }
            return;
        }
        if !idle {
            caption(
                ui,
                tr("Waiting for the device before reviewing fan settings."),
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if current.is_some_and(|v| v.allows(program.mode)) {
                if direct {
                    if let Some(v) = current
                        && let Ok(target) = v.target(&program, None)
                        && !v.same(target)
                    {
                        review |= command(ui, trf!("Apply saved {0}", notice(target.title()))).clicked();
                    }
                } else {
                    review |= command(ui, tr("Review fan settings")).clicked();
                }
            } else if matches!(current, Some(Reading::PadUnknown(_))) {
                caption(ui, tr("Set a fixed speed or preset first. Curves need a verified fan setting to restore."));
            } else if current.is_some() {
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
                    self.send(job);
                } else {
                    self.confirmation = Some(job);
                }
            } else {
                self.info("Check the selected fan channels and read the controller again.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_pad_settings_never_sends_a_saved_speed_or_skips_curve_review() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &crate::catalog::PRODUCTS[&PAD];
        app.hardware.connected.push(PAD);
        app.hardware.selected = Some(PAD);
        let off = Reading::Pad {
            software: false,
            mode: 6,
            step: 0,
        };
        for (actual, mode, quick) in [
            (off, Mode::Fixed, true),
            (off, Mode::Curve, false),
            (Reading::PadUnknown([9, 9, 0]), Mode::Fixed, false),
        ] {
            app.hardware
                .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(actual)))]));
            let mut program = Program::default_for(PAD);
            program.mode = mode;
            let plans = Plans {
                channels: BTreeMap::from([(1, program)]),
                ..Default::default()
            };
            let mut form = Form {
                saved: Preferences::from([(vent::key(PAD), Preference::Fans(Box::new(plans)))]),
                ..Default::default()
            };
            let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(430.);
                app.fan_card(ui, p, &mut form);
            });
            let review = output.shapes.iter().any(|s| {
                matches!(&s.shape, Shape::Text(t) if t.galley.text()==tr("Review fan settings"))
            });
            assert_eq!(review, !quick, "{actual:?} {mode:?}");
            assert!(app.pending.is_none() && app.confirmation.is_none());
            assert!(form.draft.is_empty());
        }
    }
}

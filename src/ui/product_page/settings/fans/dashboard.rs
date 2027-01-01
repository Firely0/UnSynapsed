//! Cooling pad Performance card. The gauge always comes from readback.
//! The separate program editor never uses sensor readings to set a speed.
use super::*;
use crate::catalog::system::cooling::{TemperatureHistory, profile::Temperatures};
use crate::ui::cooler::{choose_unit, temperature};
mod details;
use std::time::Instant;

const ICE: Color32 = Color32::from_rgb(92, 202, 255);
const LINE: Color32 = Color32::from_gray(58);
const STEP: u16 = 50;
const HEIGHT: f32 = 120.;

fn panel(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(Color32::from_gray(25))
        .stroke(Stroke::new(1., LINE))
        .corner_radius(7)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(HEIGHT);
            f(ui);
        });
}

fn target(current: Option<Reading>) -> Option<u16> {
    match current {
        Some(
            Reading::PadTargets {
                software: [0..=2, step],
                ..
            }
            | Reading::Pad {
                mode: 0..=2, step, ..
            },
        ) if (10..=54).contains(&step) => Some(u16::from(step) * STEP),
        _ => None,
    }
}

/// A matching selector needs no separate "Apply saved" shortcut. This
/// says nothing about fan motion or which selector currently owns the pad.
pub(super) fn reported(current: Reading, target: Reading) -> bool {
    match (current, target) {
        (
            Reading::PadTargets { firmware, software },
            Reading::Pad {
                software: manual, ..
            },
        ) => {
            let [mode, step] = if manual { software } else { firmware };
            Reading::Pad {
                software: manual,
                mode,
                step,
            }
            .same(target)
        }
        _ => current.same(target),
    }
}

fn gauge(ui: &mut Ui, current: Option<Reading>) {
    let rpm = target(current);
    let dual = matches!(current, Some(Reading::PadTargets { .. }));
    let off = matches!(current, Some(Reading::Pad { mode: 6, .. }));
    let title = match (rpm, dual) {
        (Some(_), true) => tr("Software target"),
        (Some(_), false) => tr("Fan target"),
        (None, _) if off => tr("Off preset"),
        (None, _) => tr("Target unavailable"),
    };
    ui.horizontal_top(|ui| {
        let radius = (ui.available_width() * 0.2).clamp(40., 62.);
        let (rect, _) = ui.allocate_exact_size(vec2(radius * 2. + 4., HEIGHT), Sense::hover());
        let p = ui.painter();
        let center = rect.center() + vec2(0., 6.);
        for i in 0..=48 {
            let t = i as f32 / 48.;
            let dir = Vec2::angled((145. + 250. * t).to_radians());
            let color = if rpm
                .is_some_and(|value| t <= f32::from(value) / f32::from(vent::limits(PAD).1))
            {
                GREEN
            } else {
                LINE
            };
            p.line_segment(
                [center + dir * (radius - 9.), center + dir * radius],
                Stroke::new(2.5, color),
            );
        }
        p.text(
            center - vec2(0., 8.),
            Align2::CENTER_CENTER,
            rpm.map_or_else(|| "—".to_owned(), |n| n.to_string()),
            FontId::proportional(radius * 0.48),
            Color32::WHITE,
        );
        p.text(
            center + vec2(0., 15.),
            Align2::CENTER_CENTER,
            "RPM",
            FontId::proportional(12.),
            SOFT,
        );

        // Let egui wrap translated text outside the dial. The pad cannot
        // tell us which of two reported targets currently owns the fan.
        ui.vertical(|ui| {
            ui.add_space(6.);
            ui.label(RichText::new(title).strong().color(Color32::WHITE));
            caption(ui, tr("Target only · No tachometer"));
            if let Some(v) = current.filter(|_| !off) {
                ui.add_space(4.);
                match v {
                    Reading::PadTargets {
                        firmware: [mode, step],
                        ..
                    } => {
                        ui.label(tr("Firmware"));
                        caption(
                            ui,
                            notice(
                                Reading::Pad {
                                    software: false,
                                    mode,
                                    step,
                                }
                                .title(),
                            ),
                        );
                    }
                    Reading::Pad { mode: 0..=2, .. } if rpm.is_some() => {
                        ui.label(tr("On device"));
                        caption(ui, tr(v.initial(PAD).preset(PAD)));
                    }
                    _ => {
                        ui.label(notice(v.title()));
                    }
                }
            }
        });
    });
}

fn temperatures(ui: &mut Ui, history: &TemperatureHistory, fahrenheit: bool) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let p = ui.painter();
    let now = Instant::now();
    let latest = history.latest();
    let plot = Rect::from_min_max(rect.min + vec2(3., 34.), rect.max - vec2(34., 23.));
    for c in [0, 50, 100, 125] {
        let y = plot.bottom() - c as f32 / 125. * plot.height();
        p.hline(plot.x_range(), y, Stroke::new(1., LINE));
        p.text(
            pos2(plot.right() + 7., y),
            Align2::LEFT_CENTER,
            format!("{}°", if fahrenheit { c * 9 / 5 + 32 } else { c }),
            FontId::proportional(11.),
            SOFT,
        );
    }
    for (i, (name, color, value)) in [("CPU", GREEN, latest.cpu), ("GPU", ICE, latest.gpu)]
        .into_iter()
        .enumerate()
    {
        let at = rect.min + vec2(rect.width() * 0.5 * i as f32, 0.);
        let v = value.map_or_else(|| "—".into(), |n| temperature(n, fahrenheit));
        let size = (rect.width() / 16.).clamp(11., 17.);
        p.text(
            at,
            Align2::LEFT_TOP,
            format!("{name}  {v}"),
            FontId::proportional(size),
            color,
        );
        let mut prev: Option<(Pos2, f32)> = None;
        for (t, pair) in history.samples() {
            let age = now.saturating_duration_since(*t).as_secs_f32();
            let Some(n) = [pair.cpu, pair.gpu][i].filter(|_| age <= 120.) else {
                prev = None;
                continue;
            };
            let pt = pos2(
                plot.right() - plot.width() * age / 120.,
                plot.bottom() - plot.height() * f32::from(n) / 1250.,
            );
            if let Some((last, a)) = prev
                && a - age < 5.
            {
                p.line_segment([last, pt], Stroke::new(2., color));
            } else {
                p.circle_filled(pt, 2., color);
            }
            prev = Some((pt, age));
        }
        if let Some((pt, age)) = prev
            && age < 6.
        {
            p.circle_filled(pt, 3., color);
        }
    }
    p.text(
        rect.left_bottom(),
        Align2::LEFT_BOTTOM,
        tr("2 min ago"),
        FontId::proportional(11.),
        SOFT,
    );
    p.text(
        pos2(plot.right(), rect.bottom()),
        Align2::RIGHT_BOTTOM,
        tr("Now"),
        FontId::proportional(11.),
        SOFT,
    );
    // Leave prior points visible if a sensor stops responding.
    if history
        .samples()
        .iter()
        .all(|(_, v)| *v == Temperatures::default())
    {
        let status = if history.waiting_for_first_sample() {
            tr("Reading local sensors…")
        } else {
            tr("Unavailable")
        };
        let galley = p.layout(status.into(), FontId::proportional(13.), INK, plot.width());
        let bounds = Align2::CENTER_CENTER.anchor_size(plot.center(), galley.size());
        p.rect_filled(bounds.expand(3.), 4., PANEL);
        p.galley(bounds.min, galley, INK);
    }
    if cfg!(windows) && latest.cpu.is_none() {
        response.on_hover_text(tr("CPU temperature needs a running LibreHardwareMonitor with its WMI sensors enabled. GPU temperature uses Windows."));
    }
}

pub(super) fn system(ui: &mut Ui, pid: u16, samples: &TemperatureHistory) -> bool {
    let unit = ui
        .horizontal_wrapped(|ui| {
            heading(ui, tr("System temperatures"));
            choose_unit(ui)
        })
        .inner;
    panel(ui, |ui| temperatures(ui, samples, unit));
    details::show(ui, pid, samples, unit);
    ui.add_space(8.);
    unit
}

pub(super) fn overview(
    ui: &mut Ui,
    current: Option<Reading>,
    connected: bool,
    samples: Option<&TemperatureHistory>,
    refresh: bool,
    fahrenheit: &mut bool,
) -> bool {
    let mut read = false;
    ui.horizontal_wrapped(|ui| {
        heading(ui, tr("Fan control"));
        let (name, color) = if !connected {
            (tr("Offline"), SOFT)
        } else if current.is_some() {
            (tr("USB connected"), GREEN)
        } else {
            (tr("Waiting for pad"), SOFT)
        };
        ui.label(RichText::new(name).size(13.).color(color));
        if connected {
            read = ui
                .add_enabled(refresh, Button::new(tr("Refresh")))
                .clicked();
        }
        *fahrenheit = choose_unit(ui);
    });
    ui.add_space(6.);
    if let Some(samples) = samples
        && ui.available_width() >= 660.
    {
        ui.columns(2, |cols| {
            panel(&mut cols[0], |ui| gauge(ui, current));
            panel(&mut cols[1], |ui| temperatures(ui, samples, *fahrenheit));
        });
    } else {
        panel(ui, |ui| gauge(ui, current));
        if let Some(samples) = samples {
            ui.add_space(4.);
            panel(ui, |ui| temperatures(ui, samples, *fahrenheit));
        }
    }
    if let Some(samples) = samples {
        details::show(ui, PAD, samples, *fahrenheit);
    }
    ui.add_space(8.);
    read
}

fn choice(ui: &mut Ui, label: &str, selected: bool, width: f32, enabled: bool) -> bool {
    let (bg, fg, border) = if selected {
        (SELECTED, Color32::WHITE, GREEN)
    } else {
        (TILE, INK, LINE)
    };
    let response = ui.add_enabled(
        enabled,
        Button::new(RichText::new(label).color(fg).size(14.))
            .min_size(vec2(width, 34.))
            .fill(bg)
            .stroke(Stroke::new(1., border))
            .corner_radius(6)
            .wrap(),
    );
    uninterrupted_click(&response)
}

fn percent(value: u16) -> u16 {
    let max = u32::from(vent::limits(PAD).1);
    ((u32::from(value) * 100 + max / 2) / max) as u16
}

// The rail and +/- buttons always edit hardware RPM steps, even in
// percentage view. A passive draw or units change does not quantize a target.
fn speed_field(ui: &mut Ui, n: &mut u16, preset: usize, rpm: bool, width: f32) {
    let (lo, hi) = vent::limits(PAD);
    let mut value = *n;
    let field = numeric_drag(&mut value, lo..=hi, |field| {
        let field = field
            .speed(f64::from(STEP))
            .suffix(if rpm { " RPM" } else { "%" })
            .update_while_editing(false);
        if rpm {
            field
        } else {
            field
                .custom_formatter(|n, _| percent(n as u16).to_string())
                .custom_parser(move |s| {
                    let pct = s.trim().trim_end_matches('%').parse::<u16>().ok()?;
                    (percent(lo)..=100)
                        .contains(&pct)
                        .then(|| f64::from(pct) * f64::from(hi) / 100.)
                })
        }
    });
    // DragValue parses focused text on blur. A unit or preset switch
    // changes what that text means even when the raw speed is identical.
    let edit = ui.push_id((preset, rpm), |ui| ui.add_sized(vec2(width, 28.), field));
    if edit.inner.changed() {
        let steps = (u32::from(value.saturating_sub(lo)) + u32::from(STEP) / 2) / u32::from(STEP);
        *n = (u32::from(lo) + steps * u32::from(STEP)).min(u32::from(hi)) as u16;
    }
}

fn fixed_speed(ui: &mut Ui, program: &mut Program, rpm: &mut bool) {
    let index = usize::from(program.fixed);
    let n = &mut program.levels[index];
    let (lo, hi) = vent::limits(PAD);
    let default = Program::default_for(PAD).levels[index];
    if program.unset[index] {
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Missing fixed fan speed"));
            if uninterrupted_click(&command(ui, trf!("Use default · {0} RPM", default))) {
                *n = default;
                program.unset[index] = false;
            }
        });
        return;
    }
    ui.horizontal_wrapped(|ui| {
        units(ui, rpm);
        ui.label(RichText::new(trf!("{0} RPM · {1}%", *n, percent(*n))).strong());
        let reset = ui.add_enabled(
            *n != default,
            Button::new(tr("Reset speed")).small().frame(false),
        );
        if uninterrupted_click(&reset) {
            *n = default;
        }
    });
    let measure = |text: String| {
        ui.painter()
            .layout_no_wrap(text, TextStyle::Button.resolve(ui.style()), INK)
            .size()
            .x
            .ceil()
    };
    let gap = ui.spacing().item_spacing.x;
    let button_width = 32_f32
        .max(measure("−".into()).max(measure("+".into())) + 2. * ui.spacing().button_padding.x);
    let field_width = (measure(if *rpm {
        format!("{hi} RPM")
    } else {
        "100%".into()
    }) + 2. * ui.spacing().button_padding.x
        + 12.)
        .max(60.);
    let available = ui.available_width();
    let inline = available >= 2. * button_width + field_width + 3. * gap + 80.;
    ui.horizontal(|ui| {
        let button = |label| Button::new(label).min_size(vec2(button_width, 28.));
        let decrease = ui
            .add_enabled(*n > lo, button("−"))
            .on_hover_text(trf!("{0} RPM", STEP));
        if uninterrupted_click(&decrease) {
            *n = (*n).saturating_sub(STEP).max(lo);
        }
        let width = (available
            - 2. * button_width
            - 2. * gap
            - if inline { field_width + gap } else { 0. })
        .max(1.);
        let (r, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
        let mut fraction = f32::from((*n).saturating_sub(lo)) / f32::from(hi - lo);
        let steps = f32::from((hi - lo) / STEP);
        let enabled = ui.is_enabled();
        if rail(ui, r, "fixed-fan-speed", &mut fraction, steps, enabled) {
            *n = (lo + (fraction * steps).round() as u16 * STEP).min(hi);
        }
        let increase = ui
            .add_enabled(*n < hi, button("+"))
            .on_hover_text(trf!("{0} RPM", STEP));
        if uninterrupted_click(&increase) {
            *n = (*n).saturating_add(STEP).min(hi);
        }
        if inline {
            speed_field(ui, n, index, *rpm, field_width);
        }
    });
    if !inline {
        speed_field(ui, n, index, *rpm, field_width.min(available));
    }
}

/// Distinguish explicit preset/Off clicks from local curve deletions.
/// Slider gestures are completed by the parent.
pub(super) fn controls(
    ui: &mut Ui,
    program: &mut Program,
    rpm: &mut bool,
    current: Option<Reading>,
    fahrenheit: bool,
) -> Click {
    let locked = current.is_some_and(|v| !v.allows(Mode::Curve));
    let mut clicked = Click::None;
    let modes = vent::modes(PAD);
    let labels = modes
        .iter()
        .map(|mode| tr(mode.label(PAD)))
        .collect::<Vec<_>>();
    let selected = modes
        .iter()
        .position(|mode| *mode == program.mode)
        .unwrap_or(modes.len());
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |i| {
        modes[i] != Mode::Curve || !locked
    }) {
        program.mode = modes[i];
        if program.mode == Mode::Off {
            clicked = Click::Preset;
        }
    }
    ui.add_space(6.);
    if locked {
        let msg = if matches!(current, Some(Reading::PadTargets { .. })) {
            tr(
                "Smart Fan Curve needs one restorable target. This pad reports separate firmware and software targets.",
            )
        } else {
            tr("Read a verified fan setting to unlock Smart Fan Curve.")
        };
        caption(ui, msg);
        ui.add_space(4.);
    }
    match program.mode {
        Mode::Off => {
            ui.colored_label(Color32::from_rgb(255, 186, 108), tr("Turning off the fan stops airflow. Select a speed or use the pad button to restart it."));
        }
        Mode::Curve => {
            if !locked {
                clicked = curve(ui, PAD, program, rpm, Some(fahrenheit));
            }
        }
        Mode::Auto | Mode::Fixed => {
            let fixed = program.mode == Mode::Fixed;
            let selected = program.index_for(PAD) as usize;
            let names = program.options(PAD);
            ui.columns(3, |cols| {
                for (i, col) in cols.iter_mut().enumerate() {
                    let name = if fixed && program.unset[i] {
                        format!("{}\n—", tr(names[i]))
                    } else if fixed {
                        format!("{}\n{}", tr(names[i]), trf!("{0} RPM", program.levels[i]))
                    } else {
                        tr(names[i]).to_owned()
                    };
                    if choice(col, &name, i == selected, col.available_width(), true) {
                        clicked = Click::Preset;
                        if fixed {
                            program.fixed = i as u8
                        } else {
                            program.index = i as u8
                        }
                    }
                }
            });
            ui.add_space(6.);
            if fixed {
                fixed_speed(ui, program, rpm);
            } else {
                caption(
                    ui,
                    tr("The pad manages fan speed using the selected firmware preset."),
                );
            }
        }
    }
    ui.add_space(4.);
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pad_speed_number_requires_a_primary_drag() {
        for button in [
            PointerButton::Primary,
            PointerButton::Middle,
            PointerButton::Secondary,
        ] {
            let ctx = Context::default();
            let mut speed = 2200;
            let mut draw = |events| {
                crate::ui::test_input::frame(&ctx, 320., events, |ui| {
                    speed_field(ui, &mut speed, 1, true, 100.);
                });
            };
            draw(vec![]);
            for event in crate::ui::test_input::drag(pos2(28., 14.), pos2(43., 14.), button) {
                draw(vec![event]);
            }
            assert_eq!(
                speed != 2200,
                button == PointerButton::Primary,
                "{button:?} set {speed}"
            );
        }
    }

    #[test]
    fn fixed_fan_speed_layout_keeps_rpm_in_both_display_units() {
        let ctx = Context::default();
        for width in [230., 380., 760.] {
            for mut rpm in [false, true] {
                let mut program = Program::default_for(PAD);
                let before = program.clone();
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 420.))),
                        ..Default::default()
                    },
                    |ui| fixed_speed(ui, &mut program, &mut rpm),
                );
                assert_eq!(program, before);
            }
        }
    }

    #[test]
    fn dual_targets_remain_separate_and_render_without_writing() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let p = &crate::catalog::PRODUCTS[&PAD];
        app.hardware.connected.push(PAD);
        app.hardware.selected = Some(PAD);
        let reading = Reading::PadTargets {
            firmware: [0, 32],
            software: [1, 44],
        };
        app.hardware
            .received(PAD, Ok(vec![(Control::Vent(1), Ok(Value::Vent(reading)))]));
        for width in [430., 800., 1160.] {
            let mut form = Form::default();
            let out = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(width);
                app.fan_card(ui, p, &mut form);
            });
            let labels = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(t.galley.text()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                labels.contains("2200") && labels.contains("1600"),
                "{labels}"
            );
            assert!(labels.contains("Smart Fan Curve needs"), "{labels}");
            assert!(!labels.contains("Review fan settings"));
            assert!(form.draft.is_empty());
            assert!(app.pending.is_none() && app.confirmation.is_none());
        }
    }

    #[test]
    fn unknown_and_non_fixed_readings_never_display_a_numeric_target() {
        assert_eq!(target(None), None);
        assert_eq!(target(Some(Reading::PadUnknown([1, 1, 44]))), None);
        for (mode, step) in [(0, 9), (1, 55), (3, 44), (6, 44)] {
            assert_eq!(
                target(Some(Reading::Pad {
                    software: false,
                    mode,
                    step
                })),
                None
            );
        }
        for step in 10..=54 {
            let n = u16::from(step) * STEP;
            assert_eq!(
                target(Some(Reading::Pad {
                    software: true,
                    mode: 2,
                    step
                })),
                Some(n)
            );
            assert_eq!((f64::from(percent(n)) * 27. / 50.).round() as u16 * STEP, n);
        }
    }

    #[test]
    fn translated_dashboard_fits_narrow_and_wide_cards() {
        let ctx = Context::default();
        configure(&ctx);
        let original = Language::current();
        let history = TemperatureHistory::default();
        for &language in Language::ALL {
            language.activate();
            configure_fonts(&ctx);
            for &(width, scale) in &[
                (280., 1.),
                (280., 1.25),
                (280., 1.5),
                (280., 2.),
                (390., 1.),
                (660., 1.5),
                (1120., 1.),
            ] {
                let mut input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1600.))),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                for (mode, actual, show_rpm) in [
                    (
                        Mode::Fixed,
                        Reading::PadTargets {
                            firmware: [0, 32],
                            software: [1, 44],
                        },
                        true,
                    ),
                    (
                        Mode::Fixed,
                        Reading::Pad {
                            software: true,
                            mode: 2,
                            step: 54,
                        },
                        false,
                    ),
                    (
                        Mode::Curve,
                        Reading::Pad {
                            software: true,
                            mode: 1,
                            step: 44,
                        },
                        true,
                    ),
                    (
                        Mode::Auto,
                        Reading::Pad {
                            software: false,
                            mode: 4,
                            step: 0,
                        },
                        true,
                    ),
                    (
                        Mode::Off,
                        Reading::Pad {
                            software: false,
                            mode: 6,
                            step: 0,
                        },
                        true,
                    ),
                ] {
                    let current = Some(actual);
                    let mut program = actual.initial(PAD);
                    program.mode = mode;
                    let out = crate::ui::offscreen_frame(&ctx, input.clone(), |ui| {
                        ui.set_width(width);
                        let mut fahrenheit = mode == Mode::Curve;
                        overview(ui, current, true, Some(&history), true, &mut fahrenheit);
                        let mut rpm = show_rpm;
                        controls(ui, &mut program, &mut rpm, current, fahrenheit);
                        assert!(
                            ui.min_size().x <= width + 1.,
                            "{language:?} {mode:?} at {width} and {scale}x: {:?}",
                            ui.min_size()
                        );
                    });
                    if mode == Mode::Fixed {
                        let value = if show_rpm { "2200" } else { "100" };
                        assert!(
                            out.shapes.iter().any(|shape| matches!(&shape.shape,
                                Shape::Text(t) if t.galley.text() == value
                            )),
                            "{language:?} at {width} and {scale}x: missing speed input {value}"
                        );
                    }
                    for shape in &out.shapes {
                        if let Shape::Text(t) = &shape.shape {
                            assert!(
                                t.pos.x >= -2. && t.pos.x + t.galley.size().x <= width + 2.,
                                "{language:?} {mode:?} at {width} and {scale}x: {} starts at {:?}, size {:?}",
                                t.galley.text(),
                                t.pos,
                                t.galley.size()
                            );
                        }
                    }
                }
            }
        }
        original.activate();
    }
}

//! Temperature editor. Screen labels may change units, stored points do not.
use super::*;
use crate::catalog::system::cooling::profile::{Curve, Point, Sensor};
#[derive(Default, Clone)]
struct Graph {
    gpu: bool,
    selected: Option<usize>,
    point_press: Option<(u64, Point)>,
    rpm: bool,
    fahrenheit: bool,
}
fn temperature(c: u8, fahrenheit: bool) -> String {
    if fahrenheit {
        format!("{}°F", (u16::from(c) * 9 + 2) / 5 + 32)
    } else {
        format!("{c}°C")
    }
}
fn speed(rpm: u16, max: u16, absolute: bool) -> String {
    if absolute {
        format!("{rpm}")
    } else {
        format!("{}%", (f32::from(rpm) * 100. / f32::from(max)).round())
    }
}
pub(super) fn edit(
    ui: &mut Ui,
    pid: u16,
    code: u8,
    range: Option<Limits>,
    curve: &mut Curve,
) -> bool {
    let graph_id = ui.id().with((pid, code, "curve-view"));
    let mut state = ui
        .data(|d| d.get_temp::<Graph>(graph_id))
        .unwrap_or_default();
    // Reloading a plan can change the active sensor while this view stays open.
    if curve.source != Sensor::Both && state.gpu != (curve.source == Sensor::Gpu) {
        state.gpu = curve.source == Sensor::Gpu;
        state.selected = None;
    }
    let gpu = state.gpu;
    let mut i = usize::from(gpu);
    ui.horizontal_wrapped(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(148., 34.), Sense::hover());
        segments(ui, r, "sensor", &["CPU", "GPU"], &mut i);
        if ui.selectable_label(!state.rpm, "%").clicked() {
            state.rpm = false;
        }
        if ui.selectable_label(state.rpm, "RPM").clicked() {
            state.rpm = true;
        }
        state.fahrenheit = crate::ui::cooler::choose_unit(ui);
    });
    if (i == 1) != gpu {
        state.gpu = i == 1;
        state.selected = None;
        if curve.source != Sensor::Both {
            curve.source = if state.gpu { Sensor::Gpu } else { Sensor::Cpu };
        }
    }
    let mut both = curve.source == Sensor::Both;
    if check_option(ui, &mut both, tr("Use both temperatures")).changed() {
        curve.source = if both {
            Sensor::Both
        } else if state.gpu {
            Sensor::Gpu
        } else {
            Sensor::Cpu
        };
    }
    let points = if state.gpu {
        &mut curve.gpu
    } else {
        &mut curve.cpu
    };
    let offset = profile::offset(pid, code);
    let removed = ui
        .push_id((code, state.gpu), |ui| {
            chart(ui, &mut state, points, offset, range, None)
        })
        .inner;
    ui.horizontal_wrapped(|ui| {
        if small(ui, tr("Reset curve")).clicked()
            && let Some(base) = profile::factory(pid, code)
        {
            points.clone_from(if state.gpu { &base.gpu } else { &base.cpu });
            state.selected = None;
        }
        if points.len() > 2
            && let Some(idx) = state.selected
            && idx < points.len()
            && small(ui, tr("Delete point")).clicked()
        {
            points.remove(idx);
            state.selected = None;
        }
    });
    caption(
        ui,
        tr("Click to add a point. Drag to adjust it or right-click to remove it."),
    );
    caption(
        ui,
        trf!(
            "Using {0} temperature. Speeds stay within the controller’s live range.",
            tr(curve.source.name())
        ),
    );
    if let Some(bounds) = range {
        caption(
            ui,
            trf!(
                "Available   {0}–{1} RPM",
                u16::from(bounds.min) * 100,
                u16::from(bounds.max) * 100
            ),
        );
    }
    ui.data_mut(|d| d.insert_temp(graph_id, state));
    removed
}

// A right-click on a point completes a local edit without a primary
// release. Report only that action to the enclosing fan card.
fn chart(
    ui: &mut Ui,
    state: &mut Graph,
    points: &mut Vec<Point>,
    offset: u16,
    limit: Option<Limits>,
    accessory: Option<u16>,
) -> bool {
    let width = ui.available_width().max(180.);
    let (r, response) = ui.allocate_exact_size(
        vec2(width, (width * 0.67).clamp(205., 356.)),
        Sense::click_and_drag(),
    );
    let area = Rect::from_min_max(r.min + vec2(49., 20.), r.max - vec2(23., 33.));
    let axis = if accessory.is_some() {
        10..=110
    } else {
        profile::axis(state.gpu)
    };
    let cap = if accessory.is_some() { 16 } else { 20 };
    let pwm = accessory == Some(crate::catalog::vent::PWM);
    let min = *axis.start();
    let max = *axis.end();
    let (floor, top) = accessory.map_or_else(
        || {
            (
                100 + offset,
                limit
                    .map_or(5100, |v| u16::from(v.max) * 100)
                    .max(points.last().map_or(0, |p| p.cpu)),
            )
        },
        crate::catalog::vent::limits,
    );
    let position = |point: Point| {
        pos2(
            area.left() + area.width() * f32::from(point.c - min) / f32::from(max - min),
            area.bottom() - area.height() * f32::from(point.cpu) / f32::from(top),
        )
    };
    let painter = ui.painter();
    painter.rect_filled(area, 0., Color32::from_gray(20));
    if let Some(b) = limit {
        let y = |n| area.bottom() - area.height() * f32::from(n) * 100. / f32::from(top);
        for (a, b) in [(area.top(), y(b.max)), (y(b.min), area.bottom())] {
            painter.rect_filled(
                Rect::from_min_max(pos2(area.left(), a), pos2(area.right(), b)),
                0.,
                Color32::from_gray(33),
            );
        }
    }
    let grid = Stroke::new(1., Color32::from_gray(56));
    for i in 0..=4 {
        let y = area.bottom() - area.height() * i as f32 / 4.;
        painter.line_segment([pos2(area.left(), y), pos2(area.right(), y)], grid);
        let rpm = (u32::from(top) * i / 4) as u16;
        painter.text(
            pos2(area.left() - 8., y),
            Align2::RIGHT_CENTER,
            speed(rpm, top, state.rpm),
            FontId::proportional(12.),
            SOFT,
        );
    }
    let steps: u8 = if width >= 430. { 6 } else { 3 };
    for i in 0..=steps {
        let x = area.left() + area.width() * i as f32 / steps as f32;
        painter.line_segment([pos2(x, area.top()), pos2(x, area.bottom())], grid);
        painter.text(
            pos2(x, area.bottom() + 12.),
            Align2::CENTER_CENTER,
            temperature(
                min + ((u16::from(max - min) * u16::from(i) + u16::from(steps) / 2)
                    / u16::from(steps)) as u8,
                state.fahrenheit,
            ),
            FontId::proportional(12.),
            INK,
        );
    }
    let near = |points: &[Point], mouse: Pos2| {
        points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let d = position(*p).distance(mouse);
                (d <= 10.).then_some((i, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|x| x.0)
    };
    // A later hover in the release frame can already be on another point.
    let cursor = edit_position(&response);
    let hit = cursor.and_then(|pos| near(points, pos));
    // egui can still report a secondary click after Escape or a hidden
    // frame. Require the same point in this editor from press to release.
    let frame = ui.ctx().cumulative_frame_nr();
    let point = hit.map(|i| points[i]);
    let pressed = ui.is_enabled()
        && !ui.input(edit_cancelled)
        && (ui.input(|i| i.pointer.secondary_pressed() || i.pointer.primary_pressed())
            || state
                .point_press
                .is_some_and(|(last, p)| last + 1 >= frame && Some(p) == point));
    state.point_press = point
        .filter(|_| pressed && response.is_pointer_button_down_on())
        .map(|p| (frame, p));
    let primary = primary_pointer(&response);
    if primary && response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed())
    {
        state.selected = hit;
    }
    if primary && response.drag_started() {
        state.selected = ui
            .input(|i| i.pointer.press_origin())
            .and_then(|pos| near(points, pos));
    }
    let point = |mouse: Pos2, low: Option<Point>, high: Option<Point>| -> Option<Point> {
        let a = low.map_or(min, |p| p.c + 1);
        let b = high.map_or(max, |p| p.c - 1);
        if a > b {
            return None;
        }
        let x = (f32::from(min) + (mouse.x - area.left()) / area.width() * f32::from(max - min))
            .round() as u8;
        let step = if pwm { 1 } else { 50 };
        let n = f32::from(top / step);
        let y = (((area.bottom() - mouse.y) / area.height() * n)
            .round()
            .clamp(0., n)) as u16
            * step;
        let min_speed = low.map_or(floor, |p| p.cpu.max(p.gpu.saturating_add(offset)));
        let max_speed = high.map_or(top, |p| p.cpu.min(p.gpu.saturating_add(offset)));
        if min_speed > max_speed {
            return None;
        }
        let cpu = y.clamp(min_speed, max_speed);
        Some(Point {
            c: x.clamp(a, b),
            cpu,
            gpu: cpu.saturating_sub(offset),
        })
    };
    let mut removed = false;
    if pressed
        && response.secondary_clicked()
        && let Some(i) = hit
        && points.len() > 2
    {
        points.remove(i);
        state.selected = None;
        // A long touch still waits for its primary release.
        removed = !response.long_touched();
    } else if primary && let Some(pos) = cursor {
        if response.clicked() && area.expand(4.).contains(pos) {
            if hit.is_some() {
                state.selected = hit
            } else if points.len() < cap {
                let idx = points.partition_point(|p| position(*p).x < pos.x);
                if let Some(p) = point(
                    pos,
                    idx.checked_sub(1).map(|i| points[i]),
                    points.get(idx).copied(),
                ) {
                    points.insert(idx, p);
                    state.selected = Some(idx);
                }
            }
        } else if (response.dragged() || response.drag_stopped())
            && let Some(idx) = state.selected.filter(|&i| i < points.len())
            && let Some(p) = point(
                pos,
                idx.checked_sub(1).map(|i| points[i]),
                points.get(idx + 1).copied(),
            )
        {
            points[idx] = p;
        }
    }
    let hover = response.hover_pos().and_then(|pos| near(points, pos));
    if response.dragged() || hover.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let mut line = vec![position(Point {
        c: min,
        cpu: if accessory.is_some() {
            points[0].cpu
        } else {
            limit
                .map_or(0, |v| u16::from(v.min) * 100)
                .min(points[0].cpu)
        },
        gpu: 0,
    })];
    for p in points.iter().copied().map(position) {
        if pwm {
            line.push(pos2(line.last().unwrap().x, p.y));
        }
        line.push(p);
    }
    if pwm {
        line.push(pos2(line.last().unwrap().x, area.top()));
    }
    line.push(pos2(area.right(), line.last().unwrap().y));
    painter.add(Shape::line(line, Stroke::new(2., GREEN)));
    for (i, p) in points.iter().enumerate() {
        let selected = state.selected == Some(i);
        painter.circle_filled(
            position(*p),
            if selected { 6. } else { 4.5 },
            if selected { Color32::WHITE } else { GREEN },
        );
    }
    if let Some(p) = hover.or(state.selected).and_then(|i| points.get(i)) {
        if accessory.is_some() {
            ui.label(format!(
                "{}    {}",
                temperature(p.c, state.fahrenheit),
                if pwm {
                    format!("{}%", p.cpu)
                } else {
                    format!("{} RPM", p.cpu)
                }
            ));
        } else {
            ui.label(trf!(
                "{0}    CPU  {1} RPM    GPU  {2} RPM",
                temperature(p.c, state.fahrenheit),
                p.cpu,
                p.gpu
            ));
        }
    } else {
        caption(ui, trf!("{0} / {1} points", points.len(), cap));
    }
    removed
}

pub(in crate::ui::product_page::settings) fn external(
    ui: &mut Ui,
    pid: u16,
    p: &mut crate::catalog::vent::Program,
    rpm: bool,
    fahrenheit: Option<bool>,
) -> bool {
    use crate::catalog::vent;
    let id = ui.id().with(("graph", p.index_for(pid), p.source.name()));
    let mut state = ui.data(|d| d.get_temp::<Graph>(id)).unwrap_or_default();
    state.rpm = rpm && pid != vent::PWM;
    let mut points: Vec<Point> = p
        .points(pid)
        .iter()
        .map(|&(c, n)| Point { c, cpu: n, gpu: n })
        .collect();
    let before = points.clone();
    ui.horizontal_wrapped(|ui| {
        state.fahrenheit = fahrenheit.unwrap_or_else(|| crate::ui::cooler::choose_unit(ui));
        if small(ui, tr("Reset curve")).clicked() {
            points = vent::factory(pid, p.source, p.index_for(pid))
                .iter()
                .map(|&(c, n)| Point { c, cpu: n, gpu: n })
                .collect();
            state.selected = None;
        }
        if let Some(i) = state.selected.filter(|&i| i < points.len())
            && points.len() > 2
            && small(ui, tr("Delete point")).clicked()
        {
            points.remove(i);
            state.selected = None;
        }
    });
    let removed = chart(ui, &mut state, &mut points, 0, None, Some(pid));
    if before != points {
        p.replace(pid, points.into_iter().map(|p| (p.c, p.cpu)).collect());
    }
    caption(
        ui,
        tr("Click to add a point. Drag to adjust it or right-click to remove it."),
    );
    ui.data_mut(|d| d.insert_temp(id, state));
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::vent;

    fn first_two(frame: &FullOutput) -> (Pos2, Pos2) {
        let mut handles = frame.shapes.iter().filter_map(|shape| match &shape.shape {
            Shape::Circle(c) if c.radius == 4.5 && c.fill == GREEN => Some(c.center),
            _ => None,
        });
        (handles.next().unwrap(), handles.next().unwrap())
    }

    fn check_point_removal(pid: u16, key: String, initial: Preference, expected: Preference) {
        for finish in [TouchPhase::Cancel, TouchPhase::End] {
            check_removal(pid, &key, &initial, &expected, finish);
        }
    }

    fn check_removal(
        pid: u16,
        key: &str,
        initial: &Preference,
        expected: &Preference,
        finish: TouchPhase,
    ) {
        use crate::ui::test_input::{button, frame, handle, touch};
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let p = &crate::catalog::PRODUCTS[&pid];
            let group = Group {
                name: "Fan Control",
                hardware: None,
                fields: Vec::new(),
                model_fields: Vec::new(),
            };
            let mut form = Form::default();
            form.saved.insert(key.to_owned(), initial.clone());
            let mut draw = |app: &mut App, events| {
                frame(&ctx, 540., events, |ui| {
                    ui.push_id(app.card_scope(p), |ui| {
                        if profile::graph(pid) {
                            app.cooling_card(ui, p, &group, &mut form);
                        } else {
                            app.fan_card(ui, p, &mut form);
                        }
                    });
                })
            };
            let (from, second) = first_two(&draw(&mut app, vec![]));
            let press = || {
                vec![
                    Event::PointerMoved(from),
                    button(from, PointerButton::Secondary, true),
                ]
            };
            let release = || vec![button(from, PointerButton::Secondary, false)];
            draw(&mut app, press());
            let mut other = app.library.clone();
            other
                .products
                .entry(p.model)
                .or_default()
                .copy_active("Other".into(), false);
            app.commit_library(other.clone()).unwrap();
            let revision = app.saves.revision();
            draw(&mut app, release());
            for interruption in [
                crate::ui::test_input::key(Key::Escape),
                Event::WindowFocused(false),
            ] {
                assert_eq!(handle(&draw(&mut app, vec![]), 4.5), from);
                draw(&mut app, press());
                draw(&mut app, vec![interruption]);
                draw(&mut app, release());
            }
            assert_eq!(handle(&draw(&mut app, vec![]), 4.5), from);
            // Releasing over a different point is not a deletion, even
            // when the next hover moves straight back to the original.
            draw(&mut app, press());
            draw(
                &mut app,
                vec![
                    button(second, PointerButton::Secondary, false),
                    Event::PointerMoved(from),
                ],
            );
            assert_eq!(app.library, other);
            // A long touch previews the same removal until release.
            let timeout = ctx
                .options_mut(|o| std::mem::replace(&mut o.input_options.max_click_duration, 0.01));
            draw(
                &mut app,
                vec![
                    touch(TouchPhase::Start, from),
                    Event::PointerMoved(from),
                    button(from, PointerButton::Primary, true),
                ],
            );
            assert_ne!(handle(&draw(&mut app, vec![]), 4.5), from);
            assert_eq!(app.saves.revision(), revision);
            draw(
                &mut app,
                vec![
                    touch(finish, from),
                    button(from, PointerButton::Primary, false),
                    Event::PointerMoved(second),
                ],
            );
            ctx.options_mut(|o| o.input_options.max_click_duration = timeout);
            if finish == TouchPhase::Cancel {
                assert_eq!(handle(&draw(&mut app, vec![]), 4.5), from);
                draw(&mut app, press());
                let mut end = release();
                end.push(Event::PointerMoved(second));
                draw(&mut app, end);
            }
            let next = draw(&mut app, vec![]);
            assert_ne!(handle(&next, 4.5), from, "deleted point came back");
            assert_eq!(&form.saved[key], expected);
            let book = &app.library.products[&p.model];
            assert_eq!(&book.preferences[&book.selected][key], expected);
            assert_eq!(app.saves.revision(), revision + 1);
            assert!(form.draft.is_empty() && app.confirmation.is_none());
            assert!(script.next_request().is_none());
        });
    }

    fn blade_setting(curve: Curve) -> Preference {
        let mut plan = Plan::default();
        let tune = plan.plugged.settings.entry(0).or_default();
        tune.control = Fan::Curve;
        tune.curve = Some(curve);
        Preference::Cooling(Box::new(plan))
    }

    #[test]
    fn right_click_saves_only_the_edited_blade_curve() {
        let pid = 0x02c5;
        let mut curve = profile::factory(pid, 0).unwrap().clone();
        let initial = blade_setting(curve.clone());
        curve.cpu.remove(0);
        check_point_removal(pid, profile::key(), initial, blade_setting(curve));
    }

    #[test]
    fn right_click_saves_only_the_edited_accessory_curve() {
        for pid in [vent::CORE, vent::PAD, vent::PWM] {
            let mut plans = vent::Plans {
                selected: (pid == vent::PWM).then_some(1),
                ..Default::default()
            };
            let mut program = vent::Program::default_for(pid);
            program.mode = vent::Mode::Curve;
            plans.channels.insert(1, program.clone());
            let initial = Preference::Fans(Box::new(plans.clone()));
            program.replace(pid, program.points(pid)[1..].to_vec());
            plans.channels.insert(1, program);
            check_point_removal(
                pid,
                vent::key(pid),
                initial,
                Preference::Fans(Box::new(plans)),
            );
        }
    }

    #[test]
    fn reloading_a_curve_selects_its_active_sensor() {
        let ctx = Context::default();
        let pid = 0x2c5;
        let mut curve = profile::factory(pid, 0).unwrap().clone();
        for source in [Sensor::Cpu, Sensor::Gpu, Sensor::Both, Sensor::Cpu] {
            curve.source = source;
            let before = curve.clone();
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(540.);
                edit(ui, pid, 0, None, &mut curve);
            });
            let axis = if source == Sensor::Cpu {
                "100°C"
            } else {
                "30°C"
            };
            assert!(
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == axis)),
                "{source:?}"
            );
            assert_eq!(curve, before);
        }
    }

    #[test]
    fn a_fan_drag_saves_the_last_position_only_on_a_clean_release() {
        use crate::ui::test_input::{button, frame, handle, key};
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let pid = 0x02c5;
            let p = &crate::catalog::PRODUCTS[&pid];
            let group = Group {
                name: "Fan Control",
                hardware: None,
                fields: Vec::new(),
                model_fields: Vec::new(),
            };
            let mut curve = profile::factory(pid, 0).unwrap().clone();
            let mut form = Form::default();
            form.saved
                .insert(profile::key(), blade_setting(curve.clone()));
            let mut draw = |app: &mut App, events| {
                frame(&ctx, 540., events, |ui| {
                    app.cooling_card(ui, p, &group, &mut form)
                })
            };
            let from = handle(&draw(&mut app, vec![]), 4.5);
            let middle = from - vec2(19., 0.);
            let end = from - vec2(190., 0.);
            let revision = app.saves.revision();
            for cancel in [true, false] {
                draw(
                    &mut app,
                    vec![
                        Event::PointerMoved(from),
                        button(from, PointerButton::Primary, true),
                    ],
                );
                draw(&mut app, vec![Event::PointerMoved(middle)]);
                if cancel {
                    draw(&mut app, vec![key(Key::Escape)]);
                }
                assert_eq!(app.saves.revision(), revision);
                draw(
                    &mut app,
                    vec![
                        Event::PointerMoved(end),
                        button(end, PointerButton::Primary, false),
                        Event::PointerMoved(middle),
                    ],
                );
                draw(&mut app, vec![]);
                assert_eq!(app.saves.revision(), revision + u64::from(!cancel));
            }
            curve.cpu[0].c = *profile::axis(false).start();
            let expected = blade_setting(curve);
            assert_eq!(form.saved[&profile::key()], expected);
            let book = &app.library.products[&p.model];
            assert_eq!(book.preferences[&book.selected][&profile::key()], expected);
            assert!(form.draft.is_empty() && app.confirmation.is_none());
            assert!(script.next_request().is_none());
        });
    }

    #[test]
    fn fan_curve_clicks_and_drags_use_the_release_before_the_next_hover() {
        use crate::ui::test_input::{button, frame};
        for pid in [0x02c5, vent::PAD, vent::PWM, vent::CORE] {
            let ctx = Context::default();
            let mut state = Graph::default();
            let accessory = (!profile::graph(pid)).then_some(pid);
            let mut points = if let Some(pid) = accessory {
                let mut program = vent::Program::default_for(pid);
                program.mode = vent::Mode::Curve;
                program
                    .points(pid)
                    .iter()
                    .map(|&(c, n)| Point { c, cpu: n, gpu: n })
                    .collect()
            } else {
                profile::factory(pid, 0).unwrap().cpu.clone()
            };
            let before = points.clone();
            let draw = |state: &mut Graph, points: &mut Vec<Point>, events| {
                frame(&ctx, 540., events, |ui| {
                    chart(ui, state, points, profile::offset(pid, 0), None, accessory);
                })
            };
            let (from, second) = first_two(&draw(&mut state, &mut points, vec![]));
            let press = |at| {
                vec![
                    Event::PointerMoved(at),
                    button(at, PointerButton::Primary, true),
                ]
            };
            let release = |at, hover| {
                vec![
                    button(at, PointerButton::Primary, false),
                    Event::PointerMoved(hover),
                ]
            };
            draw(&mut state, &mut points, press(from));
            draw(&mut state, &mut points, release(from, second));
            assert_eq!(state.selected, Some(0), "selection on {pid:04x}");
            assert_eq!(points, before);
            draw(&mut state, &mut points, press(from));
            draw(
                &mut state,
                &mut points,
                vec![Event::PointerMoved(from.lerp(second, 0.5))],
            );
            draw(&mut state, &mut points, release(second, from));
            assert_eq!(points[0].c, before[1].c - 1, "drag on {pid:04x}");
            assert_eq!(&points[1..], &before[1..]);
            draw(&mut state, &mut points, press(from));
            draw(&mut state, &mut points, release(from, second));
            assert_eq!(points.len(), before.len() + 1, "insert on {pid:04x}");
            assert_eq!(points[0].c, before[0].c);
        }
    }

    #[test]
    fn fan_curves_move_on_primary_drag_and_delete_on_secondary_click() {
        use crate::ui::test_input;
        for button in [PointerButton::Secondary, PointerButton::Primary] {
            let ctx = Context::default();
            let mut points = profile::factory(0x2c5, 0).unwrap().cpu.clone();
            let mut state = Graph::default();
            let mut draw = |points: &mut Vec<Point>, events| {
                test_input::frame(&ctx, 540., events, |ui| {
                    chart(ui, &mut state, points, 200, None, None);
                })
            };
            let from = test_input::handle(&draw(&mut points, vec![]), 4.5);
            let before = points.clone();
            draw(
                &mut points,
                vec![
                    Event::PointerMoved(from),
                    test_input::button(from, PointerButton::Primary, true),
                ],
            );
            draw(
                &mut points,
                vec![test_input::button(from, PointerButton::Secondary, true)],
            );
            draw(
                &mut points,
                vec![
                    test_input::button(from, PointerButton::Secondary, false),
                    test_input::button(from, PointerButton::Primary, false),
                ],
            );
            assert_eq!(points, before);
            let [hover, press, moved, _] =
                test_input::drag(from, from - vec2(12., 0.), PointerButton::Primary);
            draw(&mut points, vec![hover, press]);
            draw(&mut points, vec![moved]);
            let held = points.clone();
            let end = from - vec2(25., 0.);
            for event in [
                test_input::button(from, PointerButton::Middle, true),
                Event::PointerMoved(end),
                test_input::button(end, PointerButton::Primary, false),
                test_input::button(end, PointerButton::Middle, false),
            ] {
                draw(&mut points, vec![event]);
                assert_eq!(points, held);
            }
            points.clone_from(&before);
            for event in test_input::drag(from, from - vec2(25., 0.), button) {
                draw(&mut points, vec![event]);
            }
            assert_eq!(points != before, button == PointerButton::Primary);
            if button == PointerButton::Secondary {
                let press = test_input::button(from, button, true);
                draw(&mut points, vec![Event::PointerMoved(from), press]);
                draw(&mut points, vec![test_input::button(from, button, false)]);
                assert_eq!(points, before[1..]);
            }
        }
    }
}

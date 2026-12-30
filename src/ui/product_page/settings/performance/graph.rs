//! Temperature editor. Screen labels may change units, stored points do not.
use super::*;
use crate::catalog::system::cooling::profile::{Curve, Point, Sensor};
#[derive(Default, Clone)]
struct Graph {
    gpu: bool,
    selected: Option<usize>,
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
pub(super) fn edit(ui: &mut Ui, pid: u16, code: u8, range: Option<Limits>, curve: &mut Curve) {
    let graph_id = ui.id().with((pid, code, "curve-view"));
    let mut state = ui
        .data(|d| d.get_temp::<Graph>(graph_id))
        .unwrap_or_else(|| Graph {
            gpu: curve.source == Sensor::Gpu,
            ..Default::default()
        });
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
        if ui.selectable_label(!state.fahrenheit, "°C").clicked() {
            state.fahrenheit = false;
        }
        if ui.selectable_label(state.fahrenheit, "°F").clicked() {
            state.fahrenheit = true;
        }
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
    ui.push_id((code, state.gpu), |ui| {
        chart(ui, &mut state, points, offset, range, None)
    });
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
}

fn chart(
    ui: &mut Ui,
    state: &mut Graph,
    points: &mut Vec<Point>,
    offset: u16,
    limit: Option<Limits>,
    accessory: Option<u16>,
) {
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
    let near = |mouse: Pos2| {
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
    let hover = response.hover_pos().and_then(&near);
    if response.is_pointer_button_down_on()
        && !response.dragged()
        && let Some(pos) = response.interact_pointer_pos()
    {
        state.selected = near(pos);
    }
    if response.drag_started() {
        state.selected = ui.input(|i| i.pointer.press_origin()).and_then(&near);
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
    if response.secondary_clicked()
        && let Some(i) = hover
        && points.len() > 2
    {
        points.remove(i);
        state.selected = None;
    } else if let Some(pos) = response.interact_pointer_pos() {
        if response.clicked() && area.expand(4.).contains(pos) {
            if hover.is_some() {
                state.selected = hover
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
        } else if response.dragged()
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
}

pub(in crate::ui::product_page::settings) fn external(
    ui: &mut Ui,
    pid: u16,
    p: &mut crate::catalog::vent::Program,
    rpm: bool,
    fahrenheit: Option<bool>,
) {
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
        if let Some(unit) = fahrenheit {
            // The cooling pad shares one display unit with the history chart.
            state.fahrenheit = unit;
        } else {
            let mut selected = usize::from(state.fahrenheit);
            let (r, _) = ui.allocate_exact_size(vec2(120., 36.), Sense::hover());
            segments(ui, r, "temperature-units", &["°C", "°F"], &mut selected);
            state.fahrenheit = selected == 1;
        }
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
    chart(ui, &mut state, &mut points, 0, None, Some(pid));
    if before != points {
        p.replace(pid, points.into_iter().map(|p| (p.c, p.cpu)).collect());
    }
    caption(
        ui,
        tr("Click to add a point. Drag to adjust it or right-click to remove it."),
    );
    ui.data_mut(|d| d.insert_temp(id, state));
}

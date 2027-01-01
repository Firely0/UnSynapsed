//! Fan and pump points are pinned to the controller's temperature bins.
use super::*;
use crate::catalog::hanbo::{Mode, Part, Setting};

// One display-only choice for all cooling pages in this window. Keep
// physical limits, persisted curves and controller packets in Celsius.
fn unit_id() -> Id {
    Id::new("cooling-temperature-units")
}

pub(super) fn fahrenheit(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp(unit_id())).unwrap_or_default()
}

pub(super) fn choose_unit(ui: &mut Ui) -> bool {
    let mut selected = usize::from(fahrenheit(ui));
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(120.), 36.), Sense::hover());
    segments(ui, r, "temperature-units", &["°C", "°F"], &mut selected);
    let unit = selected == 1;
    ui.data_mut(|d| d.insert_temp(unit_id(), unit));
    unit
}

pub(super) fn temperature(n: u16, fahrenheit: bool) -> String {
    if fahrenheit {
        format!("{:.1} °F", f32::from(n) * 0.18 + 32.)
    } else {
        format!("{:.1} °C", f32::from(n) / 10.)
    }
}

pub(super) fn levels(ui: &mut Ui, x: &mut u8, y: &mut u8) {
    let key = ui.id().with("unified-levels");
    let mut linked = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(true) && x == y;
    if field_switch(ui, &mut linked, tr("Global Brightness")).changed() && linked {
        *y = *x;
    }
    ui.data_mut(|d| d.insert_temp(key, linked));
    let mut shared = *x;
    for (i, (n, title)) in [(x, tr("Pump Cap")), (y, tr("Fans"))]
        .into_iter()
        .enumerate()
    {
        if i == 1 && linked {
            *n = shared;
            break;
        }
        ui.push_id(i, |ui| {
            let memory = ui.id().with("before-off");
            let mut on = *n > 0;
            if field_switch(ui, &mut on, if linked { tr("Enabled") } else { title }).changed() {
                *n = if on {
                    ui.data(|d| d.get_temp::<u8>(memory)).unwrap_or(100)
                } else {
                    0
                };
            }
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
            slider(ui, r.min, r.width(), "level", n, 0..=100, true);
            if *n != 0 {
                ui.data_mut(|d| d.insert_temp(memory, *n));
            }
            if linked {
                shared = *n;
            }
        });
    }
}

pub(super) fn modes(ui: &mut Ui, part: Part, v: &mut Setting) {
    let memory = ui.id().with("curve");
    if v.mode == Mode::Advanced {
        ui.data_mut(|d| d.insert_temp(memory, *v));
    }
    let labels = Mode::ALL.map(|mode| tr(mode.label()));
    let selected = Mode::ALL
        .iter()
        .position(|mode| *mode == v.mode)
        .unwrap_or(labels.len());
    if let Some(i) = enabled_option_strip_click(ui, &labels, selected, |_| true) {
        let mode = Mode::ALL[i];
        *v = if mode == Mode::Advanced {
            ui.data(|d| d.get_temp::<Setting>(memory))
                .unwrap_or_else(|| Setting::new(part, mode))
        } else {
            Setting::new(part, mode)
        };
    }
    if v.mode != Mode::Advanced {
        return;
    }
    caption(
        ui,
        if part == Part::Pump {
            tr("Coolant temperature")
        } else {
            tr("CPU temperature · requires UnSynapsed")
        },
    );
    let fahrenheit = fahrenheit(ui);
    let count = part.count();
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 215.), Sense::click_and_drag());
    let area = Rect::from_min_max(r.min + vec2(38., 20.), r.max - vec2(18., 34.));
    let point = |i: usize, n: u8| {
        pos2(
            area.left() + area.width() * i as f32 / (count - 1) as f32,
            area.bottom() - area.height() * f32::from(n) / 100.,
        )
    };
    let pos = edit_position(&response).or_else(|| response.hover_pos());
    let nearest = |p: Pos2| {
        if !area.expand(6.).contains(p) {
            return None;
        }
        let point = (((p.x - area.left()) / area.width()) * (count - 1) as f32).round() as usize;
        (point < count).then_some(point)
    };
    let key = response.id.with("point");
    let primary = primary_pointer(&response);
    let dragging = primary && (response.dragged() || response.drag_stopped());
    if primary && let Some(origin) = edit_press(&response) {
        ui.data_mut(|d| d.insert_temp(key, nearest(origin)));
    }
    let highlight = if dragging {
        ui.data(|d| d.get_temp::<Option<usize>>(key))
            .flatten()
            .or_else(|| pos.and_then(nearest))
    } else {
        pos.and_then(nearest)
    };
    if (dragging || primary && response.clicked())
        && let Some(i) = highlight.filter(|&i| i < count - 1)
        && let Some(p) = pos
    {
        let value = ((area.bottom() - p.y) * 100. / area.height()).round() as u8;
        let lo = if i == 0 { 20 } else { v.curve[i - 1] };
        v.curve[i] = value.clamp(lo, v.curve[i + 1]);
    }
    let draw = ui.painter();
    draw.rect_filled(area, 0., Color32::from_gray(22));
    for n in [0, 25, 50, 75, 100] {
        let a = point(0, n);
        draw.line_segment(
            [a, point(count - 1, n)],
            Stroke::new(1., Color32::from_gray(51)),
        );
        draw.text(
            a - vec2(5., 0.),
            Align2::RIGHT_CENTER,
            format!("{n}%"),
            FontId::proportional(12.),
            SOFT,
        );
    }
    let line = (0..count).map(|i| point(i, v.curve[i])).collect::<Vec<_>>();
    draw.add(Shape::line(line.clone(), Stroke::new(2., GREEN)));
    for (i, pt) in line.iter().enumerate() {
        draw.circle_filled(
            *pt,
            5.,
            if highlight == Some(i) {
                Color32::WHITE
            } else {
                GREEN
            },
        );
        draw.text(
            point(i, 0) + vec2(0., 13.),
            Align2::CENTER_CENTER,
            format!("{}°", if fahrenheit { 68 + i * 18 } else { 20 + i * 10 }),
            FontId::proportional(12.),
            INK,
        );
        if highlight == Some(i) {
            draw.text(
                *pt - vec2(0., 7.),
                Align2::CENTER_BOTTOM,
                format!("{}%", v.curve[i]),
                FontId::proportional(12.),
                INK,
            );
        }
    }
    if small(ui, tr("Reset curve")).clicked() {
        *v = Setting::new(part, Mode::Advanced)
    }
    caption(
        ui,
        tr("Drag a point vertically to adjust speed. The last point stays at 100%."),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooling_curves_only_accept_primary_drag() {
        for part in [Part::Fan, Part::Pump] {
            let mut original = Setting::new(part, Mode::Advanced);
            original.curve[0] = 30;
            original.curve[1] = 55;
            crate::ui::test_input::assert_primary_drag(
                original,
                5.,
                vec2(0., -22.),
                |ui, setting| modes(ui, part, setting),
            );
        }
    }
}

use super::*;
use crate::catalog::advanced::{Curve, Dynamic, MODES, Points};

pub(super) fn sensitivity(
    ui: &mut Ui,
    pid: u16,
    max: u16,
    value: &mut Value,
    options: &mut StageOptions,
    header: Option<CardHeaderSwitch>,
) {
    let prior = *value;
    sensitivity::catalog(ui, pid, max, value, options, header);
    // The editor only draws active rows. An untouched hidden row
    // in a hardware report must not trigger a stage-table write.
    if let (
        Value::Stages {
            active: a,
            count: n,
            dpi: x,
        },
        Value::Stages {
            active: b,
            count: m,
            dpi: y,
        },
    ) = (prior, *value)
        && (a, n) == (b, m)
        && x.get(..n as usize) == y.get(..m as usize)
    {
        *value = prior;
    }
}

pub(super) fn surface_tracking(ui: &mut Ui, pid: u16, level: &mut Option<u8>) {
    let mut manual = level.is_some();
    let id = ui.id().with(("lift-off", pid));
    preset_choices(ui, &mut manual, &[false, true], |manual| {
        tr(if manual {
            "Manual Calibration"
        } else {
            "Automatic"
        })
        .into()
    });
    match (manual, *level) {
        (true, None) => *level = Some(ui.data(|d| d.get_temp::<u8>(id)).unwrap_or(3)),
        (false, Some(n)) => {
            ui.data_mut(|d| d.insert_temp(id, n));
            *level = None;
        }
        _ => {}
    }
    if let Some(n) = level {
        ui.label(tr("Lift-off range"));
        card_slider(ui, "lift-off-range", n, 1..=10, true);
    }
}

pub(super) fn rotation(
    ui: &mut Ui,
    on: &mut bool,
    degrees: &mut i8,
    header: Option<CardHeaderSwitch>,
) {
    if let Some(header) = header {
        header.show(ui, on, tr("Enable rotation"));
    } else {
        field_switch(ui, on, tr("Enable rotation"));
    }
    rotation_body(ui, *on, degrees);
}

// The catalog-only form uses the same visual editor without granting a
// hardware route. Display the saved angle even when rotation is disabled.
pub(in crate::ui) fn rotation_body(ui: &mut Ui, on: bool, degrees: &mut i8) {
    ui.add_enabled_ui(on, |ui| {
        amount(ui, "rotation-degrees", degrees, -44..=44, 1, "°", true);
        if small(ui, tr("Reset")).clicked() {
            *degrees = 0;
        }
    });
    let width = ui.available_width();
    if width < 100. {
        return;
    }
    // Scale the dial with the card, but cap the height on wide pages.
    let radius = (width * 0.5 - 36.).clamp(20., 144.);
    let (r, _) = ui.allocate_exact_size(vec2(width, radius + 48.), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(r, 5., BG);
    painter.rect_stroke(r, 5., Stroke::new(1., EDGE), StrokeKind::Inside);
    let origin = r.center_bottom() - vec2(0., 22.);
    let dir = |d: f32| Vec2::angled((d - 90.).to_radians());
    let arc = (-44..=44)
        .map(|d| origin + dir(d as f32) * radius)
        .collect();
    painter.add(Shape::line(arc, Stroke::new(1., EDGE)));
    for d in (-40..=40).step_by(5) {
        let v = dir(d as f32);
        painter.line_segment(
            [
                origin + v * (radius - if d % 10 == 0 { 10. } else { 5. }),
                origin + v * radius,
            ],
            Stroke::new(1., SOFT),
        );
    }
    painter.line_segment([origin, origin + dir(0.) * radius], Stroke::new(1., SOFT));
    let color = if on && ui.is_enabled() { GREEN } else { SOFT };
    painter.arrow(
        origin,
        dir(f32::from(*degrees)) * (radius - 12.),
        Stroke::new(2., color),
    );
    painter.circle_filled(origin, 4., color);
    for (d, label) in [(-44., "−44°"), (0., "0°"), (44., "+44°")] {
        painter.text(
            origin + dir(d) * (radius + 12.),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.),
            SOFT,
        );
    }
    painter.text(
        origin + vec2(0., 11.),
        Align2::CENTER_CENTER,
        format!("{:+}°", *degrees),
        FontId::proportional(13.),
        color,
    );
}

#[derive(Clone, Copy)]
struct Scale {
    x: i32,
    y: i32,
}
impl Default for Scale {
    fn default() -> Self {
        Self { x: 3, y: 1 }
    }
}
impl Scale {
    fn adjust(&mut self, dx: i32, dy: i32) {
        self.x = (self.x + dx).clamp(1, 8);
        self.y = (self.y + dy).clamp(1, 4);
    }
}
fn moved(mut p: [[f64; 2]; 5], i: usize, x: f64, y: f64, xmax: f64, ymax: f64) -> [[f64; 2]; 5] {
    let from = 2. * i as f64;
    let to = xmax - 2. * (4 - i) as f64;
    p[i] = [
        if i == 0 { 0. } else { x.clamp(from, to) },
        y.clamp(0.1, ymax),
    ];
    for j in (1..i).rev() {
        p[j][0] = p[j][0].min(p[j + 1][0] - 2.);
    }
    for j in i + 1..5 {
        p[j][0] = p[j][0].max(p[j - 1][0] + 2.);
    }
    p
}
pub(super) fn dynamic(ui: &mut Ui, v: &mut Dynamic, header: Option<CardHeaderSwitch>) {
    if let Some(header) = header {
        header.show(ui, &mut v.enabled, tr("Enable dynamic sensitivity"));
    } else {
        field_switch(ui, &mut v.enabled, tr("Enable dynamic sensitivity"));
    }
    ui.add_enabled_ui(v.enabled, |ui| {
        let labels = MODES.map(tr);
        let mut mode = usize::from(v.mode);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
        segments(ui, r, "dynamic-mode", &labels, &mut mode);
        if mode < labels.len() {
            v.mode = mode as u8;
        }
        let editable = v.mode == 3;
        dynamic_curve(ui, v, editable);
    });
}

// Model-only preferences store a preset name, not custom sensor samples.
// Do not display a made-up curve when the custom template is unavailable.
pub(in crate::ui) fn preset_preview(ui: &mut Ui, mode: usize, enabled: bool) {
    if mode >= 3 {
        caption(
            ui,
            tr("Read the device to check which settings are available."),
        );
        return;
    }
    let mut value = Dynamic {
        enabled,
        mode: mode as u8,
        ..Default::default()
    };
    dynamic_curve(ui, &mut value, false);
}

fn dynamic_curve(ui: &mut Ui, v: &mut Dynamic, editable: bool) {
    let zoom_id = ui.id().with("curve-scale");
    let mut zoom = ui
        .data(|d| d.get_temp::<Scale>(zoom_id))
        .unwrap_or_default();
    if editable {
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Start from"));
            for (i, name) in MODES[..3].iter().enumerate() {
                if small(ui, tr(name)).clicked() {
                    v.custom = Curve::Points(Points::preset(i as u8));
                    zoom = Scale::default();
                }
            }
        });
    }
    let points = match v.custom {
        _ if !editable => Points::preset(v.mode),
        Curve::Points(p) => p,
        Curve::OnDevice(_) => {
            caption(
                ui,
                tr(
                    "The mouse has a custom curve. Load a matching saved profile or choose a starting template to replace it.",
                ),
            );
            return;
        }
    };
    if points.validate().is_err() {
        caption(ui, tr("Choose a new starting template."));
        return;
    }
    let handles = points.handles();
    let (rect, res) = ui.allocate_exact_size(vec2(ui.available_width(), 224.), Sense::hover());
    if editable && res.hovered() {
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if (zoom_delta - 1.).abs() > 0.001 {
            let step = if zoom_delta > 1. { -1 } else { 1 };
            zoom.adjust(step, step);
        }
    }
    let (dx, dy, base) = if editable {
        (5. * zoom.x as f32, 0.25 * zoom.y as f32, 0.)
    } else {
        (10., 0.1, 1.)
    };
    let graph = Rect::from_min_max(rect.min + vec2(44., 14.), rect.max - vec2(18., 27.));
    if graph.width() < 50. {
        return;
    }
    let pos = |x: f32, y: f32| {
        pos2(
            graph.left() + x * graph.width() / (7. * dx),
            graph.bottom() - (y - base) * graph.height() / (6. * dy),
        )
    };
    let paint = ui.painter();
    paint.rect_filled(rect, 5., BG);
    paint.rect_stroke(rect, 5., Stroke::new(1., EDGE), StrokeKind::Inside);
    for n in 0..=7 {
        let x = n as f32 * dx;
        let pt = pos(x, base);
        paint.line_segment([pt, pos(x, base + 6. * dy)], Stroke::new(1., PANEL));
        if graph.width() > 235. || n % 2 == 0 {
            paint.text(
                pt + vec2(0., 3.),
                Align2::CENTER_TOP,
                format!("{x:.0}"),
                FontId::proportional(12.),
                SOFT,
            );
        }
    }
    for n in 0..=6 {
        let y = base + n as f32 * dy;
        let pt = pos(0., y);
        paint.line_segment([pt, pos(7. * dx, y)], Stroke::new(1., PANEL));
        paint.text(
            pt - vec2(6., 0.),
            Align2::RIGHT_CENTER,
            format!("{y:.2}"),
            FontId::proportional(12.),
            SOFT,
        );
    }
    paint.rect_stroke(graph, 0., Stroke::new(1., EDGE), StrokeKind::Inside);
    let f = points.interpolator();
    let line = (0..=320)
        .map(|i| {
            let x = 7. * dx * i as f32 / 320.;
            pos(x, f(x.into()) as f32)
        })
        .collect();
    let color = if v.enabled && ui.is_enabled() {
        GREEN
    } else {
        SOFT
    };
    paint
        .with_clip_rect(graph.expand(1.))
        .add(Shape::line(line, Stroke::new(2., color)));
    if editable {
        for (i, [x, y]) in handles.into_iter().enumerate() {
            let center = pos(x as f32, y as f32);
            if !graph.expand(1.).contains(center) {
                continue;
            }
            let response = ui.interact(
                Rect::from_center_size(center, vec2(15., 15.)),
                zoom_id.with(i),
                Sense::drag(),
            );
            let held = response.dragged() || response.hovered();
            ui.painter().circle_filled(
                center,
                if held { 6. } else { 4. },
                if held { INK } else { color },
            );
            if let Some(pointer) = primary_drag_position(&response) {
                let sx = (pointer.x - graph.left()) / graph.width() * 7. * dx;
                let sy = (graph.bottom() - pointer.y) / graph.height() * 6. * dy;
                if let Ok(after) = Points::new(moved(
                    handles,
                    i,
                    sx.into(),
                    sy.into(),
                    (7. * dx).into(),
                    (6. * dy).into(),
                )) {
                    v.custom = Curve::Points(after);
                }
            }
            response
                .on_hover_cursor(CursorIcon::Grab)
                .on_hover_text(trf!(
                    "{0} IPS · {1}×",
                    format_args!("{x:.0}"),
                    format_args!("{y:.2}")
                ));
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            caption(ui, tr("Speed (IPS)"));
            ui.push_id("speed-zoom", |ui| {
                if small(ui, "−").clicked() {
                    zoom.adjust(1, 0);
                }
                if small(ui, "+").clicked() {
                    zoom.adjust(-1, 0);
                }
            });
            caption(ui, tr("Multiplier"));
            ui.push_id("multiplier-zoom", |ui| {
                if small(ui, "−").clicked() {
                    zoom.adjust(0, 1);
                }
                if small(ui, "+").clicked() {
                    zoom.adjust(0, -1);
                }
            });
            if small(ui, tr("Fit")).clicked() {
                zoom.x = (handles[4][0] / 35.).ceil().clamp(1., 8.) as i32;
                zoom.y = (handles.into_iter().map(|p| p[1]).fold(0., f64::max) / 1.5)
                    .ceil()
                    .clamp(1., 4.) as i32;
            }
        });
        ui.data_mut(|d| d.insert_temp(zoom_id, zoom));
    } else {
        caption(ui, tr("Sensitivity multiplier by mouse speed (IPS)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_primary_drag_moves_a_dynamic_sensitivity_point() {
        let v = Dynamic {
            enabled: true,
            mode: 3,
            custom: Curve::Points(Points::preset(0)),
        };
        crate::ui::test_input::assert_primary_drag(v, 4., vec2(25., -20.), |ui, v| {
            dynamic_curve(ui, v, true)
        });
    }

    #[test]
    fn drawing_dynamic_presets_preserves_the_original_curve() {
        for width in [420., 900.] {
            for mode in 0..4 {
                let ctx = Context::default();
                let mut value = Dynamic {
                    enabled: true,
                    mode,
                    ..Default::default()
                };
                let original = value;
                let output = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000., 800.))),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        dynamic(ui, &mut value, None);
                    },
                );
                assert_eq!(value, original);
                assert!(output.shapes.iter().any(|shape| matches!(
                    &shape.shape, Shape::Text(text) if text.galley.text() == tr(MODES[usize::from(mode)])
                )));
            }
        }
    }

    #[test]
    fn handles_retain_spacing_and_first_speed() {
        let p = Points::preset(0).handles();
        for i in 0..5 {
            for speed in [-100., 280., 500.] {
                let h = moved(p, i, speed, -1., 280., 6.);
                assert_eq!(h[0][0], 0.);
                assert_eq!(h[i][1], 0.1);
                assert!(Points::new(h).is_ok());
            }
        }
    }
}

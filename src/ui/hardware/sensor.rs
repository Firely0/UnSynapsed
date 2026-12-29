use super::*;
use crate::catalog::advanced::{Curve, Dynamic, MODES, Points};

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
    ui.add_enabled_ui(*on, |ui| {
        amount(ui, "rotation-degrees", degrees, -44..=44, 1, "°", true);
        if small(ui, tr("Reset")).clicked() {
            *degrees = 0;
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 108.), Sense::hover());
        let painter = ui.painter();
        let origin = r.center_bottom() - vec2(0., 12.);
        for d in (-40..=40).step_by(5) {
            let dir = Vec2::angled((d as f32 - 90.).to_radians());
            painter.line_segment(
                [
                    origin + dir * 81.,
                    origin + dir * if d % 10 == 0 { 91. } else { 86. },
                ],
                Stroke::new(1., SOFT),
            );
        }
        painter.line_segment([origin, origin - vec2(0., 90.)], Stroke::new(1., EDGE));
        painter.arrow(
            origin,
            Vec2::angled((f32::from(*degrees) - 90.).to_radians()) * 78.,
            Stroke::new(2., GREEN),
        );
        painter.circle_filled(origin, 4., GREEN);
    });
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
        ui.horizontal_wrapped(|ui| {
            for (i, name) in MODES.iter().enumerate() {
                ui.selectable_value(&mut v.mode, i as u8, tr(name));
            }
        });
        let editable = v.mode == 3;
        let zoom_id = ui.id().with("curve-scale");
        let mut zoom = ui.data(|d| d.get_temp::<Scale>(zoom_id)).unwrap_or_default();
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
                    tr("The mouse has a custom curve. Load a matching saved profile or choose a starting template to replace it."),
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
        let graph = Rect::from_min_max(rect.min + vec2(40., 14.), rect.max - vec2(18., 27.));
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
        for n in 0..=7 {
            let x = n as f32 * dx;
            let pt = pos(x, base);
            paint.line_segment([pt, pos(x, base + 6. * dy)], Stroke::new(1., BG));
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
            paint.line_segment([pt, pos(7. * dx, y)], Stroke::new(1., BG));
            paint.text(
                pt - vec2(6., 0.),
                Align2::RIGHT_CENTER,
                format!("{y:.2}"),
                FontId::proportional(12.),
                SOFT,
            );
        }
        let f = points.interpolator();
        let line = (0..=320)
            .map(|i| {
                let x = 7. * dx * i as f32 / 320.;
                pos(x, f(x.into()) as f32)
            })
            .collect();
        let color = if v.enabled && ui.is_enabled() { GREEN } else { SOFT };
        paint
            .with_clip_rect(graph.expand(1.))
            .add(Shape::line(line, Stroke::new(2., color)));
        if editable {
            for (i, [x, y]) in handles.into_iter().enumerate() {
                let center = pos(x as f32, y as f32);
                if !graph.expand(1.).contains(center) {
                    continue;
                }
                let response = ui.interact(Rect::from_center_size(center, vec2(15., 15.)), zoom_id.with(i), Sense::drag());
                let held = response.dragged() || response.hovered();
                ui.painter()
                    .circle_filled(center, if held { 6. } else { 4. }, if held { INK } else { color });
                if response.dragged()
                    && let Some(pointer) = response.interact_pointer_pos()
                {
                    let sx = (pointer.x - graph.left()) / graph.width() * 7. * dx;
                    let sy = (graph.bottom() - pointer.y) / graph.height() * 6. * dy;
                    if let Ok(after) = Points::new(moved(handles, i, sx.into(), sy.into(), (7. * dx).into(), (6. * dy).into()))
                    {
                        v.custom = Curve::Points(after);
                    }
                }
                response
                    .on_hover_cursor(CursorIcon::Grab)
                    .on_hover_text(trf!("{0} IPS · {1}×", format_args!("{x:.0}"), format_args!("{y:.2}")));
            }
            ui.horizontal_wrapped(|ui| {
                caption(ui, tr("Speed (IPS)"));
                if small(ui, "−").clicked() {
                    zoom.adjust(1, 0);
                }
                if small(ui, "+").clicked() {
                    zoom.adjust(-1, 0);
                }
                caption(ui, tr("Multiplier"));
                if small(ui, "−").clicked() {
                    zoom.adjust(0, 1);
                }
                if small(ui, "+").clicked() {
                    zoom.adjust(0, -1);
                }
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
    });
}

#[cfg(test)]
mod tests {
    use super::*;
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

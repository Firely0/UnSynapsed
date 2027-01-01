//! One placement diagram for device calibration and the system headphone mix.
//! Speaker indices follow the spatial plan. The caller owns the persistence
//! mechanism and decides whether changing a position is supported.
use super::*;
use crate::catalog::levels::surround::spatial::POINTS;

fn direction(degrees: f32) -> Vec2 {
    let (s, c) = degrees.to_radians().sin_cos();
    vec2(s, -c)
}
fn drag_angle(offset: Vec2, i: usize) -> i16 {
    let degrees = offset.x.atan2(-offset.y).to_degrees().round() as i16;
    let p = POINTS[i];
    // Continue a rear drag across the -180/180 seam instead of jumping
    // to the opposite end of the slider.
    let relative = (degrees - p.azimuth + 180).rem_euclid(360) - 180;
    (p.azimuth + relative).clamp(p.min, p.max)
}
#[derive(Default, Clone, Copy)]
pub(super) struct Focus {
    pub upper: bool,
    pub selected: usize,
}
pub(super) fn diagram(
    ui: &mut Ui,
    angles: &[i16; 11],
    adjust: bool,
    focus: &mut Focus,
    playing: impl Fn(usize) -> bool,
) -> Option<(usize, i16)> {
    let mut edited = None;
    let upper = adjust && focus.upper;
    let available = ui.available_width();
    let height = available.clamp(190., 348.);
    let (rect, _) = ui.allocate_exact_size(vec2(available, height), Sense::hover());
    let center = rect.center();
    let radius = 0.5 * height.min(rect.width()) - 24.;
    let painter = ui.painter();
    for d in [0.4, 0.7, 1.] {
        painter.circle_stroke(center, radius * d, Stroke::new(1., Color32::from_gray(55)));
    }
    for t in (0..360).step_by(15) {
        let v = direction(t as f32);
        painter.line_segment(
            [center + v * (radius - 4.), center + v * radius],
            Stroke::new(1., SOFT),
        );
    }
    painter.circle_filled(center, 18., Color32::from_gray(43));
    painter.line_segment(
        [center - vec2(0., 7.), center - vec2(0., 25.)],
        Stroke::new(2., GREEN),
    );
    painter.circle_stroke(center, 18., Stroke::new(1.5, SOFT));
    let mut markers = Vec::<Pos2>::new();
    for (i, pos) in POINTS
        .iter()
        .enumerate()
        .filter(|(i, _)| (*i >= 7) == upper)
    {
        let a = angles[i];
        let unit = direction(f32::from(a));
        // Use an even ring until adjacent handles meet at their angle limits.
        let outside = center + unit * radius;
        let xy = if markers.iter().any(|p| p.distance(outside) < 36.) {
            center + unit * (radius - 37.)
        } else {
            outside
        };
        markers.push(xy);
        let bounds = Rect::from_center_size(xy, Vec2::splat(if upper { 40. } else { 32. }));
        let r = ui.interact(
            bounds,
            ui.id().with(("virtual-speaker", i)),
            if adjust {
                Sense::click_and_drag()
            } else {
                Sense::click()
            },
        );
        let drag = primary_drag_position(&r);
        if r.clicked() || (r.drag_started() && drag.is_some()) {
            focus.selected = i;
        }
        if adjust && let Some(at) = drag.filter(|v| v.distance(center) > 24.) {
            let new = drag_angle(at - center, i);
            if new != a {
                edited = Some((i, new));
            }
        }
        let active = playing(i);
        let col = if active || r.hovered() || r.dragged() || focus.selected == i {
            GREEN
        } else {
            SOFT
        };
        let painter = ui.painter();
        painter.line_segment(
            [center + unit * 25., xy],
            Stroke::new(1., col.gamma_multiply(0.45)),
        );
        painter.circle(
            xy,
            bounds.width() * 0.5 - 1.,
            if active { GREEN } else { PANEL },
            Stroke::new(1.5, col),
        );
        painter.text(
            xy,
            Align2::CENTER_CENTER,
            pos.short,
            FontId::proportional(12.),
            if active { BLACK } else { col },
        );
        r.on_hover_text(format!("{} · {a}°", tr(pos.name)));
    }
    edited
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_primary_drag_moves_a_speaker() {
        use crate::ui::test_input;
        test_input::assert_handle_drag(
            POINTS.map(|p| p.azimuth),
            vec2(32., 8.),
            |frame| test_input::label(frame, POINTS[0].short),
            |ui, angles| {
                if let Some((i, value)) =
                    diagram(ui, angles, true, &mut Focus::default(), |_| false)
                {
                    angles[i] = value;
                }
            },
        );
    }

    #[test]
    fn rear_angles_never_flip_across_the_seam() {
        assert_eq!(drag_angle(direction(-176.), 3), 180);
        assert_eq!(drag_angle(direction(174.), 4), -180);
        for (i, p) in POINTS.iter().enumerate() {
            assert_eq!(drag_angle(direction(f32::from(p.azimuth)), i), p.azimuth);
        }
    }
}

//! Region selection and painting share paths in screen space.
use super::*;

// Register one stable interaction for the diagram. Separate bounding boxes
// steal clicks across a curved seam or the cutout of an L-shaped Enter key.
pub(super) struct Surface {
    response: Response,
    pub pointer: Option<Pos2>,
    pub pressed: Option<Pos2>,
}
impl Surface {
    pub fn new(ui: &mut Ui, bounds: Rect, id: u16) -> Self {
        let response = ui.interact(bounds, ui.id().with(("regions", id)), Sense::click());
        let primary = primary_pointer(&response);
        let clicked = response.clicked_by(PointerButton::Primary);
        let pointer = if clicked && !primary {
            None
        } else if response.clicked() {
            edit_position(&response)
        } else {
            response.hover_pos()
        };
        if primary && let Some(origin) = edit_press(&response) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(response.id, origin));
        }
        let pressed = if clicked {
            ui.ctx()
                .data_mut(|data| data.remove_temp::<Pos2>(response.id))
        } else {
            None
        };
        Self {
            response,
            pointer,
            pressed,
        }
    }

    pub fn feedback(&self, tooltip: String) -> bool {
        self.response
            .clone()
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(tooltip)
            .clicked()
    }

    pub fn paint_cap(
        &self,
        ui: &Ui,
        polygon: Vec<Pos2>,
        enabled: bool,
        assigned: bool,
        hot: bool,
        tooltip: impl FnOnce() -> String,
    ) -> (bool, bool) {
        let inside = |at| plates::inside_cap(&polygon, at);
        let over = enabled && self.pointer.is_some_and(inside);
        let clicked = over && self.feedback(tooltip()) && self.pressed.is_none_or(inside);
        if assigned || hot || over {
            let (fill, stroke) = customize::keycap_overlay(assigned, hot || over);
            paint(ui, polygon, fill, stroke);
        }
        (hot || over, clicked)
    }
}

fn turn(a: Pos2, b: Pos2, c: Pos2) -> f32 {
    let ab = b - a;
    let ac = c - a;
    ab.x * ac.y - ab.y * ac.x
}

// Ear clipping for simple clockwise contours in screen coordinates.
// Share vertices so translucent fills never stack across triangles.
fn triangulate(points: &[Pos2]) -> Option<Vec<u32>> {
    let mut ring: Vec<usize> = (0..points.len()).collect();
    let mut indices = Vec::new();
    while ring.len() >= 3 {
        let n = ring.len();
        let mut clipped = false;
        for j in 0..n {
            let a = ring[(j + n - 1) % n];
            let b = ring[j];
            let c = ring[(j + 1) % n];
            let (p, q, r) = (points[a], points[b], points[c]);
            let area = turn(p, q, r);
            if area < 0. {
                continue;
            }
            if area > 0. {
                if ring.iter().any(|&i| {
                    let t = points[i];
                    i != a
                        && i != b
                        && i != c
                        && turn(p, q, t) >= 0.
                        && turn(q, r, t) >= 0.
                        && turn(r, p, t) >= 0.
                }) {
                    continue;
                }
                indices.extend([a as u32, b as u32, c as u32]);
            }
            ring.remove(j);
            clipped = true;
            break;
        }
        if !clipped {
            return None;
        }
    }
    Some(indices)
}

pub(super) fn paint(ui: &Ui, points: Vec<Pos2>, fill: Color32, stroke: Stroke) {
    if fill != Color32::TRANSPARENT {
        let n = points.len();
        if (0..n).all(|i| turn(points[i], points[(i + 1) % n], points[(i + 2) % n]) >= 0.) {
            ui.painter()
                .add(Shape::convex_polygon(points, fill, stroke));
            return;
        }
        if let Some(indices) = triangulate(&points) {
            let mut mesh = Mesh::default();
            for &point in &points {
                mesh.colored_vertex(point, fill);
            }
            mesh.indices = indices;
            ui.painter().add(Shape::mesh(mesh));
        }
    }
    if stroke != Stroke::NONE {
        ui.painter().add(Shape::closed_line(points, stroke));
    }
}

// Check the fill mesh against the signed area of the original contour.
#[cfg(test)]
pub(super) fn verify_path(points: &[Pos2]) {
    assert!((3..=128).contains(&points.len()));
    let indices = triangulate(points).expect("clockwise simple contour");
    let area = points
        .windows(2)
        .map(|v| turn(points[0], v[0], v[1]))
        .sum::<f32>();
    let filled = indices
        .chunks_exact(3)
        .map(|t| {
            turn(
                points[t[0] as usize],
                points[t[1] as usize],
                points[t[2] as usize],
            )
        })
        .sum::<f32>();
    assert!(
        area > 0. && (filled - area).abs() <= area * 0.0001,
        "{filled} vs {area}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seam_clicks_and_press_drag_release_use_the_actual_contour() {
        let ctx = Context::default();
        let draw = |events| {
            let mut hits = Vec::new();
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    hits.clear();
                    let surface = Surface::new(
                        ui,
                        Rect::from_min_max(pos2(10., 20.), pos2(110., 100.)),
                        8423,
                    );
                    for path in [
                        vec![
                            pos2(10., 20.),
                            pos2(65., 20.),
                            pos2(55., 60.),
                            pos2(65., 100.),
                            pos2(10., 100.),
                        ],
                        vec![
                            pos2(65., 20.),
                            pos2(110., 20.),
                            pos2(110., 100.),
                            pos2(65., 100.),
                            pos2(55., 60.),
                        ],
                    ] {
                        hits.push(surface.paint_cap(ui, path, true, false, false, String::new));
                    }
                },
            );
            hits
        };
        let frame = |x: f32, pressed: Option<bool>| {
            let pos = pos2(x, 60.);
            let mut events = vec![Event::PointerMoved(pos)];
            if let Some(pressed) = pressed {
                events.push(crate::ui::test_input::button(
                    pos,
                    PointerButton::Primary,
                    pressed,
                ));
            }
            draw(events)
        };
        frame(58., None);
        assert_eq!(frame(58., None), [(false, false), (true, false)]);
        frame(58., Some(true));
        assert_eq!(frame(58., Some(false)), [(false, false), (true, true)]);
        frame(54., Some(true));
        assert_eq!(frame(56., Some(false)), [(false, false), (true, false)]);
        frame(54., Some(true));
        assert_eq!(frame(54., Some(false)), [(true, true), (false, false)]);
        frame(54., Some(true));
        let release = crate::ui::test_input::button(pos2(54., 60.), PointerButton::Primary, false);
        assert_eq!(
            draw(vec![release, Event::PointerMoved(pos2(58., 60.))]),
            [(true, true), (false, false)]
        );
        let at = pos2(54., 60.);
        let across = crate::ui::test_input::drag(at, pos2(56., 60.), PointerButton::Primary);
        assert_eq!(draw(across.into()), [(false, false), (true, false)]);
        for interrupted in crate::ui::test_input::interruptions(at)
            .into_iter()
            .chain([vec![]])
        {
            frame(54., Some(true));
            if interrupted.is_empty() {
                crate::ui::test_input::frame(&ctx, 400., vec![], |_| {});
            } else {
                draw(interrupted);
            }
            assert!(!frame(54., Some(false)).iter().any(|h| h.1));
        }
        let tap = crate::ui::test_input::drag(at, at, PointerButton::Primary);
        assert!(draw(tap.into_iter().chain([Event::PointerGone]).collect())[0].1);
    }
}

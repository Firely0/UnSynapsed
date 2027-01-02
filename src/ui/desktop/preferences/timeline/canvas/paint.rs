//! How devices and their lights look. Selecting lights uses the plain cells,
//! so nothing here decides what a click hits.
use super::desk::unit;
use super::*;

const BODY: Color32 = Color32::from_gray(20);
/// A key, below its rim.
const CAP: Color32 = Color32::from_gray(15);
/// Keys smaller than this are filled with their color, as a rim would be all
/// there is to see.
const SMALL: f32 = 7.;

/// Fill the device behind its lights. Without a closed outline it gets a plain
/// box of this size, if any.
pub(super) fn body(p: &Painter, art: &art::Drawing<'_>, view: art::View, bounds: Option<Rect>) {
    if !art.fill(p, view, BODY)
        && let Some(bounds) = bounds
    {
        p.rect_filled(on_screen(view, bounds).expand(3.), 5, BODY);
    }
    art.outline(p, view);
}

fn on_screen(view: art::View, r: Rect) -> Rect {
    Rect::from_two_pos(view.point(r.min), view.point(r.max))
}

/// The color of the letters on a dark key.
pub(super) fn ink(color: Color32) -> Color32 {
    if color.r().max(color.g()).max(color.b()) < 40 {
        Color32::from_gray(110)
    } else {
        color.lerp_to_gamma(Color32::WHITE, 0.38)
    }
}

/// The rim of a dark key. A dim or unlit one still shows where the key is.
fn rim(color: Color32) -> Color32 {
    let base = Color32::from_gray(44);
    // Brightness makes the color translucent. Show it on the dark key.
    let mixed = base.lerp_to_gamma(CAP.blend(color), 0.85);
    let [r, g, b, _] = mixed.to_array();
    Color32::from_rgb(r.max(44), g.max(44), b.max(44))
}

/// The lights that are keys. Some have no scan code, like Fn, Pause or macro
/// keys, but the size of one.
fn keys(layout: &Layout) -> Set {
    let known = || layout.visible().filter(|c| c.key.is_some());
    // A single row of zones has no keys of its own. Offline drawings have no
    // rows at all.
    if layout.rows == 1 || known().count() <= 8 {
        return Set::new();
    }
    let mut sides = known()
        .map(|c| c.bounds[2].min(c.bounds[3]))
        .collect::<Vec<_>>();
    sides.sort_unstable();
    let side = f32::from(sides[sides.len() / 2]);
    let area = |c: &Cell| {
        let [x, y, w, h] = c.bounds.map(f32::from);
        Rect::from_center_size(pos2(x, y), vec2(w, h))
    };
    let block = known().fold(Rect::NOTHING, |all, c| all.union(area(c)));
    // Underglow, side strips and logos.
    const OTHER: u32 = 0xc0f00;
    let art = art::for_layout(layout);
    let like_a_key = |c: &Cell| {
        let r = area(c);
        let size = r.size() / side;
        let flat = (0.9..=3.).contains(&size.x) && (0.7..=1.15).contains(&size.y);
        let tall = (0.9..2.).contains(&size.x) && (1.9..=2.4).contains(&size.y);
        // Round media keys and wheels have a contour. So does a tall Enter.
        c.groups & OTHER == 0
            && (tall || flat && !art.shaped(c.id))
            && (c.groups != 0 || block.expand(side * 0.1).contains(r.center()))
    };
    layout
        .visible()
        .filter(|c| c.key.is_some() || like_a_key(c))
        .map(|c| c.id)
        .collect()
}

/// A light around the corner of a mat.
struct Corner {
    /// Along both edges, without an overlap. Dim colors are translucent.
    strips: [Rect; 2],
    /// The far end of each edge.
    end: Pos2,
    outer: Pos2,
    inner: Pos2,
}
impl Corner {
    /// The contour of both strips together, this far outside.
    fn outline(&self, by: f32) -> [Pos2; 6] {
        let way = self.end - self.outer;
        let out = vec2(way.x.signum(), way.y.signum()) * by;
        let (o, e, i) = (self.outer - out, self.end + out, self.inner + out);
        [
            o,
            pos2(e.x, o.y),
            pos2(e.x, i.y),
            i,
            pos2(i.x, e.y),
            pos2(o.x, e.y),
        ]
    }
}

pub(super) struct Lights {
    keys: Set,
    corners: BTreeMap<u16, Corner>,
    unit: f32,
}
impl Lights {
    pub(super) fn new(layout: &Layout) -> Self {
        Self {
            keys: keys(layout),
            corners: corners(layout),
            unit: unit(layout),
        }
    }
    /// A dark key with a colored rim, instead of a plain lit area.
    pub(super) fn is_cap(&self, cell: &Cell, r: Rect) -> bool {
        self.keys.contains(&cell.id) && r.width().min(r.height()) >= SMALL
    }
    pub(super) fn draw(
        &self,
        p: &Painter,
        art: &art::Drawing<'_>,
        view: art::View,
        (cell, r): (&Cell, Rect),
        color: Color32,
        mark: Stroke,
    ) {
        if self.is_cap(cell, r) {
            let scale = view.scale / self.unit;
            let rim = Stroke::new((1.3 * scale).clamp(0.8, 2.2), rim(color));
            if art.draw(p, cell.id, view, CAP, rim) {
                // A tall Enter key has its own contour.
                if mark != Stroke::NONE {
                    art.draw(p, cell.id, view, Color32::TRANSPARENT, mark);
                }
                return;
            }
            let round = (3.5 * scale).clamp(1., 7.) as u8;
            let cap = r.shrink((1.4 * scale).clamp(0.6, 2.5));
            p.rect(cap, round, CAP, rim, StrokeKind::Inside);
            // The raised top of a key sits slightly toward the back.
            let edge = (3. * scale).clamp(1., 6.);
            let top = Rect::from_min_max(
                cap.min + vec2(edge, edge * 0.8),
                cap.max - vec2(edge, edge * 1.6),
            );
            if top.width() > 5. && top.height() > 5. {
                p.rect_filled(top, round, Color32::from_gray(25));
            }
            if mark != Stroke::NONE {
                p.rect_stroke(r, round, mark, StrokeKind::Inside);
            }
            return;
        }
        if let Some(corner) = self.corners.get(&cell.id) {
            for s in corner.strips {
                p.rect_filled(on_screen(view, s), 0, color);
            }
            if mark != Stroke::NONE {
                let line = corner.outline(mark.width * 0.5 / view.scale);
                let line = line.map(|at| view.point(at)).to_vec();
                p.add(Shape::closed_line(line, mark));
            }
            return;
        }
        if !art.draw(p, cell.id, view, color, mark) {
            p.rect_filled(r, 2, color);
            if mark != Stroke::NONE {
                p.rect_stroke(r, 2, mark, StrokeKind::Inside);
            }
        }
    }
}

/// A mat without contours names the whole corner of its light strip as one
/// box. Follow the edge instead, as thin as the rest of the strip.
fn corners(layout: &Layout) -> BTreeMap<u16, Corner> {
    let mut corners = BTreeMap::new();
    if layout.visible().any(|c| c.key.is_some()) || art::for_layout(layout).bounds().is_some() {
        return corners;
    }
    let sides = layout.visible().map(|c| c.bounds[2].min(c.bounds[3]));
    let thick = f32::from(sides.min().unwrap_or(0));
    let [w, h] = layout.size.map(f32::from);
    for cell in layout.visible() {
        let [x, y, cw, ch] = cell.bounds.map(f32::from);
        if cw.min(ch) <= thick * 1.5 {
            continue;
        }
        let r = Rect::from_center_size(pos2(x, y), vec2(cw, ch));
        let near = thick * 0.75;
        // A light that reaches other edges, or only one, is a panel or a plain
        // strip.
        let [left, right] = [r.left() <= near, r.right() >= w - near];
        let [top, bottom] = [r.top() <= near, r.bottom() >= h - near];
        if left == right || top == bottom {
            continue;
        }
        let (x, inner_x) = if left {
            (r.x_range(), r.left() + thick)
        } else {
            (r.x_range().flip(), r.right() - thick)
        };
        let (y, inner_y) = if top {
            (r.y_range(), r.top() + thick)
        } else {
            (r.y_range().flip(), r.bottom() - thick)
        };
        let (outer, end) = (pos2(x.min, y.min), pos2(x.max, y.max));
        let inner = pos2(inner_x, inner_y);
        let corner = Corner {
            strips: [
                Rect::from_two_pos(outer, pos2(end.x, inner.y)),
                Rect::from_two_pos(pos2(outer.x, inner.y), pos2(inner.x, end.y)),
            ],
            end,
            outer,
            inner,
        };
        corners.insert(cell.id, corner);
    }
    corners
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::Orientation;

    fn drawn(map: &Layout, turn: Orientation, color: Color32, mark: Stroke) -> FullOutput {
        crate::ui::offscreen_frame(&Context::default(), RawInput::default(), |ui| {
            let art = art::for_layout(map);
            let [w, h] = map.size.map(f32::from);
            let bounds = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
            let view = art::View::centered(pos2(400., 300.), bounds, unit(map), turn);
            let lights = Lights::new(map);
            body(ui.painter(), &art, view, Some(bounds));
            for (cell, r) in display_cells(map, view) {
                lights.draw(ui.painter(), &art, view, (cell, r), color, mark);
            }
        })
    }
    fn rects(frame: &FullOutput) -> Vec<&epaint::RectShape> {
        let shapes = frame.shapes.iter();
        let rects = shapes.filter_map(|s| match &s.shape {
            Shape::Rect(r) => Some(r),
            _ => None,
        });
        rects.collect()
    }

    #[test]
    fn keys_are_dark_with_a_rim_in_their_color() {
        let map = layout::find(619, 1).unwrap();
        let color = Color32::from_rgb(200, 30, 60);
        let mark = Stroke::new(2., Color32::WHITE);
        let frame = drawn(map, Orientation::Upright, color, mark);
        let rects = rects(&frame);
        let rim = rim(color);
        let keys = keys(map).len();
        let caps = rects.iter().filter(|r| r.stroke.color == rim).count();
        assert!(caps > 60 && caps <= keys, "{caps} of {keys}");
        let marks = rects.iter().filter(|r| r.stroke == mark).count();
        assert!(marks >= caps, "every selected key keeps its mark");
    }

    #[test]
    fn an_unlit_key_keeps_a_visible_rim() {
        let red = Color32::from_rgb(220, 0, 0);
        for color in [
            Color32::BLACK,
            Color32::TRANSPARENT,
            red,
            red.gamma_multiply(0.05),
            SOFT.gamma_multiply(0.4),
        ] {
            let [r, g, b, a] = rim(color).to_array();
            assert!(r.min(g).min(b) >= 44 && a == 255, "{color:?}");
        }
        assert!(rim(red).r() > 180);
        assert!(rim(red.gamma_multiply(0.35)).r() > 60);
    }

    #[test]
    fn small_keys_are_filled_with_their_color() {
        let map = layout::find(619, 1).unwrap();
        let cell = map.visible().find(|c| c.key == Some(26)).unwrap();
        let lights = Lights::new(map);
        let at = |side| Rect::from_center_size(pos2(50., 50.), vec2(40., side));
        assert!(lights.is_cap(cell, at(SMALL)));
        assert!(!lights.is_cap(cell, at(SMALL - 0.1)));
        let color = Color32::from_rgb(200, 30, 60);
        let frame = crate::ui::offscreen_frame(&Context::default(), RawInput::default(), |ui| {
            let art = art::for_layout(map);
            let view = art::View::centered(pos2(50., 50.), at(5.), 0.01, Orientation::Upright);
            let small = (cell, at(5.));
            lights.draw(ui.painter(), &art, view, small, color, Stroke::NONE);
        });
        let rects = rects(&frame);
        assert!(rects.iter().any(|r| r.fill == color));
        assert!(rects.iter().all(|r| r.fill != CAP));
    }

    #[test]
    fn keys_without_a_scan_code_look_like_the_others() {
        let plain = |map: &Layout| {
            let keys = keys(map);
            let without = map.visible().filter(|c| c.key.is_none());
            let ids = without.map(|c| c.id).filter(|id| keys.contains(id));
            ids.collect::<Vec<_>>()
        };
        // Pause and Fn, but no media key, wheel or edge light.
        assert_eq!(
            plain(layout::design::find(0x226, 1).unwrap()),
            [0x112, 0x60d]
        );
        // A tall Enter key with its own contour.
        assert!(plain(layout::design::find(0x2a6, 10).unwrap()).contains(&0x20e));
        let (mut boards, mut found) = (0, 0);
        for model in layout::design::models() {
            for (edition, map) in layout::design::variants(model) {
                let keys = keys(map);
                if keys.is_empty() {
                    continue;
                }
                boards += 1;
                let desc = format!("{model:04X}.{edition}");
                let size = |c: &Cell| [c.bounds[2], c.bounds[3]];
                let known = || map.visible().filter(|c| c.key.is_some());
                let sizes = known().map(size).collect::<BTreeSet<_>>();
                let rows = || known().map(|c| c.bounds[1]);
                let (top, bottom) = (rows().min().unwrap(), rows().max().unwrap());
                let art = art::for_layout(map);
                for c in map.visible() {
                    let light = c.groups & 0xc0f00 != 0;
                    if c.key.is_some() {
                        assert!(keys.contains(&c.id), "{desc} {:X}", c.id);
                    } else if light {
                        assert!(!keys.contains(&c.id), "{desc} {:X}", c.id);
                    } else if c.groups & 0x7f != 0
                        && !art.shaped(c.id)
                        && sizes.contains(&size(c))
                        && (top..=bottom).contains(&c.bounds[1])
                    {
                        assert!(keys.contains(&c.id), "{desc} {:X}", c.id);
                        found += 1;
                    }
                }
            }
        }
        assert!(boards > 200 && found > 100, "{boards} {found}");
        // An offline drawing has no rows.
        let map = layout::design::find(0x221, 1).unwrap();
        assert!(map.rows == 0 && keys(map).len() > 90);
    }

    #[test]
    fn a_dim_selected_corner_has_no_seam() {
        let map = layout::design::find(0x0c00, 0).unwrap();
        let color = Color32::from_rgb(200, 30, 60).gamma_multiply(0.35);
        let mark = Stroke::new(2., Color32::WHITE);
        for turn in Orientation::ALL {
            let frame = drawn(map, turn, color, mark);
            let lit = rects(&frame).iter().filter(|r| r.fill == color).count();
            assert_eq!(lit, map.visible().count() + corners(map).len());
            let marks = frame
                .shapes
                .iter()
                .filter(|s| matches!(&s.shape, Shape::Path(p) if p.closed && p.points.len() == 6));
            assert_eq!(marks.count(), corners(map).len());
        }
        for corner in corners(map).values() {
            let [a, b] = corner.strips;
            let both = a.intersect(b);
            assert!(both.width() <= 0. || both.height() <= 0., "{a:?} {b:?}");
            let line = corner.outline(1.);
            for (from, to) in line.iter().zip(line.iter().cycle().skip(1)) {
                for k in 0..=100 {
                    let at = from.lerp(*to, k as f32 / 100.);
                    assert!(!a.contains(at) && !b.contains(at), "{at:?}");
                }
            }
        }
    }

    #[test]
    fn only_corners_at_two_edges_are_thin() {
        // The wheel of the Mamba TE reaches one edge.
        let wheel = layout::design::find(0x46, 0).unwrap();
        assert!(corners(wheel).is_empty());
        assert!(!corners(layout::design::find(0xc00, 0).unwrap()).is_empty());
    }

    #[test]
    fn the_corners_of_a_mat_follow_its_edge_in_every_rotation() {
        let map = layout::design::find(0x0c00, 0).unwrap();
        assert!(!corners(map).is_empty());
        let color = Color32::from_rgb(200, 30, 60);
        for turn in Orientation::ALL {
            let frame = drawn(map, turn, color, Stroke::NONE);
            let lit = rects(&frame).into_iter().filter(|r| r.fill == color);
            let mut count = 0;
            for r in lit {
                let thin = r.rect.width().min(r.rect.height());
                assert!(thin < 14., "{turn:?} {:?}", r.rect);
                count += 1;
            }
            assert!(count >= map.visible().count());
        }
    }
}

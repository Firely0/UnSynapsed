//! Native drawing and hit testing for non-rectangular lights. Contours are
//! in the same normalized coordinates as the matrix, including bezels.
use super::*;
use crate::studio::{Orientation, layout::Layout};
use std::sync::{LazyLock, OnceLock};

type Path = Vec<Pos2>;
#[derive(Default)]
struct Art {
    shell: Vec<Path>,
    /// The parts of the shell that enclose the device.
    body: Vec<Area>,
    light: BTreeMap<u16, Area>,
    hits: BTreeMap<u16, Area>,
    pub bounds: Option<Rect>,
}
struct Area {
    rings: Vec<Path>,
    strips: Vec<[Pos2; 4]>,
    bounds: Rect,
}
impl Area {
    fn size(&self) -> f32 {
        let strips = self.strips.iter();
        strips
            .map(|[a, b, c, d]| ((b.x - a.x) + (c.x - d.x)) * 0.5 * (d.y - a.y))
            .sum()
    }
    fn fill(&self, p: &Painter, v: View, color: Color32) {
        let mut mesh = Mesh::default();
        for strip in &self.strips {
            let n = mesh.vertices.len() as u32;
            for &q in strip {
                mesh.colored_vertex(v.point(q), color);
            }
            mesh.indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        p.add(Shape::mesh(mesh));
    }
    fn contains(&self, p: Pos2) -> bool {
        if !self.bounds.contains(p) {
            return false;
        }
        self.rings
            .iter()
            .filter(|line| crate::ui::plates::inside_cap(line, p))
            .count()
            % 2
            == 1
    }
    // A marquee can enclose a contour, cross only an edge, or sit
    // entirely inside (including inside a cutout). Test all three.
    fn intersects(&self, rect: Rect) -> bool {
        if !self.bounds.intersects(rect) {
            return false;
        }
        self.contains(rect.center()) || self.boundary(rect)
    }
    fn boundary(&self, rect: Rect) -> bool {
        self.rings.iter().any(|ring| {
            ring.windows(2).any(|edge| {
                let (a, b) = (edge[0], edge[1]);
                if !rect.intersects(Rect::from_two_pos(a, b)) {
                    return false;
                }
                // The box overlaps on both axes. Check the remaining
                // separating axis, the normal of the edge.
                let n = (b - a).rot90();
                n.dot(rect.center() - a).abs() <= n.abs().dot(rect.size()) * 0.5
            })
        })
    }
    fn new(mut rings: Vec<Path>, fill: bool) -> Self {
        let mut bounds = Rect::NOTHING;
        for ring in &mut rings {
            for &point in ring.iter() {
                bounds.extend_with(point);
            }
            // Some selectors leave the last edge implicit. As in
            // inside_cap it still counts when crossing the boundary.
            if let Some(&start) = ring.first()
                && ring.last() != Some(&start)
            {
                ring.push(start);
            }
        }
        let mut strips = Vec::new();
        if fill {
            // Horizontal strips handle concave shapes, disjoint pieces
            // and interior cutouts.
            let mut rows = rings.iter().flatten().map(|p| p.y).collect::<Vec<_>>();
            rows.sort_unstable_by(f32::total_cmp);
            rows.dedup();
            for y in rows.windows(2) {
                let mut edges = Vec::new();
                let mid = (y[0] + y[1]) * 0.5;
                for segment in rings.iter().flat_map(|p| p.windows(2)) {
                    let (a, b) = (segment[0], segment[1]);
                    if (a.y < mid) == (b.y < mid) {
                        continue;
                    }
                    let x = |h: f32| a.x + (h - a.y) * (b.x - a.x) / (b.y - a.y);
                    edges.push([x(y[0]), x(y[1])]);
                }
                edges.sort_unstable_by(|a, b| (a[0] + a[1]).total_cmp(&(b[0] + b[1])));
                for span in edges.chunks_exact(2) {
                    strips.push([
                        pos2(span[0][0], y[0]),
                        pos2(span[1][0], y[0]),
                        pos2(span[1][1], y[1]),
                        pos2(span[0][1], y[1]),
                    ]);
                }
            }
        }
        Self {
            rings,
            strips,
            bounds,
        }
    }
}

/// The height these parts cover together.
fn spanned(parts: &[Area]) -> f32 {
    let mut ranges: Vec<_> = parts.iter().map(|a| a.bounds.y_range()).collect();
    ranges.sort_by(|a, b| a.min.total_cmp(&b.min));
    let (mut sum, mut end) = (0., f32::NEG_INFINITY);
    for r in ranges {
        sum += (r.max - r.min.max(end)).max(0.);
        end = end.max(r.max);
    }
    sum
}

impl Art {
    fn parse(data: &str) -> Self {
        let mut a = Self::default();
        if data == "-" {
            return a;
        }
        let mut bounds = Rect::NOTHING;
        for entry in data.split_whitespace() {
            let (name, paths) = entry.split_once(':').unwrap();
            let paths = paths
                .split(';')
                .map(|s| {
                    s.split(',')
                        .map(|p| {
                            let (x, y) = p.split_once('.').unwrap();
                            let read = |v| i16::from_str_radix(v, 16).unwrap() as f32;
                            let q = pos2(read(x), read(y));
                            bounds.extend_with(q);
                            q
                        })
                        .collect()
                })
                .collect();
            if name == "-" {
                a.shell = paths;
            } else {
                let id = u16::from_str_radix(&name[1..], 16).unwrap();
                if name.starts_with('+') {
                    a.light.insert(id, Area::new(paths, true));
                } else {
                    a.hits.insert(id, Area::new(paths, false));
                }
            }
        }
        if bounds.is_positive() {
            a.bounds = Some(bounds)
        }
        // Closed paths that span the device make up its silhouette. The others
        // are seams, buttons and logos.
        let body: Vec<_> = a
            .shell
            .iter()
            .filter(|path| {
                path.len() > 3
                    && path[0].distance(path[path.len() - 1]) < 24.
                    && Rect::from_points(path).width() > bounds.width() * 0.6
            })
            .map(|path| Area::new(vec![path.clone()], true))
            .collect();
        // A keyboard and its wrist rest are two parts. Other outlines close
        // only around one part, and filling just that looks wrong.
        let filled: f32 = body.iter().map(Area::size).sum();
        if spanned(&body) > bounds.height() * 0.8 && filled > bounds.area() * 0.4 {
            a.body = body;
        }
        a
    }
    // One shell can serve ANSI, ISO and JIS boards with different Enter
    // positions. Only shape the tall key on the layout with an overlap.
    fn enter(&self, map: &Layout) -> Option<(u16, Area)> {
        let key = map
            .visible()
            .find(|c| c.key == Some(0x28) && c.bounds[3] > c.bounds[2])?;
        if self.light.contains_key(&key.id) {
            return None;
        }
        let [x, y, w, h] = key.bounds.map(f32::from);
        let rect = Rect::from_center_size(pos2(x, y), vec2(w, h));
        let corner = map.visible().find_map(|c| {
            let [cx, cy, cw, ch] = c.bounds.map(f32::from);
            let adjacent = Rect::from_center_size(pos2(cx, cy), vec2(cw, ch));
            (c.key.is_some()
                && cx < rect.left()
                && cy > y
                && rect.intersects(adjacent)
                && adjacent.right() < x
                && adjacent.top() >= y
                && cy < rect.bottom())
            .then(|| adjacent.right_top())
        })?;
        let rings = if let Some(area) = self.hits.get(&key.id) {
            area.rings.clone()
        } else {
            // Continue the gap between rows around the inner corner.
            let gap = (corner.y - y) * 2.;
            let inset = (corner.x + gap).min(x);
            vec![vec![
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                pos2(inset, rect.bottom()),
                pos2(inset, corner.y - gap),
                pos2(rect.left(), corner.y - gap),
                rect.left_top(),
            ]]
        };
        Some((key.id, Area::new(rings, true)))
    }
}

pub(super) struct Drawing<'a> {
    base: &'a Art,
    enter: Option<(u16, Area)>,
    media_buttons: Option<u16>,
    rectangular_handles: Vec<u16>,
}
impl Drawing<'_> {
    fn light(&self, id: u16) -> Option<&Area> {
        match &self.enter {
            Some((key, area)) if *key == id => Some(area),
            _ => self.base.light.get(&id),
        }
    }
    // A shared media light can outline two or three separate round
    // buttons. Their faces are selectable even though only the rims
    // light up. Keep the gap between the buttons and any explicit
    // selection geometry intact.
    fn button_face(&self, id: u16, area: &Area, p: Pos2) -> bool {
        self.media_buttons == Some(id)
            && area.bounds.contains(p)
            && area
                .rings
                .iter()
                .any(|path| crate::ui::plates::inside_cap(path, p))
    }
    // Side strips and keyboard zones can have thin handles outside the
    // lit rectangle. They supplement the painted target. Preserve
    // nonrectangular keys, logos, rims and their cutouts.
    fn rectangle(&self, id: u16) -> bool {
        !self.base.hits.contains_key(&id) || self.rectangular_handles.contains(&id)
    }
    pub fn on_light(&self, id: u16, rect: Rect, at: Pos2, view: View) -> bool {
        if let Some(area) = self.light(id) {
            let p = view.local(at);
            area.contains(p) || self.button_face(id, area, p)
        } else {
            rect.contains(at) && self.rectangle(id)
        }
    }
    pub fn hit(&self, id: u16, rect: Rect, at: Pos2, view: View) -> bool {
        self.on_light(id, rect, at, view)
            || self
                .base
                .hits
                .get(&id)
                .is_some_and(|area| area.contains(view.local(at)))
    }
    // A marquee lies inside a contour only if there is no boundary
    // inside it, including the edge of any cutout.
    pub fn covers(&self, id: u16, rect: Rect, marquee: Rect, view: View) -> bool {
        let light = self.light(id);
        if light.is_none() && rect.contains_rect(marquee) && self.rectangle(id) {
            return true;
        }
        let r = Rect::from_two_pos(view.local(marquee.min), view.local(marquee.max));
        light.is_some_and(|area| {
            (area.contains(r.center()) || self.button_face(id, area, r.center()))
                && !area.boundary(r)
        }) || self
            .base
            .hits
            .get(&id)
            .is_some_and(|area| area.contains(r.center()) && !area.boundary(r))
    }
    // Preserve a thin light crossed by the middle of a drag, including
    // a hollow contour whose corners all miss the selection. A larger
    // fallback rectangle entirely behind the chosen cell has no exposed
    // edge inside the marquee.
    pub fn crosses(&self, id: u16, rect: Rect, marquee: Rect, view: View) -> bool {
        match self.light(id) {
            Some(area) => area.intersects(Rect::from_two_pos(
                view.local(marquee.min),
                view.local(marquee.max),
            )),
            None => rect.intersects(marquee) && !rect.contains_rect(marquee) && self.rectangle(id),
        }
    }
    pub fn intersects(&self, id: u16, rect: Rect, marquee: Rect, view: View) -> bool {
        let light = self.light(id);
        let handle = self.base.hits.get(&id);
        if light.is_none() && rect.intersects(marquee) && self.rectangle(id) {
            return true;
        }
        if light.is_none() && handle.is_none() {
            return false;
        }
        let r = Rect::from_two_pos(view.local(marquee.min), view.local(marquee.max));
        light.is_some_and(|area| area.intersects(r) || self.button_face(id, area, r.center()))
            || handle.is_some_and(|area| area.intersects(r))
    }
    pub fn bounds(&self) -> Option<Rect> {
        self.base.bounds
    }
    /// This light has its own contour instead of a plain rectangle.
    pub fn shaped(&self, id: u16) -> bool {
        self.base.light.contains_key(&id)
    }
    /// Fill the silhouette. False when the outline doesn't enclose the device.
    pub fn fill(&self, p: &Painter, v: View, color: Color32) -> bool {
        for area in &self.base.body {
            area.fill(p, v, color);
        }
        !self.base.body.is_empty()
    }
    pub fn outline(&self, p: &Painter, v: View) {
        for path in &self.base.shell {
            p.add(Shape::line(
                path.iter().map(|&b| v.point(b)).collect(),
                Stroke::new(1., Color32::from_gray(98)),
            ));
        }
    }
    pub fn draw(&self, p: &Painter, id: u16, v: View, color: Color32, stroke: Stroke) -> bool {
        let Some(shape) = self.light(id) else {
            return false;
        };
        shape.fill(p, v, color);
        let stroke = if stroke == Stroke::NONE {
            Stroke::new(0.68, color)
        } else {
            stroke
        };
        for path in &shape.rings {
            p.add(Shape::line(
                path.iter().map(|&b| v.point(b)).collect(),
                stroke,
            ));
        }
        true
    }
}
#[derive(Clone, Copy)]
pub(super) struct View {
    origin: Pos2,
    pub scale: f32,
    pub turn: Orientation,
}
impl View {
    pub fn centered(center: Pos2, bounds: Rect, scale: f32, turn: Orientation) -> Self {
        let p = bounds.center();
        let [x, y] = turn.vector([p.x, p.y]);
        Self {
            origin: center - vec2(x, y) * scale,
            scale,
            turn,
        }
    }
    pub fn point(self, p: Pos2) -> Pos2 {
        let [x, y] = self.turn.vector([p.x, p.y]);
        self.origin + vec2(x, y) * self.scale
    }
    pub fn local(self, p: Pos2) -> Pos2 {
        let local = (p - self.origin) / self.scale;
        let [x, y] = self.turn.inverse().vector([local.x, local.y]);
        pos2(x, y)
    }
}

type Bundle = Vec<(&'static [u8], OnceLock<Art>)>;
static SETS: LazyLock<Bundle> = LazyLock::new(|| {
    let mut data = include_bytes!(concat!(env!("OUT_DIR"), "/contours.bin")).as_slice();
    let mut shapes = Vec::new();
    while !data.is_empty() {
        let (length, rest) = data.split_at(4);
        let (shape, tail) = rest.split_at(u32::from_le_bytes(length.try_into().unwrap()) as usize);
        shapes.push((shape, OnceLock::new()));
        data = tail;
    }
    shapes
});
fn get(set: usize) -> &'static Art {
    let (raw, value) = &SETS[set];
    value.get_or_init(|| {
        let data = snap::raw::Decoder::new()
            .decompress_vec(raw)
            .expect("Invalid compressed lighting contour");
        Art::parse(std::str::from_utf8(&data).expect("Invalid lighting contour"))
    })
}
pub(super) fn for_layout(map: &Layout) -> Drawing<'static> {
    let base = get(map.outline);
    Drawing {
        base,
        enter: base.enter(map),
        rectangular_handles: map
            .visible()
            .filter_map(|c| {
                (((c.groups & (1 << 8) != 0 && c.key.is_none())
                    || (map.rows == 1 && c.key.is_some()))
                    && !base.light.contains_key(&c.id)
                    && base.hits.contains_key(&c.id))
                .then_some(c.id)
            })
            .collect(),
        media_buttons: base.light.iter().find_map(|(&id, area)| {
            (area.rings.len() >= 4
                && !base.hits.contains_key(&id)
                && map
                    .visible()
                    .any(|c| c.id == id && c.groups & (1 << 7) != 0))
            .then_some(id)
        }),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::layout;
    #[test]
    fn every_light_contour_matches_a_cell_and_has_a_fill() {
        for id in layout::design::models() {
            for (_, map) in layout::design::variants(id) {
                let art = get(map.outline);
                for (n, a) in &art.light {
                    assert!(map.cells.iter().any(|p| p.id == *n));
                    assert!(!a.strips.is_empty(), "blank {id} light {n}");
                }
                for n in art.hits.keys() {
                    assert!(map.cells.iter().any(|p| p.id == *n));
                }
            }
        }
    }
    #[test]
    fn a_device_is_filled_only_inside_its_own_outline() {
        // The first Firefly has no outline.
        for (model, filled) in [(0x226, true), (0xaa, true), (0xc08, true), (0xc00, false)] {
            let (_, map) = layout::design::variants(model).next().unwrap();
            assert_eq!(!get(map.outline).body.is_empty(), filled, "{model:04X}");
        }
    }
    #[test]
    fn a_filled_body_covers_nearly_the_whole_device() {
        // Their outline closes only around a part.
        for model in [
            0x78, 0x91, 0x7a, 0x65, 0x0f1d, 0x0f6a, 0x0f12, 0x0f28, 0x0f35,
        ] {
            let (_, map) = layout::design::variants(model).next().unwrap();
            assert!(get(map.outline).body.is_empty(), "{model:04X}");
        }
        let mut filled = 0;
        for model in layout::design::models() {
            for (_, map) in layout::design::variants(model) {
                let art = get(map.outline);
                let Some(bounds) = art.bounds.filter(|_| !art.body.is_empty()) else {
                    continue;
                };
                filled += 1;
                // At most heights some of the width is filled.
                let covered = (0..50).filter(|i| {
                    let y = bounds.top() + bounds.height() * (*i as f32 + 0.5) / 50.;
                    art.body.iter().any(|part| {
                        let inside = |s: &&[Pos2; 4]| s[0].y <= y && y < s[2].y;
                        let width = |s: &[Pos2; 4]| (s[1].x - s[0].x).max(s[2].x - s[3].x);
                        let strips = part.strips.iter().filter(inside);
                        strips.map(width).sum::<f32>() > bounds.width() * 0.3
                    })
                });
                let covered = covered.count();
                assert!(covered >= 34, "{model:04X}: {covered} of 50");
            }
        }
        assert!(filled > 200, "{filled}");
    }
    #[test]
    fn regional_enter_keys_leave_the_lower_left_corner_to_their_neighbor() {
        for (model, edition, enter) in [
            (0x21e, 3, 0x30f),
            (0x21e, 12, 0x30f),
            (0x221, 12, 0x30f),
            (0x25d, 3, 0x30f),
            (0x25d, 12, 0x30f),
            (0x25e, 3, 0x30e),
            (0x25e, 6, 0x30e),
            (0x25e, 12, 0x20d),
            (0x25e, 17, 0x30e),
            (0x2ea, 3, 0x30e),
            (0x2ea, 12, 0x20e),
        ] {
            let map = layout::design::find(model, edition).unwrap();
            let cell = map.visible().find(|c| c.id == enter).unwrap();
            // On the Cynosa V2 the diagram swaps the two hit boxes.
            // The physical Enter key in LedInputMap drives row 3, col 14.
            assert_eq!(cell.key, Some(0x28));
            if map.preview_only() {
                assert!(cell.leds.is_empty());
            } else {
                assert_eq!(cell.leds, [0x6e]);
            }
            let [x, y, w, h] = cell.bounds.map(f32::from);
            let top = pos2(x - w * 0.45, y - h * 0.25);
            let bottom = top + vec2(0., h * 0.5);
            let shape = &get(map.outline).light[&enter];
            assert!(shape.contains(top));
            assert!(!shape.contains(bottom));
            assert!(shape.contains(pos2(x, bottom.y)));
        }
    }

    #[test]
    fn rotated_enter_selection_and_fill_respect_the_neighboring_key() {
        let mut checked = 0;
        for id in layout::design::models() {
            for (edition, map) in layout::design::variants(id) {
                let art = for_layout(map);
                for cell in map.visible().filter(|c| c.key == Some(0x28)) {
                    let [x, y, w, h] = cell.bounds.map(f32::from);
                    if w >= h {
                        assert!(art.enter.as_ref().is_none_or(|(k, _)| *k != cell.id));
                        continue;
                    }
                    let top = pos2(x - w * 0.45, y - h * 0.25);
                    let bottom = top + vec2(0., h * 0.5);
                    if !map.visible().any(|other| {
                        let [x, y, w, h] = other.bounds.map(f32::from);
                        other.id != cell.id
                            && other.key.is_some()
                            && Rect::from_center_size(pos2(x, y), vec2(w, h)).contains(bottom)
                    }) {
                        continue;
                    }
                    let desc = format!("{id:04X}.{edition}");
                    let area = art.light(cell.id).expect(&desc);
                    assert!(!area.strips.is_empty(), "{desc}");
                    assert!(area.contains(top), "{desc}");
                    assert!(!area.contains(bottom), "{desc}");
                    assert!(area.contains(pos2(x, bottom.y)), "{desc}");
                    for turn in Orientation::ALL {
                        for scale in [0.08, 0.36] {
                            let v = View {
                                origin: pos2(80., 70.),
                                scale,
                                turn,
                            };
                            let select =
                                |pt| Rect::from_center_size(v.point(pt), Vec2::splat(scale * 10.));
                            assert!(art.hit(cell.id, Rect::NOTHING, v.point(top), v), "{desc}");
                            assert!(
                                !art.hit(cell.id, Rect::EVERYTHING, v.point(bottom), v),
                                "{desc}"
                            );
                            assert!(
                                art.intersects(cell.id, Rect::NOTHING, select(top), v),
                                "{desc}"
                            );
                            assert!(
                                !art.intersects(cell.id, Rect::EVERYTHING, select(bottom), v),
                                "{desc}"
                            );
                        }
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked >= 300, "only {checked} regional key mappings");
    }

    #[test]
    fn grouped_media_buttons_select_their_centers_without_filling_the_gap() {
        let mut checked = 0;
        for model in layout::models() {
            for (id, map) in layout::variants(model) {
                let art = for_layout(map);
                let Some(media) = art.media_buttons else {
                    continue;
                };
                let area = art.light(media).unwrap();
                let mut centers = Vec::new();
                for rim in &area.rings {
                    let r = Rect::from_points(rim);
                    if !centers.iter().any(|&p| r.contains(p)) {
                        centers.push(r.center());
                    }
                }
                assert!(centers.len() >= 2, "{model:04X}.{id}");
                centers.sort_by(|a, b| a.x.total_cmp(&b.x));
                for turn in Orientation::ALL {
                    let v = View::centered(pos2(160., 60.), area.bounds, 0.14, turn);
                    for &pt in &centers {
                        let p = v.point(pt);
                        let click = Rect::from_center_size(p, Vec2::splat(1.));
                        assert!(!area.contains(pt), "{model:04X}.{id}");
                        assert!(art.hit(media, Rect::NOTHING, p, v));
                        assert!(art.intersects(media, Rect::NOTHING, click, v));
                    }
                    for pair in centers.windows(2) {
                        let gap = v.point(pair[0].lerp(pair[1], 0.5));
                        assert!(
                            !art.hit(media, Rect::EVERYTHING, gap, v),
                            "{model:04X}.{id}"
                        );
                    }
                }
                checked += 1;
            }
        }
        assert!(checked >= 60, "checked {checked} media selectors");
    }

    #[test]
    fn media_rims_and_microphone_lights_match_their_own_selectors() {
        for model in [0x028d, 0x0266, 0x056f] {
            for (id, map) in layout::design::variants(model) {
                let drawing = for_layout(map);
                let lights: &[(u16, u16, u16)] = match (model, id) {
                    // Visual ID, horizontal centre and existing LED address.
                    (0x028d, _) => &[
                        (0x115, 3416, 19),
                        (0x116, 3584, 20),
                        (0x117, 3743, 21),
                        (0x118, 3907, 22),
                    ],
                    (0x0266, 12) => {
                        assert_eq!(drawing.media_buttons, Some(0x14));
                        assert_eq!(
                            map.visible().find(|c| c.id == 0x14).unwrap().leds,
                            [18, 19, 20]
                        );
                        &[(0x16, 3985, 21)]
                    }
                    (0x056f, 0) => &[(3, 1069, 7), (6, 1782, 8), (9, 2494, 9)],
                    _ => continue,
                };
                for &(led, x, wire) in lights {
                    let cell = map.visible().find(|c| c.id == led).unwrap();
                    let point = pos2(x as f32, f32::from(cell.bounds[1]));
                    let light = drawing.light(led).unwrap();
                    let desc = format!("{model:04X}.{id} {led:X}");
                    assert!(light.bounds.center().distance(point) < 1.5, "{desc}");
                    assert!(cell.bounds[0].abs_diff(x) <= 1, "{desc}");
                    assert_eq!(cell.leds, [wire], "{desc}");
                    for turn in Orientation::ALL {
                        let view =
                            View::centered(pos2(160., 60.), drawing.bounds().unwrap(), 0.08, turn);
                        let at = view.point(point);
                        let box_at = Rect::from_center_size(at, Vec2::splat(3.));
                        // Some keyboards also provide a large external
                        // handle for the corner strip. Check the button
                        // shapes against the other buttons here.
                        for &other in drawing.base.light.keys().filter(|&&other| match model {
                            0x0266 => matches!(other, 0x14 | 0x16),
                            0x028d => (0x115..=0x118).contains(&other),
                            _ => true,
                        }) {
                            assert_eq!(
                                drawing.hit(other, Rect::NOTHING, at, view),
                                other == led,
                                "{desc} {other:X}"
                            );
                            assert_eq!(
                                drawing.intersects(other, Rect::NOTHING, box_at, view),
                                other == led,
                                "{desc} {other:X}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn signature_edition_can_select_a_single_volume_ring_by_its_center() {
        for edition in [1, 3, 4, 6, 8, 9, 12] {
            let map = layout::design::find(0x02d8, edition).unwrap();
            let art = for_layout(map);
            let [x, y, w, _] = map
                .visible()
                .find(|c| c.id == 0x11)
                .unwrap()
                .bounds
                .map(f32::from);
            let center = pos2(x, y);
            let light = art.light(0x11).unwrap();
            assert!(!light.contains(center));
            assert!(light.contains(center + vec2(w * 0.48, 0.)));
            for turn in Orientation::ALL {
                let v = View::centered(pos2(210., 50.), art.bounds().unwrap(), 0.1, turn);
                assert!(art.hit(0x11, Rect::NOTHING, v.point(center), v));
                assert!(!art.hit(0x10, Rect::EVERYTHING, v.point(center), v));
            }
        }
    }

    #[test]
    fn marquee_can_cross_a_slanted_edge_or_miss_its_corner() {
        let triangle = Area::new(vec![vec![pos2(0., 5.), pos2(0., 0.), pos2(5., 0.)]], false);
        let crossing = Rect::from_two_pos(pos2(2., 2.), pos2(4., 4.));
        assert!(!triangle.contains(crossing.center()));
        assert!(triangle.intersects(crossing));
        assert!(!triangle.intersects(crossing.translate(vec2(0., 1.2))));
    }

    #[test]
    fn hollow_selection_keeps_its_hole_at_arbitrary_zoom() {
        let base = Art::parse("+1:0.0,8.0,8.8,0.8,0.0;2.2,6.2,6.6,2.6,2.2");
        let a = Drawing {
            base: &base,
            enter: None,
            media_buttons: None,
            rectangular_handles: Vec::new(),
        };
        let v = View {
            origin: pos2(20., 10.),
            scale: 4.,
            turn: Orientation::Upright,
        };
        assert!(a.hit(1, Rect::NOTHING, pos2(24., 14.), v));
        assert!(!a.hit(1, Rect::EVERYTHING, pos2(36., 26.), v));
        for turn in Orientation::ALL {
            let v = View::centered(pos2(60., 50.), a.bounds().unwrap(), 3.5, turn);
            assert_eq!(v.point(pos2(4., 4.)), pos2(60., 50.));
            assert!(a.hit(1, Rect::NOTHING, v.point(pos2(1., 1.)), v));
            assert!(!a.hit(1, Rect::EVERYTHING, v.point(pos2(4., 4.)), v));
            let hole = Rect::from_center_size(v.point(pos2(4., 4.)), Vec2::splat(8.));
            assert!(!a.intersects(1, Rect::EVERYTHING, hole, v));
            assert!(a.intersects(1, Rect::NOTHING, hole.expand(5.), v));
        }
    }
}

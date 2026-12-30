//! Native drawing and hit testing for non-rectangular lights. Contours are
//! in the same normalized coordinates as the matrix, including bezels.
use super::*;
use crate::studio::Orientation;
use std::sync::{LazyLock, OnceLock};

type Path = Vec<Pos2>;
#[derive(Default)]
pub(super) struct Art {
    shell: Vec<Path>,
    light: BTreeMap<u16, Area>,
    hits: BTreeMap<u16, Area>,
    pub bounds: Option<Rect>,
}
#[derive(Default)]
struct Area {
    rings: Vec<Path>,
    strips: Vec<[Pos2; 4]>,
}
impl Area {
    fn contains(&self, p: Pos2) -> bool {
        self.rings
            .iter()
            .filter(|line| crate::ui::plates::inside_cap(line, p))
            .count()
            % 2
            == 1
    }
    fn new(rings: Vec<Path>, fill: bool) -> Self {
        let mut strips = Vec::new();
        if fill {
            // Horizontal strips handle concave shapes, disjoint pieces
            // and interior cutouts. Build once when a map is first opened.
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
        Self { rings, strips }
    }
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
        a
    }
    pub fn hit(&self, id: u16, rect: Rect, at: Pos2, view: View) -> bool {
        if let Some(area) = self.hits.get(&id).or_else(|| self.light.get(&id)) {
            area.contains(view.local(at))
        } else {
            rect.contains(at)
        }
    }
    pub fn outline(&self, p: &Painter, v: View) {
        for path in &self.shell {
            p.add(Shape::line(
                path.iter().map(|&b| v.point(b)).collect(),
                Stroke::new(1., Color32::from_gray(98)),
            ));
        }
    }
    pub fn draw(&self, p: &Painter, id: u16, v: View, color: Color32, stroke: Stroke) -> bool {
        let Some(shape) = self.light.get(&id) else {
            return false;
        };
        let mut mesh = Mesh::default();
        for strip in &shape.strips {
            let n = mesh.vertices.len() as u32;
            for &q in strip {
                mesh.colored_vertex(v.point(q), color);
            }
            mesh.indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        p.add(Shape::mesh(mesh));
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
pub(super) fn get(set: usize) -> &'static Art {
    let (raw, value) = &SETS[set];
    value.get_or_init(|| {
        let data = snap::raw::Decoder::new()
            .decompress_vec(raw)
            .expect("Invalid compressed lighting contour");
        Art::parse(std::str::from_utf8(&data).expect("Invalid lighting contour"))
    })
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
    fn regional_enter_keys_leave_the_lower_left_corner_to_their_neighbor() {
        for (model, edition, enter) in [
            (0x21e, 3, 0x30f),
            (0x25d, 3, 0x30f),
            (0x25e, 3, 0x30e),
            (0x25e, 6, 0x30e),
            (0x25e, 12, 0x20d),
            (0x25e, 17, 0x30e),
            (0x2ea, 3, 0x30e),
            (0x2ea, 12, 0x20e),
        ] {
            let map = layout::find(model, edition).unwrap();
            let cell = map.visible().find(|c| c.id == enter).unwrap();
            // On the Cynosa V2 the diagram swaps the two hit boxes.
            // The physical Enter key in LedInputMap drives row 3, col 14.
            assert_eq!(cell.key, Some(0x28));
            assert_eq!(cell.leds, [0x6e]);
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
    fn hollow_selection_keeps_its_hole_at_arbitrary_zoom() {
        let a = Art::parse("+1:0.0,8.0,8.8,0.8,0.0;2.2,6.2,6.6,2.6,2.2");
        let v = View {
            origin: pos2(20., 10.),
            scale: 4.,
            turn: Orientation::Upright,
        };
        assert!(a.hit(1, Rect::NOTHING, pos2(24., 14.), v));
        assert!(!a.hit(1, Rect::EVERYTHING, pos2(36., 26.), v));
        for turn in Orientation::ALL {
            let v = View::centered(pos2(60., 50.), a.bounds.unwrap(), 3.5, turn);
            assert_eq!(v.point(pos2(4., 4.)), pos2(60., 50.));
            assert!(a.hit(1, Rect::NOTHING, v.point(pos2(1., 1.)), v));
            assert!(!a.hit(1, Rect::EVERYTHING, v.point(pos2(4., 4.)), v));
        }
    }
}

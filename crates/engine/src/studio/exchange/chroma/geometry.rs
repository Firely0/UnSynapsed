//! Normalize the whole source canvas together. Source device coordinates
//! are upper-left corners. The Studio Move tool uses centered rectangles.
//! No imported rotation affects LED addresses, row/column IDs or key codes.
use super::*;
use ambient::Placement;

#[cfg(test)]
mod tests;

pub(super) const CENTER_NOTE: &str = "Set the effect center on the device canvas.";

fn scalar(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn turn(angle: f64, notes: &mut BTreeSet<String>) -> Orientation {
    if angle.is_finite() && angle % 90. == 0. {
        return Orientation::ALL[(angle.rem_euclid(360.) / 90.) as usize];
    }
    notes.insert("Review the direction on rotated devices.".into());
    Orientation::Upright
}

fn pair(value: &Value, names: [&str; 2], scale: f64) -> Option<[i32; 2]> {
    let axis = |name: &str| {
        let x = scalar(&value[name])? * scale;
        (x.abs() <= 100_000.).then(|| x.round() as i32)
    };
    Some([axis(names[0])?, axis(names[1])?])
}

/// Prefer the precise canvas point to a legacy grid coordinate. Never
/// combine axes from different layers or different coordinate systems.
pub(super) fn center(
    params: &Value,
    parent: &Value,
    notes: &mut BTreeSet<String>,
) -> Option<[i32; 2]> {
    for value in [params, parent] {
        for (names, scale) in [
            (["centerPointX2", "centerPointY2"], 1.),
            (["centerPointX", "centerPointY"], 40.),
        ] {
            if names.iter().any(|&name| !value[name].is_null()) {
                let point = pair(value, names, scale);
                if point.is_none() {
                    notes.insert(CENTER_NOTE.into());
                }
                return point;
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    pub key: u16,
    pub origin: Option<[i32; 2]>,
    size: [u16; 2],
    orientation: Orientation,
}

impl Source {
    pub(super) fn new(
        key: u16,
        origin: Option<[i32; 2]>,
        map: &layout::Layout,
        orientation: Orientation,
    ) -> Self {
        let size = map.size.map(|n| {
            ((u64::from(n) * u64::from(map.design_size) + 2048) / 4096).clamp(1, 65535) as u16
        });
        Self {
            key,
            origin,
            size: orientation.size(size),
            orientation,
        }
    }
    pub(super) fn json(
        key: u16,
        v: &Value,
        map: &layout::Layout,
        notes: &mut BTreeSet<String>,
    ) -> Self {
        let angle = if v["orientation"].is_null() {
            0.
        } else {
            scalar(&v["orientation"]).unwrap_or(f64::NAN)
        };
        let origin = pair(v, ["x", "y"], 1.);
        if origin.is_none() && (!v["x"].is_null() || !v["y"].is_null()) {
            notes.insert("Invalid Studio device position".into());
        }
        let mut source = Self::new(key, origin, map, turn(angle, notes));
        // Studio 4 swaps its exposed width and height on a quarter turn
        // (main.0b34ec4f.js). Only rotate inferred sizes.
        if let Some(size) = pair(v, ["width", "height"], 1.)
            && size.iter().all(|n| (1..=65535).contains(n))
        {
            source.size = size.map(|n| n as u16);
        }
        source
    }
}

#[derive(Default)]
pub(super) struct Room {
    bounds: Option<([i32; 2], [i32; 2])>,
    pub active: bool,
}

impl Room {
    fn include(&mut self, point: [i32; 2]) {
        let (lo, hi) = self.bounds.get_or_insert((point, point));
        for axis in 0..2 {
            lo[axis] = lo[axis].min(point[axis]);
            hi[axis] = hi[axis].max(point[axis]);
        }
    }
    pub(super) fn device(&mut self, source: Source) {
        self.active |= source.orientation != Orientation::Upright;
        if let Some(origin) = source.origin {
            self.include(origin);
            self.include(std::array::from_fn(|i| {
                origin[i] + i32::from(source.size[i])
            }));
        }
    }
    pub(super) fn anchor(&mut self, point: [i32; 2]) {
        self.active = true;
        self.include(point);
    }
    pub(super) fn assign(
        &self,
        layer: &mut Layer,
        source: Source,
        anchor: Option<[i32; 2]>,
        notes: &mut BTreeSet<String>,
    ) {
        if anchor.is_some() && source.origin.is_none() {
            notes.insert(CENTER_NOTE.into());
        }
        if !self.active {
            return;
        }
        let placement = source.origin.map(|origin| {
            let (lo, hi) = self.bounds.expect("positioned device included in room");
            let scale = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(2000);
            let normalize = |p: [i32; 2], size: [u16; 2]| {
                std::array::from_fn(|i| {
                    let n = 2 * p[i] + i32::from(size[i]) - lo[i] - hi[i];
                    ((n * 1000) / scale).clamp(-1000, 1000) as i16
                })
            };
            layer.motion.canvas_center = anchor.map(|p| normalize(p, [0; 2]));
            Placement {
                center: normalize(origin, source.size),
                extent: source
                    .size
                    .map(|n| ((i32::from(n) * 2000 + scale / 2) / scale).clamp(1, 2000) as u16),
            }
            .constrained()
        });
        layer.instance = Some(Instance {
            number: source.key,
            orientation: source.orientation,
            placement,
        });
    }
}

/// Retain one primary position per output for compatibility with existing
/// playback and ambient layouts. Number any extra drawings locally, without
/// saving source device identifiers, connection aliases or serial numbers.
pub(super) fn collapse(t: &mut Timeline) {
    let mut numbers = BTreeMap::<Output, BTreeMap<u16, u16>>::new();
    for l in &mut t.layers {
        let (Some(target), Some(i)) = (l.target, &mut l.instance) else {
            continue;
        };
        let seen = numbers.entry(target).or_default();
        let next = seen.len() as u16 + 1;
        i.number = *seen.entry(i.number).or_insert(next);
        if i.number == 1 {
            if i.orientation != Orientation::Upright {
                t.orientations.insert(target, i.orientation);
            }
            if let Some(p) = i.placement {
                t.positions.insert(target, p.center);
                t.extents.insert(target, p.extent);
            }
            l.instance = None;
        }
    }
}

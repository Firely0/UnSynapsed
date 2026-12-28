//! Live palette of the Ambient layer before blending. Exchange only eight
//! LED color averages with the editor. Never pass an image, a sample grid,
//! display coordinates, a stream handle or a permission to the UI.
use super::{Projection, Rgb, Tile};
use crate::{
    catalog::scenes::AmbientDisplay,
    studio::{Program, quick::Area},
};
use std::{
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const FRESH: Duration = Duration::from_millis(900);
const INTERVAL: Duration = Duration::from_millis(250);
const COUNT: usize = 8;

#[derive(Default)]
struct Data {
    requested: Option<Instant>,
    palette: Option<(Instant, [Rgb; COUNT])>,
}

/// Only the worker and its matching live run share this ephemeral handle.
#[derive(Clone, Default)]
pub struct Preview(Arc<Mutex<Data>>, Shape);

#[derive(Clone, Copy, Default)]
enum Shape {
    #[default]
    Strip,
    Upright,
    Matrix,
}
impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Preview").finish_non_exhaustive()
    }
}
impl PartialEq for Preview {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Preview {}

pub fn preview(program: &Program) -> Option<&Preview> {
    let Program::Layers(t) = program else {
        return None;
    };
    t.layers
        .iter()
        .filter(|l| l.enabled())
        .find_map(|l| l.projection.as_ref().map(|p| &p.preview))
}

/// Paint a schematic of the active arrangement. Coordinates come entirely
/// from the layout in the UI's copy of the program. Only the eight colors
/// used in the existing legend cross from the worker. Never stretch one
/// display's colors over another display or a newly edited region.
pub fn preview_lights(
    program: &Program,
    source: AmbientDisplay,
    mut paint: impl FnMut([f32; 4], Rgb),
) -> bool {
    let Program::Layers(t) = program else {
        return false;
    };
    let mut subscribed = false;
    for layer in &t.layers {
        let (Some((Area([x, y, right, bottom]), _)), Some(p)) =
            (layer.screen(), layer.projection.as_ref())
        else {
            continue;
        };
        if layer.ambient_display() != source || x >= right || y >= bottom {
            continue;
        }
        subscribed = true;
        let Some(colors) = p.preview.colors() else {
            continue;
        };
        let mut emit = |tile: Tile, color| {
            let [a, b, c, d] = tile.fractions();
            let left = |u| (f32::from(x) + f32::from(right - x) * u) / 100.;
            let top = |v| (f32::from(y) + f32::from(bottom - y) * v) / 100.;
            paint([left(a), top(b), left(c), top(d)], color);
        };
        if p.cells.is_empty() {
            emit(p.device, colors[0]);
        } else {
            for (tile, _) in p.cells.values() {
                emit(*tile, colors[p.preview.index(p.device, *tile)]);
            }
        }
    }
    subscribed
}

impl Preview {
    pub(super) fn for_layout(mut cells: impl Iterator<Item = Tile>) -> Self {
        let Some(Tile([x, y, right, bottom])) = cells.next() else {
            return Self::default();
        };
        // Use the LED bounds, not the desktop aspect ratio. Two rows on a
        // keyboard should be distinguishable even on a portrait monitor.
        let (mut across, mut down) = (false, false);
        for Tile([a, b, c, d]) in cells {
            across |= a >= right || c <= x;
            down |= b >= bottom || d <= y;
            if across && down {
                break;
            }
        }
        let shape = match (across, down) {
            (true, true) => Shape::Matrix,
            (false, true) => Shape::Upright,
            _ => Shape::Strip,
        };
        Self(Arc::default(), shape)
    }
    pub fn dimensions(&self) -> [usize; 2] {
        match self.1 {
            Shape::Strip => [COUNT, 1],
            Shape::Upright => [1, COUNT],
            Shape::Matrix => [4, 2],
        }
    }
    fn index(&self, Tile([x, y, r, b]): Tile, Tile([a, top, c, bottom]): Tile) -> usize {
        let [cols, rows] = self.dimensions();
        let axis = |sum: usize, start: usize, end: usize, n: usize| {
            (sum.saturating_sub(2 * start) * n / (2 * (end - start))).min(n - 1)
        };
        axis(a + c, x, r, cols) + cols * axis(top + bottom, y, b, rows)
    }

    /// Subscribe only while the user can see the preview. Touching this
    /// handle never requests a capture or starts a stopped effect.
    pub fn colors(&self) -> Option<[Rgb; COUNT]> {
        self.read(Instant::now())
    }
    fn read(&self, now: Instant) -> Option<[Rgb; COUNT]> {
        let mut data = self.0.try_lock().ok()?;
        data.requested = Some(now);
        if data
            .palette
            .is_some_and(|(t, _)| now.saturating_duration_since(t) > FRESH)
        {
            data.palette = None;
        }
        data.palette.map(|(_, colors)| colors)
    }
    pub(super) fn publish(&self, source: &Projection, now: Instant) {
        let Ok(mut data) = self.0.try_lock() else {
            return;
        };
        if data
            .requested
            .is_none_or(|t| now.saturating_duration_since(t) > FRESH)
        {
            data.palette = None;
            return;
        }
        if data
            .palette
            .is_some_and(|(t, _)| now.saturating_duration_since(t) < INTERVAL)
        {
            return;
        }
        let mut sum = [[0_u32; 3]; COUNT];
        let mut count = [0_u32; COUNT];
        for (tile, sample) in source.cells.values() {
            let index = self.index(source.device, *tile);
            count[index] += 1;
            for (dst, value) in sum[index].iter_mut().zip(sample.rgb()) {
                *dst += u32::from(value);
            }
        }
        let colors = std::array::from_fn(|i| match count[i] {
            0 => source.average.rgb(),
            n => sum[i].map(|v| ((v + n / 2) / n) as u8),
        });
        data.palette = Some((now, colors));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{
        ambient::{Grid, Rate, TILES, View, WIDTH},
        layout,
    };

    #[test]
    fn only_current_led_averages_reach_the_matching_visible_preview() {
        let map = layout::find(0x26c, 1).unwrap();
        let ui = Projection::new(View::WHOLE, map, true, Rate::FIVE);
        let other = Projection::new(View::WHOLE, map, true, Rate::FIVE);
        let mut worker = ui.clone();
        let image = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 2 {
                [234, 0, 21]
            } else {
                [0, 60, 95]
            }
        }));
        worker.apply(&image);
        assert!(ui.preview.colors().is_none());
        worker.apply(&image);
        let palette = ui.preview.colors().unwrap();
        assert_eq!(palette[0], [234, 0, 21]);
        assert_eq!(palette[COUNT - 1], [0, 60, 95]);
        assert!(other.preview.colors().is_none());
        assert!(!format!("{:?}", ui.preview).contains("234"));
        let now = Instant::now();
        assert!(ui.preview.read(now + Duration::from_secs(1)).is_none());
        let lock = ui.preview.0.lock().unwrap();
        worker.apply(&image);
        assert!(ui.preview.colors().is_none());
        drop(lock);
        worker
            .preview
            .publish(&worker, now + Duration::from_secs(4));
        assert!(ui.preview.read(now + Duration::from_secs(4)).is_none());
    }

    #[test]
    fn picker_draws_only_aggregated_lights_in_the_original_area_and_display() {
        use crate::studio::{Kind, Layer, Timeline, quick::Live};
        let map = layout::find(0x226, 1).unwrap();
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.quick = Some(Live {
            screen: Some(Area([25, 5, 75, 90])),
            random: false,
            argb_fps: None,
            rate: Rate::FIVE,
        });
        layer.projection = Some(Projection::new(View::WHOLE, map, true, Rate::FIVE));
        let mut worker = layer.projection.clone().unwrap();
        let mut program = Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        });
        let display = AmbientDisplay::Default;
        let other = AmbientDisplay::Wayland {
            remember: false,
            stop_on_idle: true,
        };
        assert!(!preview_lights(&program, other, |_, _| panic!()));
        assert!(preview_lights(&program, display, |_, _| panic!()));
        worker.apply(&Grid(std::array::from_fn(|i| {
            if i < TILES / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            }
        })));
        let mut count = 0;
        let mut colors = std::collections::BTreeSet::new();
        assert!(preview_lights(
            &program,
            display,
            |[x, y, right, bottom], c| {
                assert!(0.25 <= x && x < right && right <= 0.75);
                assert!(0.05 <= y && y < bottom && bottom <= 0.9);
                count += 1;
                colors.insert(c);
            }
        ));
        assert_eq!(count, map.visible().count());
        assert!((2..=COUNT).contains(&colors.len()));
        assert!(colors.iter().any(|c| c[0] > c[2]));
        assert!(colors.iter().any(|c| c[2] > c[0]));
        assert!(!preview_lights(&program, other, |_, _| panic!()));
        let Program::Layers(t) = &mut program else {
            unreachable!()
        };
        t.layers[0].visible = false;
        assert!(!preview_lights(&program, display, |_, _| panic!()));
    }
}

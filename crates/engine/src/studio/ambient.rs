//! Live Ambient geometry. Only a device's checked layout supplies cell
//! coordinates. The arrangement shifts those boxes, never their LED IDs.
//! Presets retain geometry and editing choices. Capture requires explicit Start.
mod arrangement;
pub(crate) mod native;
mod preview;
mod tone;
use super::{Output, Rgb, layout::Layout};
use anyhow::{Result, ensure};
pub(super) use arrangement::validate_arrangement;
pub use arrangement::{Extents, Placement, default_extent};
pub use preview::{Preview, preview, preview_lights};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
pub use tone::Tuning;
use tone::{Filter, Sample};

/// Editor defaults, never an instruction to share a screen. No permission,
/// monitor identity, live device selection, frame, or desktop identifier can
/// enter or leave a saved timeline through this type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub region: [u8; 4],
    pub spatial: bool,
    pub rate: Rate,
    pub tuning: Tuning,
    pub overlay: Option<(super::Blend, u8)>,
}

impl Preset {
    pub(super) fn validate(self) -> Result<()> {
        super::quick::Area(self.region).rect(100, 100)?;
        self.tuning.validate()?;
        ensure!(
            self.overlay
                .is_none_or(|(_, opacity)| (1..=100).contains(&opacity)),
            "Check the timeline brightness, layer count and Ambient opacity."
        );
        Ok(())
    }
}

/// Upper bounds. The lighting worker can skip a sample or run more slowly
/// when profile checks and USB transfers need the time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Rate {
    Two,
    #[default]
    Five,
    Ten,
}
impl Rate {
    pub const ALL: [Self; 3] = [Self::Two, Self::Five, Self::Ten];

    pub fn from_fps(fps: i32) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|r| r.fps() as i32 == fps)
            .ok_or_else(|| anyhow::anyhow!("Invalid lighting frame rate"))
    }

    pub fn fps(self) -> u32 {
        match self {
            Self::Two => 2,
            Self::Five => 5,
            Self::Ten => 10,
        }
    }
    pub(crate) fn interval(self) -> Duration {
        Duration::from_millis(u64::from(1000 / self.fps()))
    }
}

/// Shared defaults for the Arrange tool and the live lighting selection.
pub fn origins(
    devices: &BTreeSet<Output>,
    positions: &BTreeMap<Output, [i16; 2]>,
) -> BTreeMap<Output, [i16; 2]> {
    let cols = devices.len().clamp(1, 4);
    let rows = devices.len().div_ceil(cols);
    let axis = |i: usize, n: usize| (((i as f32 + 0.5) / n as f32 - 0.5) * 2000.) as i16;
    devices
        .iter()
        .enumerate()
        .map(|(i, &out)| {
            (
                out,
                positions
                    .get(&out)
                    .copied()
                    .unwrap_or_else(|| [axis(i % cols, cols), axis(i / cols, rows)]),
            )
        })
        .collect()
}

pub(crate) const WIDTH: usize = 40;
pub(crate) const HEIGHT: usize = 24;
pub(crate) const TILES: usize = WIDTH * HEIGHT;

/// One transient downsample of the selected area, shared for one device
/// group. Retain only each LED's output color between lighting ticks.
pub(crate) struct Grid(pub(crate) [Rgb; TILES]);

mod footprint;
pub(crate) use footprint::{Detail, Tile};

#[derive(Clone, Copy)]
pub(crate) struct View {
    origin: [i64; 2],
    size: [i64; 2],
    union: [i64; 2],
}
impl View {
    pub(crate) const WHOLE: Self = Self {
        origin: [0, 0],
        size: [1, 1],
        union: [1, 1],
    };

    pub(crate) fn arrange(
        items: &BTreeMap<Output, ([i16; 2], [u16; 2])>,
    ) -> Result<BTreeMap<Output, Self>> {
        Self::arrange_sized(items, &Extents::new(), items.len())
    }

    pub(crate) fn arrange_sized(
        items: &BTreeMap<Output, ([i16; 2], [u16; 2])>,
        sizes: &Extents,
        canvas_count: usize,
    ) -> Result<BTreeMap<Output, Self>> {
        ensure!(
            !items.is_empty()
                && (items.len()..=512).contains(&canvas_count)
                && sizes.keys().all(|k| items.contains_key(k)),
            "Invalid Studio device position"
        );
        let mut views = BTreeMap::new();
        let mut min = [i64::MAX; 2];
        let mut max = [i64::MIN; 2];
        for (&out, &(center, size)) in items {
            ensure!(
                center.iter().all(|n| (-1000..=1000).contains(n)) && !size.contains(&0),
                "Invalid Studio device position"
            );
            let size = if let Some(&extent) = sizes.get(&out) {
                ensure!(
                    Placement { center, extent }.valid(),
                    "Invalid Studio device position"
                );
                extent
            } else {
                // Filtering the selected targets must not resize their neighbors.
                default_extent(size, canvas_count)
            }
            .map(i64::from);
            let origin = std::array::from_fn(|k| i64::from(center[k]) - size[k] / 2);
            for k in 0..2 {
                min[k] = min[k].min(origin[k]);
                max[k] = max[k].max(origin[k] + size[k]);
            }
            views.insert(
                out,
                Self {
                    origin,
                    size,
                    union: [0; 2],
                },
            );
        }
        for v in views.values_mut() {
            for k in 0..2 {
                v.origin[k] -= min[k];
                v.union[k] = max[k] - min[k];
            }
        }
        Ok(views)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Projection {
    pub(crate) rate: Rate,
    device: Tile,
    preview: Preview,
    filter: Box<Filter>,
    average: Sample,
    cells: BTreeMap<u16, (Tile, Sample)>,
    #[cfg(target_os = "linux")]
    pub(crate) footprints: std::sync::Arc<[Tile]>,
    #[cfg(target_os = "linux")]
    pub(crate) scanlines: native::Scanlines,
}
impl super::Timeline {
    /// Dedicated mouse and dock outputs have only the live zone selector.
    /// Require one temporary whole-device projection and no other sensors.
    pub(super) fn zone_capture(&self, dock: bool) -> bool {
        let target = if dock { Output::Dock } else { Output::Mouse };
        let mut selected = false;
        if self.level == 0 {
            return false;
        }
        for l in self.layers.iter().filter(|l| l.enabled()) {
            if l.pixels.is_some()
                || l.target.is_some_and(|o| o != target)
                || matches!(l.kind, super::Kind::Audio | super::Kind::Reactive)
            {
                return false;
            }
            if let Some(quick) = l.quick {
                if selected
                    || l.kind != super::Kind::Static
                    || quick.random
                    || l.target != Some(target)
                    || !l.mask.is_empty()
                    || l.opacity == 0
                    || l.start != 0
                    || l.end != self.length
                    || quick.screen.is_none_or(|area| area.rect(100, 100).is_err())
                    || !l.projection.as_ref().is_some_and(|p| p.cells.is_empty())
                {
                    return false;
                }
                selected = true;
            } else if l.projection.is_some() {
                return false;
            }
        }
        selected
    }
}

impl Projection {
    pub(crate) fn new(view: View, layout: &Layout, frames: bool, rate: Rate) -> Self {
        let cells: BTreeMap<u16, (Tile, Sample)> = if frames {
            layout
                .visible()
                .map(|c| {
                    (
                        c.id,
                        (view.tile(layout.size, Some(c.bounds)), Sample::default()),
                    )
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        Self::mapped(view, cells, rate)
    }

    /// The wiring describes physical rows, turns and fans. Linked ports
    /// share the controller rectangle. A separate port spans its own region
    /// without renumbering LEDs or shifting the saved wiring.
    pub(super) fn port(layout: &Layout, id: u8, linked: bool, rate: Rate) -> Result<Self> {
        ensure!(
            layout.frames && !layout.size.contains(&0),
            "Check the ARGB layout"
        );
        let row = || layout.visible().filter(|c| c.region == id);
        let mut origin = [0; 2];
        let mut size = layout.size;
        if !linked {
            for axis in 0..2 {
                let (lo, hi) = row().fold((u16::MAX, 0), |(lo, hi), c| {
                    let middle = c.bounds[axis];
                    let radius = c.bounds[axis + 2].div_ceil(2);
                    (
                        lo.min(middle.saturating_sub(radius)),
                        hi.max(middle.saturating_add(radius)),
                    )
                });
                ensure!(lo < hi, "Check the ARGB layout");
                origin[axis] = lo;
                size[axis] = hi - lo;
            }
        }
        let mut cells = BTreeMap::new();
        for cell in row() {
            let mut bounds = cell.bounds;
            bounds[0] -= origin[0];
            bounds[1] -= origin[1];
            let tile = View::WHOLE.tile(size, Some(bounds));
            cells.insert(cell.id, (tile, Sample::default()));
        }
        ensure!(!cells.is_empty(), "Check the ARGB layout");
        Ok(Self::mapped(View::WHOLE, cells, rate))
    }

    pub(crate) fn uniform(view: View, rate: Rate) -> Self {
        Self::mapped(view, BTreeMap::new(), rate)
    }

    fn mapped(view: View, cells: BTreeMap<u16, (Tile, Sample)>, rate: Rate) -> Self {
        Self {
            rate,
            preview: Preview::for_layout(cells.values().map(|&(tile, _)| tile)),
            filter: Box::new(Filter::new(Tuning::default())),
            average: Sample::default(),
            device: view.tile([1, 1], None),
            #[cfg(target_os = "linux")]
            footprints: cells.values().map(|v| v.0).collect(),
            #[cfg(target_os = "linux")]
            scanlines: native::Scanlines::default(),
            cells,
        }
    }

    pub(crate) fn tune(&mut self, settings: Tuning) -> Result<()> {
        settings.validate()?;
        if settings != self.filter.settings {
            *self.filter = Filter::new(settings);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn apply(&mut self, grid: &Grid) -> Rgb {
        self.apply_frame(grid, None)
    }

    pub(crate) fn apply_frame<'a>(
        &mut self,
        grid: impl Into<native::Raster<'a>>,
        elapsed: Option<Duration>,
    ) -> Rgb {
        self.render(grid.into(), None, elapsed)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn apply_detail(
        &mut self,
        grid: &Grid,
        detail: Option<&Detail>,
        elapsed: Option<Duration>,
    ) -> Rgb {
        self.render(grid.into(), detail, elapsed)
    }

    fn render(
        &mut self,
        grid: native::Raster<'_>,
        detail: Option<&Detail>,
        elapsed: Option<Duration>,
    ) -> Rgb {
        let settings = self.filter.settings;
        let alpha = settings.response(elapsed);
        for (tile, sample) in self.cells.values_mut() {
            let rgb = detail.and_then(|d| d.get(tile)).map_or_else(
                || tile.color(grid, settings.linear),
                |means| means[usize::from(settings.linear)],
            );
            sample.update(&self.filter, rgb, alpha);
        }
        let color = self.average.update(
            &self.filter,
            self.device.color(grid, settings.linear),
            alpha,
        );
        self.preview.publish(self, std::time::Instant::now());
        color
    }

    pub(super) fn color(&self, cell: u16) -> Option<Rgb> {
        self.cells.get(&cell).map(|p| p.1.rgb())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::layout;

    #[test]
    fn arranged_devices_sample_their_side_of_a_shared_region() -> Result<()> {
        let a = Output::Product(0x26c);
        let b = Output::Product(0x228);
        let map = layout::find(0x26c, 1).unwrap();
        let first = origins(&[a, b].into(), &BTreeMap::new());
        let mut views =
            View::arrange(&[(a, (first[&a], map.size)), (b, (first[&b], map.size))].into())?;
        let grid = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            }
        }));
        for (out, color) in [(a, [0, 0, 255]), (b, [255, 0, 0])] {
            let mut p = Projection::new(views.remove(&out).unwrap(), map, true, Rate::Five);
            assert_eq!(p.apply(&grid), color);
            assert!(map.visible().all(|c| p.color(c.id) == Some(color)));
        }
        let mut single = Projection::new(View::WHOLE, map, true, Rate::Ten);
        assert_eq!(single.apply(&grid), [128, 0, 128]);
        for (key, rgb) in [(4, [255, 0, 0]), (89, [0, 0, 255])] {
            let cell = map.visible().find(|c| c.key == Some(key)).unwrap();
            assert_eq!(single.color(cell.id), Some(rgb));
        }
        Ok(())
    }

    #[test]
    fn explicit_sizes_move_the_seam_and_apply_each_lights_filter_independently() -> Result<()> {
        let [a, b] = [Output::Product(0x26c), Output::Product(0x78)];
        let keys = layout::find(0x26c, 1).unwrap();
        let items = [(a, ([-750, 0], keys.size)), (b, ([250, 0], [30, 30]))].into();
        let sizes = [(a, [500, 750]), (b, [1500, 750])].into();
        let views = View::arrange_sized(&items, &sizes, 4)?;
        let mut left = Projection::new(views[&a], keys, true, Rate::Five);
        let mut right = Projection::new(views[&b], keys, false, Rate::Five);
        let grid = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 4 {
                [250, 0, 0]
            } else {
                [0, 0, 100]
            }
        }));
        assert_eq!(left.apply(&grid), [250, 0, 0]);
        assert!(
            keys.visible()
                .all(|c| left.color(c.id) == Some([250, 0, 0]))
        );
        assert_eq!(right.apply(&grid), [0, 0, 100]);
        assert!(View::arrange_sized(&items, &[(a, [501, 0])].into(), 4).is_err());
        assert!(View::arrange_sized(&items, &[(Output::Dock, [2, 2])].into(), 4).is_err());

        let mut whole = Projection::new(View::WHOLE, keys, true, Rate::Ten);
        whole.tune(Tuning {
            linear: true,
            smoothing_ms: 100,
            ..Default::default()
        })?;
        let grid = Grid(std::array::from_fn(|i| {
            [if i % WIDTH < WIDTH / 2 { 255 } else { 0 }; 3]
        }));
        assert_eq!(whole.apply(&grid), [188; 3]);
        let color = |id| keys.visible().find(|c| c.key == Some(id)).unwrap().id;
        let old = whole.color(color(4));
        assert_ne!(old, whole.color(color(89)));
        whole.apply_frame(&Grid([[0; 3]; TILES]), Some(Duration::from_millis(100)));
        assert_eq!(whole.color(color(4)), Some([94; 3]));
        assert_eq!(whole.color(color(89)), Some([0; 3]));
        Ok(())
    }

    #[test]
    fn moved_devices_use_live_aspect_ratios_and_clipped_small_cells() -> Result<()> {
        let wide = Output::Product(0x226);
        let tall = Output::Product(0x78);
        let moved = [(wide, [0, -500]), (tall, [0, 500])].into();
        let pos = origins(&[wide, tall].into(), &moved);
        assert_eq!(pos, moved);
        let views = View::arrange(
            &[
                (wide, (pos[&wide], [400, 100])),
                (tall, (pos[&tall], [100, 200])),
            ]
            .into(),
        )?;
        // At equal long edges the wide keyboard covers the top 250
        // units. The tall device occupies the bottom 1000 of 1625.
        let keyboard = views[&wide];
        assert_eq!(
            keyboard.tile([400, 100], None).pixels([40, 24]),
            [0, 0, 40, 4]
        );
        assert_eq!(
            views[&tall].tile([100, 200], None).pixels([40, 24]),
            [10, 9, 30, 24]
        );
        assert_eq!(
            keyboard
                .tile([400, 100], Some([400, 100, 1, 1]))
                .pixels([40, 24]),
            [39, 3, 40, 4]
        );
        assert_eq!(
            keyboard
                .tile([400, 100], Some([0, 0, 1, 1]))
                .pixels([40, 24]),
            [0, 0, 1, 1]
        );
        Ok(())
    }

    #[test]
    fn malformed_arrangements_are_refused_and_rate_is_bounded() {
        let out = Output::Product(0x78);
        for (center, size) in [
            ([0, 0], [0, 256]),
            ([1001, 0], [80, 80]),
            ([0, -1001], [1, 1]),
        ] {
            assert!(View::arrange(&[(out, (center, size))].into()).is_err());
        }
        assert!(View::arrange(&BTreeMap::new()).is_err());
        assert!(
            View::arrange(
                &(0..513)
                    .map(|n| (Output::Product(n), ([0, 0], [1, 1])))
                    .collect()
            )
            .is_err()
        );
        assert_eq!(
            [Rate::Two, Rate::Five, Rate::Ten].map(|rate| rate.interval().as_millis()),
            [500, 200, 100]
        );
    }
}

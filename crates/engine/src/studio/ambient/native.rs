//! Native capture buffers. The separate 40×24 stream grid and its
//! per-light detail budget are independent of the desktop bitmap size.
use super::Rgb;

// At equal widths four devices each get 40 columns. GDI and Core Graphics
// can downscale in one operation. X11 stays at 24 scanline requests.
pub(crate) const WIDTH: usize = 160;
#[cfg(not(target_os = "linux"))]
pub(crate) const HEIGHT: usize = 72;
#[cfg(target_os = "linux")]
pub(crate) const HEIGHT: usize = 24;
pub(crate) const TILES: usize = WIDTH * HEIGHT;
pub(crate) struct Grid(pub(crate) [Rgb; TILES]);

/// A borrowed image for the same weighted sRGB or linear-light integrator.
#[derive(Clone, Copy)]
pub(crate) struct Raster<'a> {
    pub(super) data: &'a [Rgb],
    pub(super) width: usize,
    pub(super) height: usize,
}

impl<'a> From<&'a Grid> for Raster<'a> {
    fn from(grid: &'a Grid) -> Self {
        Self {
            data: &grid.0,
            width: WIDTH,
            height: HEIGHT,
        }
    }
}
impl<'a> From<&'a super::Grid> for Raster<'a> {
    fn from(grid: &'a super::Grid) -> Self {
        Self {
            data: &grid.0,
            width: super::WIDTH,
            height: super::HEIGHT,
        }
    }
}

/// One X11 row offset for each band of the selection. Give the entire
/// group the same offsets, even if a zone-only device is sampled first.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scanlines([u8; HEIGHT]);

#[cfg(target_os = "linux")]
impl Default for Scanlines {
    fn default() -> Self {
        Self([128; HEIGHT])
    }
}

#[cfg(target_os = "linux")]
impl Scanlines {
    const UNIT: usize = 256;

    pub(crate) fn arranged<'a>(
        layouts: impl Iterator<Item = (super::View, &'a super::Layout)>,
    ) -> Self {
        // Intersect the vertical intervals of all LEDs centered in each
        // band. This gives narrow edge lights a sample where possible.
        // Empty bands and conflicting layouts keep their usual midpoint.
        let mut spans = [(0, Self::UNIT); HEIGHT];
        for (view, layout) in layouts {
            for cell in layout.visible() {
                let tile = view.tile(layout.size, Some(cell.bounds));
                let [_, top, _, bottom] = tile.pixels([1, HEIGHT * Self::UNIT]);
                let band = (top + bottom) / (2 * Self::UNIT);
                let (start, end) = &mut spans[band];
                *start = (*start).max(top.saturating_sub(band * Self::UNIT));
                *end = (*end).min(bottom - band * Self::UNIT);
            }
        }
        Self(spans.map(|(a, b)| if a < b { ((a + b) / 2) as u8 } else { 128 }))
    }

    pub(crate) fn positions(self, height: i32) -> impl Iterator<Item = i32> {
        let rows = height.min(HEIGHT as i32);
        (0..rows).map(move |i| {
            // Keep one distinct pixel row in each band, including when
            // every source row in a tiny selection is being sampled.
            let first = i * height / rows;
            let last = (i + 1) * height / rows - 1;
            let unit = Self::UNIT as i32;
            let y = (i * unit + i32::from(self.0[i as usize])) * height / (rows * unit);
            y.clamp(first, last)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::{
        ambient::{Projection, Rate, Tuning, View},
        layout,
    };
    use std::time::Duration;

    #[test]
    fn native_and_stream_grids_share_weighting_and_per_light_smoothing() -> anyhow::Result<()> {
        let map = layout::find(0x26c, 1).unwrap();
        let key = |code| map.visible().find(|c| c.key == Some(code)).unwrap().id;
        let mut image = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 2 {
                [255; 3]
            } else {
                [0; 3]
            }
        }));
        let mut projection = Projection::new(View::WHOLE, map, true, Rate::FIVE);
        assert_eq!(projection.apply_frame(&image, None), [128; 3]);
        projection.tune(Tuning {
            linear: true,
            smoothing_ms: 100,
            ..Default::default()
        })?;
        assert_eq!(projection.apply_frame(&image, None), [188; 3]);
        assert_eq!(projection.color(key(4)), Some([255; 3]));
        assert_eq!(projection.color(key(89)), Some([0; 3]));
        image.0.fill([0; 3]);
        projection.apply_frame(&image, Some(Duration::from_millis(100)));
        assert_eq!(projection.color(key(4)), Some([94; 3]));
        assert_eq!(projection.color(key(89)), Some([0; 3]));
        // The portal still budgets a 40×24 fallback independent of native size.
        assert_eq!((super::super::WIDTH, super::super::HEIGHT), (40, 24));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn conflicting_thin_lights_use_the_midpoint_and_never_duplicate_rows() {
        let map = layout::find(0x78, 0).unwrap();
        let at = |y| {
            (
                View {
                    origin: [0, y],
                    size: [100, 1],
                    union: [100, 240],
                    turn: Default::default(),
                },
                map,
            )
        };
        let lines = Scanlines::arranged([at(1)].into_iter());
        let first = lines.positions(2400).next().unwrap();
        assert!((10..20).contains(&first));
        let conflict = Scanlines::arranged([at(1), at(8)].into_iter());
        assert_eq!(conflict, Scanlines::default());
        assert_eq!(conflict, Scanlines::arranged([at(8), at(1)].into_iter()));
        let edges = Scanlines(std::array::from_fn(|i| if i % 2 == 0 { 255 } else { 0 }));
        for height in (1..=100).chain([1080, 2160, 32767]) {
            let rows: Vec<_> = edges.positions(height).collect();
            assert_eq!(rows.len(), height.min(24) as usize);
            assert!(rows.iter().all(|&y| y < height));
            assert!(rows.windows(2).all(|r| r[0] < r[1]));
        }
    }
}

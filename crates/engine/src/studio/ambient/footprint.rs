//! Screen-space LED footprints. Rounding to a small common grid too soon
//! can map neighboring keys to the same patch in a multi-device layout.
use super::{Rgb, View, native::Raster, tone};
use std::collections::BTreeMap;

// 20 fractional bits resolve subpixels even on the widest accepted stream.
// All products of canvas dimensions, LED bounds and UNIT fit in i64.
const UNIT: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Tile(pub(super) [usize; 4]);

// A single set of measured colors serves both averaging preferences. No
// samples or coordinates survive in a saved timeline.
pub(crate) type Detail = BTreeMap<Tile, [Rgb; 2]>;

impl View {
    /// Clip the LED footprint to the measured layout but keep its position
    /// on the virtual canvas until the stream's pixel size is known.
    pub(super) fn tile(self, size: [u16; 2], bounds: Option<[u16; 4]>) -> Tile {
        let bounds = bounds.map(|b| self.turn.cell(size, b));
        let size = self.turn.size(size);
        let mut rect = [0; 4];
        for k in 0..2 {
            let limit = UNIT;
            let extent = i64::from(size[k]) * 2;
            let (a, b) = if let Some(cell) = bounds {
                let c = 2 * i64::from(cell[k]);
                let d = i64::from(cell[k + 2]);
                ((c - d).max(0), (c + d).min(extent))
            } else {
                (0, extent)
            };
            let scale = |n| (self.origin[k] * extent + n * self.size[k]) * limit as i64;
            let total = self.union[k] * extent;
            rect[k] = ((scale(a) / total) as usize).min(limit - 1);
            rect[k + 2] = (((scale(b) + total - 1) / total) as usize).clamp(rect[k] + 1, limit);
        }
        Tile(rect)
    }
}

impl Tile {
    /// Static LED placement normalized to the chosen region, independent of
    /// the screen's actual size or the chosen capture backend.
    pub(super) fn fractions(self) -> [f32; 4] {
        self.0.map(|p| p as f32 / UNIT as f32)
    }

    /// Half-open pixel rectangle. Include pixel centers within the footprint.
    /// For subpixel lights keep the nearest pixel in the selected region.
    #[cfg(any(test, target_os = "linux"))]
    pub(crate) fn pixels(self, size: [usize; 2]) -> [usize; 4] {
        let mut rect = [0; 4];
        for (k, limit) in size.into_iter().enumerate() {
            let round =
                |n: usize| ((n as u64 * limit as u64 + UNIT as u64 / 2) / UNIT as u64) as usize;
            let (lo, hi) = (round(self.0[k]), round(self.0[k + 2]));
            let center =
                ((self.0[k] + self.0[k + 2]) as u64 * limit as u64 / (2 * UNIT) as u64) as usize;
            rect[k] = if lo < hi { lo } else { center.min(limit - 1) };
            rect[k + 2] = hi.clamp(rect[k] + 1, limit);
        }
        rect
    }

    /// Area-weighted integration of the native downsample. A cell barely
    /// touching the next tile should not take half of its neighbor's color.
    pub(super) fn color(self, grid: Raster<'_>, linear: bool) -> Rgb {
        const SCALE: usize = 256;
        let [x, y, r, b] = self.0;
        let span = |a: usize, b: usize, n: usize| {
            let scaled = |v: usize| (v as u64 * (n * SCALE) as u64 / UNIT as u64) as usize;
            let start = scaled(a).min(n * SCALE - 1);
            let end = scaled(b).clamp(start + 1, n * SCALE);
            (start / SCALE..end.div_ceil(SCALE)).map(move |p| {
                let weight = end.min((p + 1) * SCALE) - start.max(p * SCALE);
                (p, weight as u64)
            })
        };
        let mut sum = [0u64; 3];
        let mut total = 0;
        let lut = linear.then(tone::table);
        for (row, h) in span(y, b, grid.height) {
            for (col, w) in span(x, r, grid.width) {
                let weight = w * h;
                for (out, c) in sum.iter_mut().zip(grid.data[row * grid.width + col]) {
                    let value = lut.map_or_else(|| u32::from(c), |lut| lut[c as usize]);
                    *out += u64::from(value) * weight;
                }
                total += weight;
            }
        }
        sum.map(|v| {
            let mean = (v + total / 2) / total;
            if linear {
                tone::srgb(mean as u32)
            } else {
                mean as u8
            }
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn means(samples: impl ExactSizeIterator<Item = Rgb>) -> [Rgb; 2] {
        let n = samples.len() as u32;
        debug_assert!((1..=25).contains(&n));
        let lut = tone::table();
        let mut rgb = [0u32; 3];
        let mut light = [0u32; 3];
        for sample in samples {
            for (i, c) in sample.into_iter().enumerate() {
                rgb[i] += u32::from(c);
                light[i] += lut[c as usize];
            }
        }
        [
            rgb.map(|v| ((v + n / 2) / n) as u8),
            light.map(|v| tone::srgb((v + n / 2) / n)),
        ]
    }
}

//! Pure frame geometry, buffer validation and mean-color sampling for screen
//! capture. Tests use synthetic pixels and require no PipeWire installation.

use crate::studio::{
    Rgb,
    ambient::{Grid, HEIGHT, TILES, WIDTH},
    quick::Area,
};
use anyhow::{Result, bail, ensure};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Bgrx, // BGRx or BGRA: [B, G, R, X/A]
    Rgbx, // RGBx or RGBA: [R, G, B, X/A]
    Xrgb210Le,
    Xbgr210Le,
    Rgbx102Le,
    Bgrx102Le,
}

impl PixelFormat {
    #[inline]
    fn decode(self, pixel: &[u8; 4]) -> Rgb {
        // The extra two bits are padding or alpha. Only explicitly negotiated
        // full-range sRGB reaches this decoder. Round once per sampled channel.
        let packed = |shifts: [u8; 3]| {
            let word = u32::from_le_bytes(*pixel);
            shifts.map(|shift| ((((word >> shift) & 1023) * 255 + 511) / 1023) as u8)
        };
        match self {
            Self::Bgrx => [pixel[2], pixel[1], pixel[0]],
            Self::Rgbx => [pixel[0], pixel[1], pixel[2]],
            Self::Xrgb210Le => packed([20, 10, 0]),
            Self::Xbgr210Le => packed([0, 10, 20]),
            Self::Rgbx102Le => packed([22, 12, 2]),
            Self::Bgrx102Le => packed([2, 12, 22]),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transform {
    #[default]
    Normal,
    Rotate90,
    Rotate180,
    Rotate270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const fn from_spa(raw: u32) -> Self {
        match raw {
            1 => Self::Rotate90,
            2 => Self::Rotate180,
            3 => Self::Rotate270,
            4 => Self::Flipped,
            5 => Self::Flipped90,
            6 => Self::Flipped180,
            7 => Self::Flipped270,
            _ => Self::Normal,
        }
    }

    pub const fn logical_size(self, buf_w: u32, buf_h: u32) -> [u32; 2] {
        match self {
            Self::Rotate90 | Self::Rotate270 | Self::Flipped90 | Self::Flipped270 => [buf_h, buf_w],
            Self::Normal | Self::Rotate180 | Self::Flipped | Self::Flipped180 => [buf_w, buf_h],
        }
    }

    #[inline]
    // SPA reports the transform applied to the original image. Map a logical
    // point into that buffer, flipping first, then rotating counter-clockwise.
    pub const fn to_buffer(self, lx: u32, ly: u32, buf_w: u32, buf_h: u32) -> [u32; 2] {
        match self {
            Self::Normal => [lx, ly],
            Self::Rotate90 => [ly, buf_h - 1 - lx],
            Self::Rotate180 => [buf_w - 1 - lx, buf_h - 1 - ly],
            Self::Rotate270 => [buf_w - 1 - ly, lx],
            Self::Flipped => [buf_w - 1 - lx, ly],
            Self::Flipped90 => [ly, lx],
            Self::Flipped180 => [lx, buf_h - 1 - ly],
            Self::Flipped270 => [buf_w - 1 - ly, buf_h - 1 - lx],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn intersect(self, other: Self) -> Option<Self> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self
            .x
            .saturating_add(self.w)
            .min(other.x.saturating_add(other.w));
        let y1 = self
            .y
            .saturating_add(self.h)
            .min(other.y.saturating_add(other.h));
        (x0 < x1 && y0 < y1).then(|| Self {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        })
    }
}

/// A bounded union of damage. The PipeWire reader clips raw coordinates
/// to the visible crop. The sampler converts them once per accepted frame.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Damage {
    #[default]
    Still,
    Changed(Rect),
    Full,
}

impl Damage {
    pub(super) fn merge(self, more: Self) -> Self {
        match (self, more) {
            (Self::Full, _) | (_, Self::Full) => Self::Full,
            (Self::Still, d) | (d, Self::Still) => d,
            (Self::Changed(a), Self::Changed(b)) => {
                let x = a.x.min(b.x);
                let y = a.y.min(b.y);
                // Both rectangles have already been checked against the
                // negotiated image bounds.
                Self::Changed(Rect {
                    x,
                    y,
                    w: (a.x + a.w).max(b.x + b.w) - x,
                    h: (a.y + a.h).max(b.y + b.h) - y,
                })
            }
        }
    }

    /// Convert a single bounded union into the same logical coordinates as
    /// Area and the grid. All reflections are their own inverse.
    pub(super) fn logical(self, view: &FrameView<'_>) -> Self {
        let Self::Changed(rect) = self else {
            return self;
        };
        let inverse = match view.transform {
            Transform::Rotate90 => Transform::Rotate270,
            Transform::Rotate270 => Transform::Rotate90,
            other => other,
        };
        let [w, h] = view.logical_size();
        let [x0, y0] = inverse.to_buffer(rect.x, rect.y, w, h);
        let [x1, y1] = inverse.to_buffer(rect.x + rect.w - 1, rect.y + rect.h - 1, w, h);
        Self::Changed(Rect {
            x: x0.min(x1),
            y: y0.min(y1),
            w: x0.abs_diff(x1) + 1,
            h: y0.abs_diff(y1) + 1,
        })
    }

    pub(super) fn affects(self, rect: Rect) -> bool {
        match self {
            Self::Full => true,
            Self::Still => false,
            Self::Changed(r) => r.intersect(rect).is_some(),
        }
    }
}

/// Shared across all regions, mean colors and LED samples in a delivery.
pub(super) const MAX_POINTS: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
struct GridShape {
    cols: usize,
    rows: usize,
    taps: usize,
}

impl GridShape {
    fn fit(quota: usize) -> Self {
        // Once tiles are larger than the budget, preserve the aspect ratio.
        let cols = (quota * WIDTH / HEIGHT).isqrt().clamp(1, WIDTH);
        let rows = (quota / cols).min(HEIGHT);
        let taps = match quota / TILES {
            0 | 1 => 1,
            2 | 3 => 2,
            _ => 4,
        };
        Self { cols, rows, taps }
    }
}

/// Up to two sample centers per tile axis. The same logical grid applies
/// to all transforms, strides and formats. No frame or mapping is retained.
pub(super) struct GridPlan {
    pub(super) area: Rect,
    shape: GridShape,
    x: [[u32; 2]; WIDTH],
    y: [[u32; 2]; HEIGHT],
}

impl GridPlan {
    pub(super) fn new(area: Rect, quota: usize) -> Self {
        // Area comes from area_rect() inside a validated FrameView. The
        // leading edge rounds down and the trailing edge rounds up.
        fn axis<const N: usize>(start: u32, size: u32, count: usize, taps: usize) -> [[u32; 2]; N] {
            std::array::from_fn(|i| {
                if i >= count {
                    return [0; 2];
                }
                let left = i as u32 * size / count as u32;
                let right = ((i as u32 + 1) * size).div_ceil(count as u32);
                let span = right - left;
                if taps == 1 {
                    [start + left + span / 2; 2]
                } else {
                    [start + left + span / 4, start + left + 3 * span / 4]
                }
            })
        }
        let shape = GridShape::fit(quota);
        Self {
            area,
            shape,
            x: axis(area.x, area.w, shape.cols, shape.taps),
            y: axis(area.y, area.h, shape.rows, shape.taps),
        }
    }

    pub(super) fn fits(&self, quota: usize) -> bool {
        self.shape == GridShape::fit(quota)
    }

    pub(super) fn update(
        &self,
        cache: &mut Option<Arc<Grid>>,
        damage: Damage,
        mut pixel: impl FnMut(u32, u32) -> Option<Rgb>,
    ) -> Result<()> {
        let range = |axis: &[[u32; 2]], start, len| {
            axis.partition_point(|p| p[1] < start)..axis.partition_point(|p| p[0] < start + len)
        };
        let (w, h) = (self.shape.cols, self.shape.rows);
        let (cols, rows) = match damage {
            _ if cache.is_none() => (0..w, 0..h),
            Damage::Still => return Ok(()),
            Damage::Full => (0..w, 0..h),
            Damage::Changed(r) => (range(&self.x[..w], r.x, r.w), range(&self.y[..h], r.y, r.h)),
        };
        if cols.is_empty() || rows.is_empty() {
            return Ok(());
        }
        // Reuse the cache unless a player is still painting its old colors.
        let grid = cache.get_or_insert_with(|| Arc::new(Grid([[0; 3]; TILES])));
        if Arc::get_mut(grid).is_none() {
            *grid = Arc::new(Grid(grid.0));
        }
        let output = &mut Arc::get_mut(grid).unwrap().0;
        for row in rows {
            let [y0, y1] = self.y[row];
            for col in cols.clone() {
                let [x0, x1] = self.x[col];
                let mut sums = [0u32; 3];
                let mut n = 0;
                // Two-tap grids alternate the diagonal spatially, never
                // temporally. Thin tiles already have at most two points.
                let diagonal = self.shape.taps == 2 && x0 != x1 && y0 != y1;
                for (j, y) in [y0, y1]
                    .into_iter()
                    .take(1 + usize::from(y0 != y1))
                    .enumerate()
                {
                    for (i, x) in [x0, x1]
                        .into_iter()
                        .take(1 + usize::from(x0 != x1))
                        .enumerate()
                    {
                        if diagonal && (row + col + i + j) & 1 != 0 {
                            continue;
                        }
                        let Some(rgb) = pixel(x, y) else {
                            bail!("Could not read the selected screen region.");
                        };
                        for (sum, channel) in sums.iter_mut().zip(rgb) {
                            *sum += u32::from(channel);
                        }
                        n += 1;
                    }
                }
                let rgb = sums.map(|sum| ((sum + n / 2) / n) as u8);
                if w == WIDTH && h == HEIGHT {
                    output[row * WIDTH + col] = rgb;
                } else {
                    // Fill only this area's output grid with its own colors.
                    let start = col * WIDTH / w;
                    let end = (col + 1) * WIDTH / w;
                    for line in row * HEIGHT / h..(row + 1) * HEIGHT / h {
                        output[line * WIDTH + start..line * WIDTH + end].fill(rgb);
                    }
                }
            }
        }
        Ok(())
    }
}

pub struct FrameView<'a> {
    data: &'a [u8],
    #[cfg(test)]
    reads: Option<&'a std::cell::Cell<usize>>,
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    transform: Transform,
}

impl<'a> FrameView<'a> {
    pub fn new(
        data: &'a [u8],
        width: u32,
        height: u32,
        stride: u32,
        format: PixelFormat,
        transform: Transform,
    ) -> Result<Self> {
        ensure!(
            width > 0 && height > 0 && width <= 32767 && height <= 32767,
            "Could not read the selected screen region."
        );
        let row_bytes = u64::from(width) * 4;
        ensure!(
            u64::from(stride) >= row_bytes,
            "Could not read the selected screen region."
        );
        let min_len = u64::from(height - 1) * u64::from(stride) + row_bytes;
        ensure!(
            data.len() as u64 >= min_len,
            "Could not read the selected screen region."
        );
        Ok(Self {
            data,
            #[cfg(test)]
            reads: None,
            width,
            height,
            stride,
            format,
            transform,
        })
    }

    pub fn logical_size(&self) -> [u32; 2] {
        self.transform.logical_size(self.width, self.height)
    }

    /// PipeWire's visible crop is in raw buffer coordinates. Restrict the
    /// view first so rotation and percentage regions cannot use its padding.
    pub(super) fn cropped(self, crop: Rect) -> Result<Self> {
        ensure!(
            crop.x
                .checked_add(crop.w)
                .is_some_and(|end| end <= self.width)
                && crop
                    .y
                    .checked_add(crop.h)
                    .is_some_and(|end| end <= self.height)
                && crop.w != 0
                && crop.h != 0,
            "Could not read the selected screen region."
        );
        let start =
            usize::try_from(u64::from(crop.y) * u64::from(self.stride) + u64::from(crop.x) * 4)?;
        // new() validated all source rows; the first cropped pixel is inside one.
        Self::new(
            &self.data[start..],
            crop.w,
            crop.h,
            self.stride,
            self.format,
            self.transform,
        )
    }

    #[cfg(test)]
    pub(super) fn counted(mut self, reads: &'a std::cell::Cell<usize>) -> Self {
        self.reads = Some(reads);
        self
    }

    pub fn rgb_at(&self, lx: u32, ly: u32) -> Option<Rgb> {
        self.rgb_offset(self.offset(lx, ly)?)
    }

    pub(super) fn geometry(&self) -> ([u32; 3], Transform) {
        ([self.width, self.height, self.stride], self.transform)
    }

    pub(super) fn offset(&self, lx: u32, ly: u32) -> Option<usize> {
        let [lw, lh] = self.logical_size();
        if lx >= lw || ly >= lh {
            return None;
        }
        let [bx, by] = self.transform.to_buffer(lx, ly, self.width, self.height);
        usize::try_from(u64::from(by) * u64::from(self.stride) + u64::from(bx) * 4).ok()
    }

    pub(super) fn rgb_offset(&self, offset: usize) -> Option<Rgb> {
        let pixel = self.data.get(offset..)?.first_chunk()?;
        #[cfg(test)]
        if let Some(reads) = self.reads {
            reads.set(reads.get() + 1);
        }
        Some(self.format.decode(pixel))
    }

    #[cfg(test)]
    pub fn mean_rect(&self, rect: Rect) -> Result<Rgb> {
        self.sample(rect, 32)
    }

    /// Uncached reference for checking the incremental sampler against the
    /// original tap positions and rounding on arbitrary synthetic images.
    #[cfg(test)]
    pub(super) fn grid(&self, rect: Rect) -> Result<Grid> {
        let [w, h] = self.logical_size();
        ensure!(
            rect.w > 0
                && rect.h > 0
                && rect.x.saturating_add(rect.w) <= w
                && rect.y.saturating_add(rect.h) <= h,
            "Could not read the selected screen region."
        );
        let mut grid = Grid([[0; 3]; TILES]);
        let span = |i: usize, n: usize, size: u32| {
            let start = i as u64 * u64::from(size) / n as u64;
            let end = ((i as u64 + 1) * u64::from(size)).div_ceil(n as u64);
            (start as u32, (end - start) as u32)
        };
        for (i, tile) in grid.0.iter_mut().enumerate() {
            let (x, w) = span(i % WIDTH, WIDTH, rect.w);
            let (y, h) = span(i / WIDTH, HEIGHT, rect.h);
            *tile = self.sample(
                Rect {
                    x: rect.x + x,
                    y: rect.y + y,
                    w,
                    h,
                },
                2,
            )?;
        }
        Ok(grid)
    }

    pub(super) fn sample(&self, rect: Rect, limit: u32) -> Result<Rgb> {
        let [lw, lh] = self.logical_size();
        let Some(r) = rect.intersect(Rect {
            x: 0,
            y: 0,
            w: lw,
            h: lh,
        }) else {
            bail!("Could not read the selected screen region.");
        };
        let cols = r.w.min(limit);
        let rows = r.h.min(limit);
        let mut sums = [0u64; 3];
        for iy in 0..rows {
            let ly =
                r.y + ((2 * u64::from(iy) + 1) * u64::from(r.h) / (2 * u64::from(rows))) as u32;
            for ix in 0..cols {
                let lx =
                    r.x + ((2 * u64::from(ix) + 1) * u64::from(r.w) / (2 * u64::from(cols))) as u32;
                let Some(px) = self.rgb_at(lx, ly) else {
                    bail!("Could not read the selected screen region.");
                };
                for (i, v) in px.into_iter().enumerate() {
                    sums[i] += u64::from(v);
                }
            }
        }
        let n = u64::from(cols) * u64::from(rows);
        Ok(sums.map(|v| ((v + n / 2) / n) as u8))
    }
}

pub fn area_rect(area: Area, logical_w: u32, logical_h: u32) -> Result<Rect> {
    let [x, y, w, h] = area.rect(logical_w, logical_h)?;
    Ok(Rect { x, y, w, h })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_pixel(format: PixelFormat, rgb: Rgb) -> [u8; 4] {
        match format {
            PixelFormat::Bgrx => [rgb[2], rgb[1], rgb[0], 0xff],
            PixelFormat::Rgbx => [rgb[0], rgb[1], rgb[2], 0xff],
            _ => unreachable!("8-bit fixture"),
        }
    }

    #[test]
    fn cached_grid_matches_full_resampling_of_tiny_odd_and_rotated_crops() -> Result<()> {
        for raw in 0..=7 {
            for format in [PixelFormat::Bgrx, PixelFormat::Xbgr210Le] {
                for (w, h) in [(1u32, 1u32), (7, 41), (93, 57)] {
                    let crop = Rect { x: 2, y: 1, w, h };
                    let stride = (w + 3) * 4 + 3;
                    let mut data: Vec<_> = (0..stride * (h + 3)).map(|i| (i * 83) as u8).collect();
                    let transform = Transform::from_spa(raw);
                    let [lw, lh] = transform.logical_size(w, h);
                    let area = if w > 40 {
                        Area([3, 7, 96, 94])
                    } else {
                        Area([0, 0, 100, 100])
                    };
                    let rect = area_rect(area, lw, lh)?;
                    let plan = GridPlan::new(rect, 4 * TILES);
                    let mut cache: Option<Arc<Grid>> = None;
                    for change in [
                        None,
                        Some(Rect {
                            x: 0,
                            y: 0,
                            w: 1,
                            h: 1,
                        }),
                        Some(Rect {
                            x: w - 1,
                            y: h - 1,
                            w: 1,
                            h: 1,
                        }),
                        Some(Rect {
                            x: w / 3,
                            y: h / 4,
                            w: (w / 4).max(1),
                            h: (h / 3).max(1),
                        }),
                    ] {
                        if let Some(r) = change {
                            for y in r.y..r.y + r.h {
                                for x in r.x..r.x + r.w {
                                    let at = ((crop.y + y) * stride + (crop.x + x) * 4) as usize;
                                    for byte in &mut data[at..at + 4] {
                                        *byte ^= 0xff;
                                    }
                                }
                            }
                        }
                        let view = FrameView::new(&data, w + 3, h + 3, stride, format, transform)?
                            .cropped(crop)?;
                        let dirty = change.map_or(Damage::Full, Damage::Changed).logical(&view);
                        let previous = cache.clone();
                        let copy = previous.as_ref().map(|grid| grid.0);
                        plan.update(&mut cache, dirty, |x, y| view.rgb_at(x, y))?;
                        assert_eq!(cache.as_ref().unwrap().0, view.grid(rect)?.0);
                        assert_eq!(previous.as_ref().map(|grid| grid.0), copy);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn exclusive_grid_storage_is_reused_while_a_held_palette_stays_immutable() -> Result<()> {
        let plan = GridPlan::new(
            Rect {
                x: 0,
                y: 0,
                w: 5120,
                h: 2160,
            },
            MAX_POINTS,
        );
        let mut cache = None;
        let update = |cache: &mut Option<Arc<Grid>>, value| {
            plan.update(cache, Damage::Full, |_, _| Some([value; 3]))
        };
        update(&mut cache, 1)?;
        let address = Arc::as_ptr(cache.as_ref().unwrap());
        for value in 2..=16 {
            update(&mut cache, value)?;
            assert_eq!(Arc::as_ptr(cache.as_ref().unwrap()), address);
        }
        let held = cache.clone().unwrap();
        update(&mut cache, 17)?;
        assert!(!Arc::ptr_eq(&held, cache.as_ref().unwrap()));
        assert_eq!(held.0[0], [16; 3]);
        assert_eq!(cache.unwrap().0[0], [17; 3]);
        Ok(())
    }

    #[test]
    fn every_registration_count_stays_in_budget_and_fills_only_from_local_samples() -> Result<()> {
        let area = Rect {
            x: 7,
            y: 9,
            w: 200,
            h: 132,
        };
        let mut previous = 0;
        for count in 1..=MAX_POINTS {
            let quota = MAX_POINTS / count;
            let shape = GridShape::fit(quota);
            let expected = shape.cols * shape.rows * shape.taps;
            assert!(expected > 0 && expected * count <= MAX_POINTS);
            if previous == quota {
                continue;
            }
            previous = quota;
            let plan = GridPlan::new(area, quota);
            let mut cache = None;
            let mut reads = 0;
            plan.update(&mut cache, Damage::Full, |x, y| {
                reads += 1;
                assert!((7..207).contains(&x) && (9..141).contains(&y));
                Some([x as u8, y as u8, 99])
            })?;
            assert_eq!(reads, expected);
            let grid = &cache.as_ref().unwrap().0;
            assert!(grid.iter().all(|rgb| rgb[2] == 99));
            for (i, rgb) in grid.iter().enumerate() {
                if !i.is_multiple_of(WIDTH) {
                    assert!(grid[i - 1][0] <= rgb[0]);
                }
                if i >= WIDTH {
                    assert!(grid[i - WIDTH][1] <= rgb[1]);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn incremental_updates_match_full_sampling_at_every_grid_precision() -> Result<()> {
        let area = Rect {
            x: 7,
            y: 9,
            w: 200,
            h: 132,
        };
        for count in [1, 2, 3, 5, 8, 17, 32, 96, 512, MAX_POINTS] {
            let plan = GridPlan::new(area, MAX_POINTS / count);
            let mut cache = None;
            plan.update(&mut cache, Damage::Full, |_, _| Some([5; 3]))?;
            let point = Rect {
                x: plan.x[plan.shape.cols / 2][0],
                y: plan.y[plan.shape.rows / 2][0],
                w: 3,
                h: 4,
            };
            let pixel = |x, y| {
                Some(
                    if (point.x..point.x + point.w).contains(&x)
                        && (point.y..point.y + point.h).contains(&y)
                    {
                        [240; 3]
                    } else {
                        [5; 3]
                    },
                )
            };
            plan.update(&mut cache, Damage::Changed(point), pixel)?;
            let mut fresh = None;
            plan.update(&mut fresh, Damage::Full, pixel)?;
            assert_eq!(cache.unwrap().0, fresh.unwrap().0);
        }
        Ok(())
    }

    #[test]
    fn grid_reads_are_bounded_and_small_damage_touches_only_the_affected_tile() -> Result<()> {
        for (w, h) in [(3413, 1440), (5120, 2160), (16384, 16384)] {
            let plan = GridPlan::new(Rect { x: 0, y: 0, w, h }, MAX_POINTS);
            let mut cache = None;
            let point = Rect {
                x: plan.x[0][0],
                y: plan.y[0][0],
                w: 1,
                h: 1,
            };
            for (damage, expected) in [
                (Damage::Full, 2 * TILES),
                (Damage::Still, 0),
                (Damage::Changed(point), 2),
                (Damage::Full, 2 * TILES),
            ] {
                let mut count = 0;
                plan.update(&mut cache, damage, |x, y| {
                    assert!(x < w && y < h);
                    count += 1;
                    Some([x as u8, y as u8, 0])
                })?;
                assert_eq!(count, expected);
            }
        }
        Ok(())
    }

    #[test]
    fn spatial_tiles_stay_inside_rotated_cropped_and_tiny_areas() -> Result<()> {
        for format in [PixelFormat::Bgrx, PixelFormat::Rgbx] {
            let mut buf = [0u8; 28];
            for (i, color) in [[1, 2, 3], [20, 30, 40], [51, 52, 53], [60, 70, 80]]
                .into_iter()
                .enumerate()
            {
                let offset = i / 2 * 16 + i % 2 * 4;
                buf[offset..offset + 4].copy_from_slice(&encode_pixel(format, color));
            }
            for raw in 0..=7 {
                let frame = FrameView::new(&buf, 2, 2, 16, format, Transform::from_spa(raw))?;
                let grid = frame.grid(area_rect(Area([0, 0, 100, 100]), 2, 2)?)?;
                for (index, tile) in grid.0.iter().enumerate() {
                    let x = 2 * (index % WIDTH) / WIDTH;
                    let y = 2 * (index / WIDTH) / HEIGHT;
                    assert_eq!(*tile, frame.rgb_at(x as u32, y as u32).unwrap());
                }
                let grid = frame.grid(area_rect(Area([50, 50, 100, 100]), 2, 2)?)?;
                assert!(grid.0.iter().all(|&c| Some(c) == frame.rgb_at(1, 1)));
                assert!(
                    frame
                        .grid(Rect {
                            x: 1,
                            y: 0,
                            w: 2,
                            h: 1
                        })
                        .is_err()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn mean_rect_handles_formats_strides_and_odd_sizes() -> Result<()> {
        let width = 17u32;
        let height = 13u32;
        let stride = width * 4 + 20; // 88 bytes with 20-byte row padding
        let tight_len = ((height - 1) * stride + width * 4) as usize;

        for format in [PixelFormat::Bgrx, PixelFormat::Rgbx] {
            let mut buf = vec![0xaa; tight_len];
            let mut sums = [0u64; 3];
            for y in 0..height {
                for x in 0..width {
                    let rgb = [
                        ((x * 13 + y * 5) % 256) as u8,
                        ((x * 7 + y * 17) % 256) as u8,
                        ((x * 3 + y * 19) % 256) as u8,
                    ];
                    let off = (y * stride + x * 4) as usize;
                    buf[off..off + 4].copy_from_slice(&encode_pixel(format, rgb));
                    for i in 0..3 {
                        sums[i] += u64::from(rgb[i]);
                    }
                }
            }
            let view = FrameView::new(&buf, width, height, stride, format, Transform::Normal)?;
            assert_eq!(view.logical_size(), [width, height]);

            let n = u64::from(width * height);
            let expected = sums.map(|v| ((v + n / 2) / n) as u8);
            assert_eq!(
                view.mean_rect(Rect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: height,
                })?,
                expected
            );
            assert_eq!(view.rgb_at(0, 0), Some([0, 0, 0]));
            assert_eq!(view.rgb_at(width, 0), None);
        }
        Ok(())
    }

    #[test]
    fn rejects_zero_dimensions_short_buffers_and_invalid_strides() {
        let buf = vec![0u8; 64];
        assert!(FrameView::new(&buf, 0, 4, 16, PixelFormat::Bgrx, Transform::Normal).is_err());
        assert!(FrameView::new(&buf, 4, 0, 16, PixelFormat::Bgrx, Transform::Normal).is_err());
        assert!(
            FrameView::new(
                &buf,
                32768,
                1,
                32768 * 4,
                PixelFormat::Bgrx,
                Transform::Normal
            )
            .is_err()
        );
        assert!(FrameView::new(&buf, 4, 4, 12, PixelFormat::Bgrx, Transform::Normal).is_err());
        // Tight length for 4x4 with stride 20 is 3*20 + 16 = 76; 75 must fail.
        let short = vec![0u8; 75];
        assert!(FrameView::new(&short, 4, 4, 20, PixelFormat::Bgrx, Transform::Normal).is_err());
        let exact = vec![0u8; 76];
        assert!(FrameView::new(&exact, 4, 4, 20, PixelFormat::Bgrx, Transform::Normal).is_ok());
        assert!(area_rect(Area([50, 50, 50, 100]), 1920, 1080).is_err());
        assert!(area_rect(Area([60, 10, 40, 90]), 1920, 1080).is_err());
    }

    #[test]
    fn area_scales_to_buffer_pixels_and_rotates_cleanly() -> Result<()> {
        // 5120x2160 physical buffer (e.g. 3413x1440 logical @ 150% scale)
        assert_eq!(
            area_rect(Area([25, 50, 75, 100]), 5120, 2160)?,
            Rect {
                x: 1280,
                y: 1080,
                w: 2560,
                h: 1080,
            }
        );

        // 4x2 quadrant buffer where each 2x1 quadrant has a distinct primary color:
        // (bx<2, by=0) -> R, (bx>=2, by=0) -> G, (bx<2, by=1) -> B, (bx>=2, by=1) -> W
        let (buf_w, buf_h) = (4u32, 2u32);
        let stride = buf_w * 4;
        let mut buf = vec![0u8; (buf_h * stride) as usize];
        let color_for = |bx: u32, by: u32| -> Rgb {
            match (bx >= 2, by >= 1) {
                (false, false) => [200, 0, 0],
                (true, false) => [0, 200, 0],
                (false, true) => [0, 0, 200],
                (true, true) => [200, 200, 200],
            }
        };
        for by in 0..buf_h {
            for bx in 0..buf_w {
                let off = (by * stride + bx * 4) as usize;
                buf[off..off + 4]
                    .copy_from_slice(&encode_pixel(PixelFormat::Rgbx, color_for(bx, by)));
            }
        }

        for raw in 0..8u32 {
            let tr = Transform::from_spa(raw);
            let view = FrameView::new(&buf, buf_w, buf_h, stride, PixelFormat::Rgbx, tr)?;
            let [lw, lh] = view.logical_size();
            // Check orientation against independent expected corners. A
            // full-frame mean alone cannot detect swapped rotations.
            let top_left = [
                (0, 0),
                (0, 1),
                (3, 1),
                (3, 0),
                (3, 0),
                (0, 0),
                (0, 1),
                (3, 1),
            ][raw as usize];
            assert_eq!(view.rgb_at(0, 0), Some(color_for(top_left.0, top_left.1)));
            let swapped = matches!(
                tr,
                Transform::Rotate90
                    | Transform::Rotate270
                    | Transform::Flipped90
                    | Transform::Flipped270
            );
            assert_eq!(
                [lw, lh],
                if swapped {
                    [buf_h, buf_w]
                } else {
                    [buf_w, buf_h]
                }
            );

            // Every logical pixel must map to a unique buffer pixel in-bounds.
            let mut seen = std::collections::BTreeSet::new();
            for ly in 0..lh {
                for lx in 0..lw {
                    let [bx, by] = tr.to_buffer(lx, ly, buf_w, buf_h);
                    assert!(bx < buf_w && by < buf_h);
                    assert!(seen.insert((bx, by)));
                    assert_eq!(view.rgb_at(lx, ly), Some(color_for(bx, by)));
                }
            }
            assert_eq!(seen.len(), (buf_w * buf_h) as usize);

            // Full-frame mean is invariant under all 8 transforms: ([200+0+0+200]/4 = 100, ...).
            assert_eq!(
                view.mean_rect(Rect {
                    x: 0,
                    y: 0,
                    w: lw,
                    h: lh,
                })?,
                [100, 100, 100]
            );
        }
        assert_eq!(Transform::from_spa(99), Transform::Normal);
        Ok(())
    }
}

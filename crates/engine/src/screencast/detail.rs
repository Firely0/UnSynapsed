//! Precise per-light reads inside one shared screen region. Store offsets
//! relative to the cropped buffer, never a borrowed pixel or raw pointer.
use super::{
    Tile,
    frame::{Damage, FrameView, Rect, Transform},
};
use crate::studio::{Rgb, ambient::Detail};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, ops::Range, sync::Arc};

struct Cell {
    rect: Rect,
    taps: Range<usize>,
}

struct Plan {
    region: Rect,
    geometry: ([u32; 3], Transform),
    cells: Vec<Cell>,
    offsets: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Footprints {
    // Two players can use exactly the same location. The fastest requested
    // frame supplies both, and removing one subscriber cannot starve the other.
    readers: BTreeMap<Tile, usize>,
    side: usize,
    plan: Option<Plan>,
    pub(super) colors: Option<Arc<Detail>>,
}

impl Footprints {
    pub(super) fn add(&mut self, tiles: &[Tile]) {
        for &tile in tiles {
            *self.readers.entry(tile).or_default() += 1;
        }
    }

    pub(super) fn remove(&mut self, tiles: &[Tile]) {
        for tile in tiles {
            if let std::collections::btree_map::Entry::Occupied(mut entry) =
                self.readers.entry(*tile)
            {
                *entry.get_mut() -= 1;
                if *entry.get() == 0 {
                    entry.remove();
                }
            }
        }
    }

    /// Reserve a portion of this area's allowance for the device-wide
    /// mean. When too many lights are active for even one tap apiece, all
    /// use the same bounded, area-weighted grid instead of dropping lights.
    pub(super) fn configure(&mut self, quota: usize) -> bool {
        let count = self.readers.len();
        let budget = quota - (quota / 6).max(1).min(quota);
        let side = match budget.checked_div(count).unwrap_or(0) {
            25.. => 5,
            9.. => 3,
            1.. => 1,
            _ => 0,
        };
        if side == self.side
            && (side == 0
                || self
                    .colors
                    .as_ref()
                    .is_some_and(|m| m.keys().eq(self.readers.keys())))
        {
            return false;
        }
        self.side = side;
        self.plan = None;
        self.colors = None;
        true
    }
    pub(super) fn cost(&self) -> usize {
        self.side * self.side * self.readers.len()
    }

    fn prepare(&self, region: Rect, view: &FrameView<'_>) -> Result<Plan> {
        let mut offsets = Vec::with_capacity(self.cost());
        let mut cells = Vec::with_capacity(self.readers.len());
        for &tile in self.readers.keys() {
            let [x, y, r, b] = tile.pixels([region.w as usize, region.h as usize]);
            let rect = Rect {
                x: region.x + x as u32,
                y: region.y + y as u32,
                w: (r - x) as u32,
                h: (b - y) as u32,
            };
            // A subpixel or narrow light must not spill into its neighbor.
            let side = (self.side as u32).min(match rect.w.min(rect.h) {
                5.. => 5,
                3.. => 3,
                _ => 1,
            });
            let start = offsets.len();
            for row in 0..side {
                let sy = rect.y + (2 * row + 1) * rect.h / (2 * side);
                for col in 0..side {
                    let sx = rect.x + (2 * col + 1) * rect.w / (2 * side);
                    offsets.push(
                        view.offset(sx, sy)
                            .ok_or_else(|| anyhow::anyhow!(super::REGION))?,
                    );
                }
            }
            cells.push(Cell {
                rect,
                taps: start..offsets.len(),
            });
        }
        Ok(Plan {
            region,
            geometry: view.geometry(),
            cells,
            offsets,
        })
    }

    pub(super) fn update(
        &mut self,
        region: Rect,
        view: &FrameView<'_>,
        mut damage: Damage,
    ) -> Result<()> {
        if self.side == 0 {
            return Ok(());
        }
        if self
            .plan
            .as_ref()
            .is_none_or(|p| p.region != region || p.geometry != view.geometry())
        {
            self.plan = Some(self.prepare(region, view)?);
            damage = Damage::Full;
        }
        let plan = self.plan.as_ref().unwrap();
        if !plan.cells.iter().any(|c| damage.affects(c.rect)) {
            return Ok(());
        }
        let colors = self.colors.get_or_insert_with(|| {
            Arc::new(self.readers.keys().map(|&k| (k, [[0; 3]; 2])).collect())
        });
        let mut scratch = [Rgb::default(); 25];
        for (value, cell) in Arc::make_mut(colors).values_mut().zip(&plan.cells) {
            if !damage.affects(cell.rect) {
                continue;
            }
            let taps = &plan.offsets[cell.taps.clone()];
            ensure!((1..=scratch.len()).contains(&taps.len()), super::REGION);
            for (dst, &offset) in scratch.iter_mut().zip(taps) {
                *dst = view
                    .rgb_offset(offset)
                    .ok_or_else(|| anyhow::anyhow!(super::REGION))?;
            }
            *value = Tile::means(scratch[..taps.len()].iter().copied());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        screencast::{
            Simulated,
            frame::{MAX_POINTS, PixelFormat, Transform},
        },
        studio::{
            Layer, Output, Timeline,
            ambient::{Projection, Rate, Tuning, View},
            layout,
            quick::{Area, Live},
        },
    };
    use std::{
        cell::Cell,
        time::{Duration, Instant},
    };
    const FULL: Area = Area([0, 0, 100, 100]);

    fn arrangement() -> Result<BTreeMap<Output, View>> {
        View::arrange(
            &[
                (0x226, 1, -750),
                (0x78, 0, -250),
                (0x253, 1, 250),
                (0xf0d, 0, 750),
            ]
            .map(|(pid, id, x)| {
                (
                    Output::Product(pid),
                    ([x, 0], layout::find(pid, id).unwrap().size),
                )
            })
            .into(),
        )
    }

    #[test]
    fn neighboring_keys_remain_separate_in_a_shared_region() -> Result<()> {
        let views = arrangement()?;
        let layout = layout::find(0x226, 1).unwrap();
        let keys = Projection::new(views[&Output::Product(0x226)], layout, true, Rate::FIVE);
        let strip = Projection::new(
            views[&Output::Product(0xf0d)],
            layout::find(0xf0d, 0).unwrap(),
            true,
            Rate::FIVE,
        );
        let (mut first, worker) = Simulated::start_with(FULL, Some(Rate::FIVE));
        first.set_projection([FULL].into(), Some(&keys));
        let current = std::sync::Mutex::new(Arc::downgrade(&first.session));
        let mut next = crate::screencast::Subscription::subscribe(
            &current,
            [FULL].into(),
            Some(Rate::FIVE),
            crate::screencast::PRIVATE,
            |_, _| panic!("second portal"),
        )?;
        next.set_projection([FULL].into(), Some(&strip));
        let reads = Cell::new(0usize);
        // At 5120x2160, F2 and F3 cover disjoint x ranges about 134..186
        // and 188..241. Both collapsed onto the same two tiles in a 40x24
        // grid. Use a compact, padded source with the same horizontal scale.
        let width = 5120usize;
        let stride = 4 * width + 64;
        let mut data = vec![0; stride * 96];
        for line in data.chunks_exact_mut(stride) {
            for (x, pixel) in line[..4 * width].chunks_exact_mut(4).enumerate() {
                pixel.copy_from_slice(if x < 187 {
                    &[1, 15, 226, 0]
                } else {
                    &[233, 65, 11, 0]
                });
            }
        }
        let now = Instant::now();
        let deliver = |at, damage| -> Result<usize> {
            reads.set(0);
            let frame = FrameView::new(
                &data,
                width as u32,
                96,
                stride as u32,
                PixelFormat::Bgrx,
                Transform::Normal,
            )?
            .counted(&reads);
            assert!(
                worker
                    .samples
                    .lock()
                    .unwrap()
                    .read_if_due(at, damage, || Ok(frame))?
            );
            Ok(reads.get())
        };
        let points = deliver(now, Damage::Full)?;
        assert!(points <= MAX_POINTS);
        let colors = first.spatial().unwrap().unwrap();
        let detail = colors.detail.unwrap();
        assert_eq!(detail.len(), 164 + 15);
        assert!(Arc::ptr_eq(
            &detail,
            &next.spatial().unwrap().unwrap().detail.unwrap()
        ));
        let mut timeline = Timeline {
            level: 100,
            ..Default::default()
        };
        let mut layer = Layer::new(crate::studio::Kind::Static, timeline.length);
        layer.quick = Some(Live {
            rate: Default::default(),
            screen: Some(FULL),
            random: false,
            argb_fps: None,
        });
        layer.projection = Some(keys);
        layer.ambient_average = Some(layer.projection.as_mut().unwrap().apply_detail(
            &colors.grid,
            Some(&detail),
            None,
        ));
        timeline.layers = vec![layer];
        for (id, rgb) in [(0x104, [226, 15, 1]), (0x105, [11, 65, 233])] {
            let cell = layout.visible().find(|c| c.id == id).unwrap();
            assert_eq!(timeline.pixel(0, cell.region, layout, cell, 0.)?, rgb);
        }
        assert_eq!(deliver(now + Duration::from_secs(1), Damage::Still)?, 0);
        assert!(Arc::ptr_eq(
            &detail,
            &first.spatial().unwrap().unwrap().detail.unwrap()
        ));
        let reads = deliver(
            now + Duration::from_secs(2),
            Damage::Changed(Rect {
                x: 154,
                y: 28,
                w: 1,
                h: 1,
            }),
        )?;
        assert!(reads <= 10, "A single light cost {reads} reads");
        drop(next);
        assert!(first.spatial().unwrap().is_some());
        assert!(deliver(now + Duration::from_secs(3), Damage::Still)? <= MAX_POINTS);
        assert_eq!(first.spatial().unwrap().unwrap().detail.unwrap().len(), 164);
        Ok(())
    }

    #[test]
    fn all_full_size_keyboard_samples_land_inside_their_physical_keys() -> Result<()> {
        let views = arrangement()?;
        let layout = layout::find(0x226, 1).unwrap();
        let keyboard = Projection::new(views[&Output::Product(0x226)], layout, true, Rate::FIVE);
        let boxes: std::collections::BTreeSet<_> = keyboard
            .footprints
            .iter()
            .map(|k| k.pixels([5120, 2160]))
            .collect();
        assert_eq!(boxes.len(), 164);
        assert!(
            boxes
                .iter()
                .all(|&[x, y, r, b]| x < r && y < b && r <= 1280 && b <= 2160)
        );
        Ok(())
    }

    #[test]
    fn precise_means_and_offsets_honor_rotation_stride_damage_and_linear_light() -> Result<()> {
        let layout = layout::find(0x226, 1).unwrap();
        let mut keyboard = Projection::new(View::WHOLE, layout, true, Rate::TEN);
        keyboard.tune(Tuning {
            linear: true,
            ..Default::default()
        })?;
        let one = &keyboard.footprints[..1];
        let mut probes = Footprints::default();
        probes.add(one);
        assert!(probes.configure(256));
        assert_eq!(probes.side, 5);
        let rect = Rect {
            x: 2,
            y: 1,
            w: 415,
            h: 180,
        };
        let stride = 4 * 192 + 12;
        let mut data = vec![0; stride as usize * 430];
        fn frame(data: &[u8]) -> Result<FrameView<'_>> {
            FrameView::new(
                data,
                192,
                430,
                4 * 192 + 12,
                PixelFormat::Rgbx,
                Transform::Rotate90,
            )
        }
        let plan = probes.prepare(rect, &frame(&data)?)?;
        let taps = plan.offsets.len();
        assert!(matches!(taps, 1 | 9 | 25));
        for &offset in plan.offsets.iter().take(taps.div_ceil(2)) {
            data[offset..offset + 3].fill(255);
        }
        let frame = frame(&data)?;
        probes.update(rect, &frame, Damage::Full)?;
        let held = probes.colors.clone().unwrap();
        let [encoded, linear] = held[&one[0]];
        assert_eq!(
            encoded,
            [((255 * taps.div_ceil(2) + taps / 2) / taps) as u8; 3]
        );
        assert!(linear[0] >= encoded[0]);
        probes.update(
            rect,
            &frame,
            Damage::Changed(Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            }),
        )?;
        assert!(Arc::ptr_eq(&held, probes.colors.as_ref().unwrap()));
        let wider_stride = stride + 24;
        let all_new = vec![41; wider_stride as usize * 430];
        let changed = FrameView::new(
            &all_new,
            192,
            430,
            wider_stride,
            PixelFormat::Bgrx,
            Transform::Rotate90,
        )?;
        probes.update(rect, &changed, Damage::Still)?;
        assert_eq!(probes.colors.as_ref().unwrap()[&one[0]], [[41; 3]; 2]);
        assert_eq!(held[&one[0]][0], encoded);
        probes.add(one);
        probes.remove(one);
        assert!(!probes.configure(256));
        probes.remove(one);
        assert!(probes.configure(256));
        assert!(probes.colors.is_none());
        Ok(())
    }
}

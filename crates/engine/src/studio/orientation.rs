//! Quarter turns use the same downward-positive Y axis as the editor.
//! Only display and sample coordinates move. A cell keeps its visual ID,
//! scan code and every physical LED address in the original layout.
use super::*;
use ambient::Placement;

/// Local layout geometry, independent of the connection and wire map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    /// Local ordinal. The primary drawing has number one and no override.
    pub number: u16,
    pub orientation: Orientation,
    pub placement: Option<Placement>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Orientation {
    #[default]
    Upright,
    Right,
    Inverted,
    Left,
}

impl Orientation {
    pub const ALL: [Self; 4] = [Self::Upright, Self::Right, Self::Inverted, Self::Left];

    pub fn degrees(self) -> u16 {
        self as u16 * 90
    }
    pub fn inverse(self) -> Self {
        Self::ALL[(4 - self as usize) % 4]
    }
    pub fn then(self, turn: Self) -> Self {
        Self::ALL[(self as usize + turn as usize) % 4]
    }
    pub fn size<T>(self, [w, h]: [T; 2]) -> [T; 2] {
        match self {
            Self::Right | Self::Left => [h, w],
            _ => [w, h],
        }
    }
    pub fn vector(self, [x, y]: [f32; 2]) -> [f32; 2] {
        match self {
            Self::Upright => [x, y],
            Self::Right => [-y, x],
            Self::Inverted => [-x, -y],
            Self::Left => [y, -x],
        }
    }
    /// Convert a cell's center and dimensions to the rotated rectangle.
    pub fn cell(self, [w, h]: [u16; 2], [x, y, dx, dy]: [u16; 4]) -> [u16; 4] {
        let [a, b] = self.size([dx, dy]);
        let [x, y] = match self {
            Self::Upright => [x, y],
            Self::Right => [h.saturating_sub(y), x],
            Self::Inverted => [w.saturating_sub(x), h.saturating_sub(y)],
            Self::Left => [y, w.saturating_sub(x)],
        };
        [x, y, a, b]
    }
}

impl Timeline {
    pub fn orientation(&self, target: Output) -> Orientation {
        self.orientations.get(&target).copied().unwrap_or_default()
    }
    pub fn layer_orientation(&self, layer: &Layer) -> Orientation {
        if let Some(d) = layer.instance {
            return d.orientation;
        }
        layer
            .target
            .map(|target| self.orientation(target))
            .or_else(|| self.orientations.values().next().copied())
            .unwrap_or_default()
    }
    pub fn rotate(&mut self, target: Output, turn: Orientation) {
        let next = self.orientation(target).then(turn);
        if next == Orientation::Upright {
            self.orientations.remove(&target);
        } else {
            self.orientations.insert(target, next);
        }
        if let (Some(center), Some(extent)) = (
            self.positions.get_mut(&target),
            self.extents.get_mut(&target),
        ) {
            *extent = turn.size(*extent);
            *center = Placement {
                center: *center,
                extent: *extent,
            }
            .constrained()
            .center;
        }
    }

    pub fn has_canvas_center(&self) -> bool {
        self.layers.iter().any(|l| l.motion.canvas_center.is_some())
    }
    pub fn has_orientation(&self) -> bool {
        !self.orientations.is_empty()
            || self.has_canvas_center()
            || self.layers.iter().any(|l| l.instance.is_some())
    }

    pub(super) fn check_geometry(&self) -> Result<()> {
        let mut drawings = BTreeMap::new();
        ensure!(
            self.layers
                .iter()
                .all(|l| l.instance.is_none_or(|i| l.target.is_some()
                    && (2..=512).contains(&i.number)
                    && drawings
                        .insert((l.target, i.number), i)
                        .is_none_or(|old| old == i)
                    && i.placement.is_none_or(|p| p == p.constrained())))
                && self.orientations.len() <= 512
                && self.positions.len()
                    + self
                        .orientations
                        .keys()
                        .filter(|k| !self.positions.contains_key(k))
                        .count()
                    <= 512,
            "Invalid Studio device position"
        );
        Ok(())
    }

    /// The renderer and the center picker both use a timeline filtered to
    /// one device. Room centers can lie off the edge of that device.
    fn display(&self, layer: &Layer, layout: &layout::Layout) -> (Orientation, [f32; 2], [f32; 2]) {
        let target = layer
            .target
            .or_else(|| self.positions.keys().next().copied())
            .or_else(|| self.orientations.keys().next().copied());
        let turn = self.layer_orientation(layer);
        if let Some(p) = layer.instance.and_then(|d| d.placement) {
            return (
                turn,
                p.center.map(f32::from),
                p.extent.map(|n| f32::from(n.max(1))),
            );
        }
        let center = target
            .and_then(|t| self.positions.get(&t))
            .copied()
            .unwrap_or_default();
        let extent = target
            .and_then(|t| self.extents.get(&t))
            .copied()
            .unwrap_or_else(|| ambient::default_extent(turn.size(layout.size), 1));
        (
            turn,
            center.map(f32::from),
            extent.map(|n| f32::from(n.max(1))),
        )
    }

    pub fn local_center(&self, layer: &Layer, layout: &layout::Layout) -> [f32; 2] {
        let size = layout.size.map(f32::from);
        let Some(anchor) = layer.motion.canvas_center else {
            return std::array::from_fn(|i| size[i] * f32::from(layer.motion.center[i]) / 1000.);
        };
        let (turn, at, extent) = self.display(layer, layout);
        let delta = turn.inverse().vector(std::array::from_fn(|i| {
            (f32::from(anchor[i]) - at[i]) / extent[i]
        }));
        std::array::from_fn(|i| (0.5 + delta[i]) * size[i])
    }

    pub fn canvas_point(
        &self,
        layer: &Layer,
        layout: &layout::Layout,
        point: [f32; 2],
    ) -> [f32; 2] {
        let (turn, at, extent) = self.display(layer, layout);
        let f = turn.vector(std::array::from_fn(|i| {
            point[i] / f32::from(layout.size[i].max(1)) - 0.5
        }));
        std::array::from_fn(|i| at[i] + f[i] * extent[i])
    }

    pub(super) fn offset(
        &self,
        layer: &Layer,
        layout: &layout::Layout,
        [x, y, _, _]: [u16; 4],
    ) -> [f32; 2] {
        if let Some(anchor) = layer.motion.canvas_center {
            let pt = self.canvas_point(layer, layout, [x, y].map(f32::from));
            return std::array::from_fn(|i| (pt[i] - f32::from(anchor[i])) / 1250.);
        }
        let [cx, cy] = self.local_center(layer, layout);
        let delta = [(f32::from(x) - cx) / 4096., (f32::from(y) - cy) / 4096.];
        self.layer_orientation(layer).vector(delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_turn_reverses_on_the_original_visual_and_physical_cell() {
        for model in layout::design::models() {
            for (_, board) in layout::design::variants(model) {
                for turn in Orientation::ALL {
                    assert_eq!(turn.then(turn.inverse()), Orientation::Upright);
                    for cell in board.visible() {
                        let bounds = turn.cell(board.size, cell.bounds);
                        assert_eq!(
                            turn.inverse().cell(turn.size(board.size), bounds),
                            cell.bounds
                        );
                        assert_eq!(turn.inverse().vector(turn.vector([4., -12.])), [4., -12.]);
                    }
                }
            }
        }
    }

    #[test]
    fn a_rotated_wave_uses_the_displayed_axis_and_keeps_the_wire_selection() -> Result<()> {
        let id = Output::Product(0x028d);
        let map = layout::find(0x028d, 1).unwrap();
        let mut scene = Timeline::default();
        let layer = &mut scene.layers[0];
        layer.change(Kind::Wave);
        layer.target = Some(id);
        layer.pixels = Some(layout::Selection {
            layout: 1,
            cells: map.all(),
        });
        let original = scene.clone();
        scene.rotate(id, Orientation::Right);
        scene.validate()?;
        let mut equivalent = original.clone();
        equivalent.layers[0].angle = 270;
        let mut changed = 0;
        for cell in map.visible() {
            let sample = |t: &Timeline| t.pixel(790, cell.region, map, cell, 0.);
            let actual = sample(&scene)?;
            let expected = sample(&equivalent)?;
            assert!(
                actual
                    .into_iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 1)
            );
            changed += usize::from(actual != sample(&original)?);
        }
        assert!(changed > 40);
        scene.rotate(id, Orientation::Left);
        assert_eq!(original, scene);
        Ok(())
    }

    #[test]
    fn mixed_layout_backup_preserves_room_centers_outside_the_selected_device() -> Result<()> {
        let a = Output::Product(0x028d);
        let b = Output::Product(0x026c);
        let mut scene = Timeline {
            positions: [(a, [-500, 0]), (b, [500, 0])].into(),
            extents: [(a, [800, 300]), (b, [780, 350])].into(),
            layers: [a, b]
                .map(|t| {
                    let mut layer = Layer::new(Kind::Wheel, 4000);
                    layer.target = Some(t);
                    let Output::Product(model) = t else {
                        unreachable!()
                    };
                    layer.pixels = Some(layout::Selection {
                        layout: 1,
                        cells: layout::find(model, 1).unwrap().all(),
                    });
                    layer.motion.canvas_center = Some([100, -140]);
                    layer
                })
                .into(),
            ..Default::default()
        };
        let before = scene.layers.clone();
        scene.rotate(a, Orientation::Right);
        scene.rotate(b, Orientation::Left);
        assert_eq!(scene.layers, before);
        assert_eq!(scene.extents[&a], [300, 800]);
        scene.validate()?;
        let backup = exchange::Backup::new([("Desk".to_owned(), scene.clone())].into())?;
        let mut data = serde_json::to_value(backup)?;
        assert_eq!(data["version"], 5);
        let restored =
            serde_json::from_value::<exchange::Backup>(data.clone())?.into_timelines()?;
        assert_eq!(restored["Desk"], scene);
        for target in [a, b] {
            let t = scene.selected(target);
            assert_eq!(t.orientations.len(), 1);
            let Output::Product(model) = target else {
                unreachable!()
            };
            let map = layout::find(model, 1).unwrap();
            let c = t.local_center(&t.layers[0], map);
            assert!(c[1] < 0.);
            let cell = map.visible().next().unwrap();
            let [x, y, _, _] = cell.bounds;
            let turn = t.orientation(target);
            let expected = turn.vector([x as f32 - c[0], y as f32 - c[1]]);
            let measured = t.offset(&t.layers[0], map, cell.bounds);
            assert_eq!(measured[0].signum(), expected[0].signum());
            assert_eq!(measured[1].signum(), expected[1].signum());
        }
        data["version"] = 4.into();
        assert!(
            serde_json::from_value::<exchange::Backup>(data)?
                .into_timelines()
                .is_err()
        );
        scene.layers[0].motion.canvas_center = Some([1001, 0]);
        assert!(scene.validate().is_err());
        scene.layers[0].motion.canvas_center = None;
        scene
            .orientations
            .extend((0..513).map(|n| (Output::Product(n), Orientation::Left)));
        assert!(scene.validate().is_err());
        Ok(())
    }
}

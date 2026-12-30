//! Audio lighting uses the same drawing, orientation and device masks as
//! the rest of Studio. The output is selected in the running app only.
use super::*;
use crate::meter::{Mode, Signal};

impl Group {
    /// Compute default desk positions before discarding the other targets.
    /// A saved position or a separate drawing always overrides this default.
    pub(super) fn audio_origins(&self) -> BTreeMap<Output, [i16; 2]> {
        if self.targets.len() == 1 || !self.targets.values().any(Program::audio) {
            return BTreeMap::new();
        }
        ambient::origins(&self.targets.keys().copied().collect(), &BTreeMap::new())
    }
}

impl Timeline {
    pub(super) fn band(&self, layer: &Layer, signal: Signal, size: [u16; 2]) -> f32 {
        if signal.mode() != Mode::Desk {
            return signal.level();
        }
        if let Some(p) = layer.instance.and_then(|d| d.placement) {
            return signal.placed(p.center[0], p.extent[0]).level();
        }
        let target = layer
            .target
            .or_else(|| self.positions.keys().next().copied());
        let saved = target.and_then(|t| self.positions.get(&t));
        let Some(center) = saved
            .map(|v| v[0])
            .or_else(|| layer.audio_origin.map(|v| v.0))
        else {
            return signal.level();
        };
        let extent = target
            .and_then(|t| self.extents.get(&t))
            .copied()
            .unwrap_or_else(|| {
                let count = layer
                    .audio_origin
                    .map_or(self.positions.len(), |v| usize::from(v.1));
                ambient::default_extent(size, count)
            });
        signal.placed(center, extent[0]).level()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> Timeline {
        Timeline {
            layers: vec![Layer::new(Kind::Audio, 4000)],
            ..Default::default()
        }
    }

    #[test]
    fn calibrated_colors_replace_only_live_audio_and_keep_gain_opacity_and_pixel_masks()
    -> Result<()> {
        use crate::meter::Energy;
        let mut t = scene();
        let mut base = Layer::new(Kind::Static, 4000);
        base.stops.insert(0, [16, 44, 12]);
        t.layers.push(base);
        t.layers[0].motion.palette = true;
        t.layers[0].motion.set_audio_gain(400);
        t.layers[0].opacity = 50;
        let encoded = serde_json::to_vec(&t)?;
        let expected = t.sample(0, 1, 0, None, 0.25)?;
        let e = Energy::simulated(100, 50, false, None);
        let frame = Signal::analyzed(e);
        let blended = lerp([16, 44, 12], e.color(1.), 0.5);
        for zone in 0..8 {
            assert_eq!(t.sample(0, 1, zone, None, frame.zone(zone, 8))?, blended);
        }
        assert_ne!(blended, expected);
        assert_eq!(t.sample(0, 1, 0, None, 0.25)?, expected);
        assert_eq!(serde_json::to_vec(&t)?, encoded);
        let map = layout::find(0x028d, 1).unwrap();
        let mut cells = map.visible();
        let selected = cells.next().unwrap();
        let other = cells.next().unwrap();
        t.layers[0].pixels = Some(layout::Selection {
            layout: 1,
            cells: [selected.id].into(),
        });
        assert_eq!(t.pixel(0, selected.region, map, selected, frame)?, blended);
        assert_eq!(t.pixel(0, other.region, map, other, frame)?, [16, 44, 12]);
        Ok(())
    }

    fn bass(mode: Mode) -> Signal {
        Signal::synthetic(
            mode,
            1.,
            std::array::from_fn(|i| if i < 16 { 60 } else { 0 }),
        )
    }

    #[test]
    fn each_keyboard_rotation_moves_only_the_sounding_bands_and_preserves_the_selection()
    -> Result<()> {
        let target = Output::Product(0x028d);
        for (id, map) in layout::variants(0x028d) {
            for turn in Orientation::ALL {
                let mut t = scene();
                t.layers[0].target = Some(target);
                t.orientations.insert(target, turn);
                t.layers[0].pixels = Some(layout::Selection {
                    layout: id,
                    cells: map.all(),
                });
                t.validate()?;
                let mut count = [0, 0];
                for c in map.visible() {
                    let [x, _, w, _] = turn.cell(map.size, c.bounds);
                    let width = turn.size(map.size)[0];
                    let left = x.saturating_sub(w / 2);
                    let right = left + w;
                    if left * 2 < width && right * 2 > width {
                        continue;
                    }
                    let low = right * 2 <= width;
                    let full = t.pixel(0, c.region, map, c, 1.)?;
                    assert_ne!(full, [0; 3]);
                    assert_eq!(t.pixel(0, c.region, map, c, bass(Mode::Peak))?, full);
                    let sample = |t: &Timeline| t.pixel(0, c.region, map, c, bass(Mode::Spectrum));
                    assert_eq!(sample(&t)?, if low { full } else { [0; 3] });
                    count[usize::from(low)] += 1;
                    t.layers[0].pixels.as_mut().unwrap().cells.remove(&c.id);
                    assert_eq!(sample(&t)?, [0; 3]);
                    t.layers[0].pixels.as_mut().unwrap().cells.insert(c.id);
                }
                assert!(count.into_iter().all(|n| n > 14));
            }
        }
        Ok(())
    }

    #[test]
    fn routed_desk_defaults_and_saved_positions_assign_distinct_ranges_to_outputs() -> Result<()> {
        use std::time::Instant;
        for arranged in [true, false] {
            let mut t = scene();
            if arranged {
                t.positions = [(Output::Mouse, [500, 0]), (Output::Dock, [-500, 0])].into();
            }
            let encoded = serde_json::to_vec(&t)?;
            let targets = [Output::Mouse, Output::Dock]
                .map(|target| (target, Program::Layers(t.clone())))
                .into();
            let mut g = Group {
                pid: 0,
                slot: 0,
                token: 1,
                targets,
                replacing: Default::default(),
                panels: Default::default(),
                start: Instant::now(),
            };
            g.route()?;
            for (id, p) in g.targets {
                let Program::Layers(t) = p else {
                    unreachable!()
                };
                let low = (id == Output::Mouse) != arranged;
                let lit = t.sample(0, 1, 0, None, bass(Mode::Desk))? != [0; 3];
                assert_eq!(lit, low);
                assert_ne!(t.sample(0, 1, 0, None, bass(Mode::Spectrum))?, [0; 3]);
                let wire = serde_json::to_vec(&t)?;
                assert!(!String::from_utf8_lossy(&wire).contains("audio_origin"));
                if !arranged {
                    assert_eq!(wire, encoded);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn separate_drawings_take_precedence_and_unlit_zones_respect_the_blend() -> Result<()> {
        let target = Output::Product(0x028d);
        let map = layout::find(0x028d, 1).unwrap();
        let mut t = scene();
        t.layers[0].target = Some(target);
        t.positions.insert(target, [-500, 0]);
        t.extents.insert(target, [1000, 1000]);
        for duplicate in [false, true] {
            if duplicate {
                t.layers[0].instance = Some(Instance {
                    number: 2,
                    orientation: Orientation::Inverted,
                    placement: Some(ambient::Placement {
                        center: [500, 0],
                        extent: [1000, 1000],
                    }),
                });
            }
            t.validate()?;
            for c in map.visible() {
                let value = t.pixel(0, c.region, map, c, bass(Mode::Desk))?;
                assert_eq!(value == [0; 3], duplicate);
            }
        }
        let mut t = scene();
        t.layers[0].motion.palette = true;
        t.layers[0].blend = Blend::Add;
        let mut layer = Layer::new(Kind::Static, 4000);
        layer.stops.insert(0, [23; 3]);
        t.layers.push(layer);
        for zone in 0..8 {
            let selected = bass(Mode::Spectrum).zone(zone, 8);
            let value = t.sample(0, 1, zone, None, selected)?;
            assert_eq!(value == [23; 3], zone >= 4);
        }
        Ok(())
    }
}

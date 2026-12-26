//! Build a temporary Ambient program from checked catalog panels. Each
//! target still passes the ordinary profile, arrival and ownership checks.
use super::super::{FrameIssue, PRODUCTS, Panel, candidate, hanbo, nommo, strips};
use crate::studio::{
    Kind, Layer, Output, Program, Timeline,
    ambient::{Projection, Rate, View},
    layout::{self, Layout, Selection},
    quick::{Area, Live},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

impl Panel {
    fn ambient_layout(&self) -> Option<(Arc<Layout>, u8, bool)> {
        // These devices release frame ownership differently. The cooler
        // takes ownership before the first frame. The speakers cannot
        // read back the previous color. Leave their existing flows alone.
        if self.pid == hanbo::PID
            || nommo::supported(self.pid)
            || !candidate(self.pid)
            || self.zones.is_empty()
        {
            return None;
        }
        let (id, frames) = self.lighting_map()?;
        if !matches!(
            self.frame_check(),
            Ok(()) | Err(FrameIssue::ZonesOnly | FrameIssue::NoCustomFrame)
        ) {
            return None;
        }
        let model = PRODUCTS.get(&self.pid)?.model;
        let layout = if strips::spec(self.pid).is_some() {
            if !frames {
                return None;
            }
            Arc::new(self.port_map()?)
        } else {
            layout::shared(model, id)?
        };
        if layout.size.contains(&0)
            || layout.visible().next().is_none()
            || (frames && !layout.frames)
        {
            return None;
        }
        if !frames && !self.zones.values().all(|r| r.mask & 2 != 0) {
            return None;
        }
        Some((layout, id, frames))
    }

    /// Zero means the device can display a single average across its
    /// verified zones. It never grants per-LED output.
    pub fn ambient_lights(&self) -> Option<usize> {
        self.ambient_layout()
            .map(|(map, _, frames)| if frames { map.visible().count() } else { 0 })
    }
}

/// A single area is mapped across the selected device rectangles. Positions
/// come from Studio, extent and address selection from live catalog panels.
pub fn plan(
    targets: &BTreeMap<Output, (Panel, [i16; 2])>,
    area: Area,
    rate: Rate,
    spatial: bool,
) -> Result<BTreeMap<Output, Program>> {
    area.rect(100, 100)?;
    let mut items = BTreeMap::new();
    let mut layouts = BTreeMap::new();
    for (&output, (panel, position)) in targets {
        ensure!(
            PRODUCTS
                .get(&panel.pid)
                .is_some_and(|p| output == Output::Product(p.model)),
            "The lighting target changed."
        );
        let (layout, id, frames) = panel
            .ambient_layout()
            .context("Check the lighting layout and live frame support")?;
        items.insert(output, (*position, layout.size));
        layouts.insert(output, (panel, layout, id, frames));
    }
    let views = View::arrange(&items)?;
    let mut programs = BTreeMap::new();
    for (output, (panel, layout, id, frames)) in layouts {
        let mut timeline = Timeline {
            level: 100,
            ..Default::default()
        };
        let mut layer = Layer::new(Kind::Static, timeline.length);
        layer.target = Some(output);
        layer.quick = Some(Live {
            screen: Some(area),
            random: false,
        });
        if frames {
            layer.pixels = Some(Selection {
                layout: id,
                cells: layout.all(),
            });
        }
        let view = if spatial { views[&output] } else { View::WHOLE };
        layer.projection = Some(Projection::new(view, &layout, frames && spatial, rate));
        timeline.layers[0] = layer;
        let program = Program::Layers(timeline);
        ensure!(
            panel.supports(&program),
            "Check the lighting layout and live frame support"
        );
        programs.insert(output, program);
    }
    Ok(programs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::scenes::{Region, matrix};
    use crate::studio::ambient::{Grid, TILES, WIDTH};

    fn panel(pid: u16, id: u8, frames: bool, zone: u8) -> Panel {
        Panel {
            pid,
            receiver: None,
            slot: None,
            wiring: None,
            map: Some(matrix::Map {
                id,
                frames: frames.then_some(()).ok_or(FrameIssue::ZonesOnly),
                ports: None,
            }),
            zones: [(
                zone,
                Region {
                    tx: 31,
                    id: zone,
                    mask: if frames { 0x10b } else { 0xb },
                },
            )]
            .into(),
        }
    }

    #[test]
    fn only_confirmed_pixels_use_per_led_colors_and_no_scene_can_resume_capture() -> Result<()> {
        let monitor = Area([5, 15, 80, 100]);
        let keyboard = Output::Product(0x26c);
        let mouse = Output::Product(0x78);
        let keys = panel(0x26c, 1, true, 5);
        let logo = panel(0x78, 0, false, 4);
        assert!(keys.ambient_lights().unwrap() > 90);
        assert_eq!(logo.ambient_lights(), Some(0));
        let targets = [(keyboard, (keys, [-500, 0])), (mouse, (logo, [500, 0]))].into();
        let programs = plan(&targets, monitor, Rate::Five, true)?;
        let grid = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            }
        }));
        for (out, program) in programs {
            let Program::Layers(mut timeline) = program else {
                unreachable!()
            };
            let layer = &mut timeline.layers[0];
            assert_eq!(layer.pixels.is_some(), out == keyboard);
            assert_eq!(layer.quick.unwrap().screen, Some(monitor));
            let average = layer.projection.as_mut().unwrap().apply(&grid);
            if out == mouse {
                assert_eq!(average, [0, 0, 255]);
            } else {
                let map = layout::find(0x26c, 1).unwrap();
                let key = map.visible().find(|c| c.key == Some(4)).unwrap();
                assert_eq!(timeline.pixel(0, 5, map, key, 0.)?, [255, 0, 0]);
            }
            let reloaded: Timeline = serde_json::from_slice(&serde_json::to_vec(&timeline)?)?;
            assert!(reloaded.layers[0].quick.is_none() && reloaded.layers[0].projection.is_none());
        }
        let mut mono = plan(&targets, monitor, Rate::Two, false)?;
        for program in mono.values_mut() {
            let Program::Layers(t) = program else {
                unreachable!()
            };
            let p = t.layers[0].projection.as_mut().unwrap();
            assert_eq!(p.apply(&Grid([[1, 2, 3]; TILES])), [1, 2, 3]);
            assert_eq!(p.apply(&grid), [128, 0, 128]);
        }
        Ok(())
    }

    #[test]
    fn grouped_huntsman_viper_blade_and_stand_keep_their_separate_capabilities() -> Result<()> {
        // The Blade has a keyboard silhouette, but no verified frame route.
        let mut targets = BTreeMap::new();
        for (pid, id, zone, x, leds) in [
            (0x226, 1, 5, -750, 164),
            (0x78, 0, 4, -250, 0),
            (0x253, 1, 5, 250, 0),
            (0xf0d, 0, 5, 750, 15),
        ] {
            let device = panel(pid, id, leds > 0, zone);
            assert_eq!(device.ambient_lights(), Some(leds), "{pid:04X}");
            targets.insert(Output::Product(pid), (device, [x, 0]));
        }
        let plans = plan(&targets, Area([0, 0, 100, 100]), Rate::Ten, true)?;
        let grid = Grid(std::array::from_fn(|i| {
            let x = i % WIDTH;
            [(x / (WIDTH / 4)) as u8, 120, 240]
        }));
        for (out, program) in plans {
            let Program::Layers(mut timeline) = program else {
                unreachable!()
            };
            let layer = &mut timeline.layers[0];
            let (device, [x, _]) = &targets[&out];
            let map = layout::find(device.pid, device.lighting_map().unwrap().0).unwrap();
            assert_eq!(layer.pixels.is_some(), map.frames);
            let color = [((x + 750) / 500) as u8, 120, 240];
            assert_eq!(layer.projection.as_mut().unwrap().apply(&grid), color);
            if map.frames {
                for cell in map.visible() {
                    assert_eq!(timeline.pixel(0, 5, map, cell, 0.)?, color);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_offered_catalog_layout_builds_a_valid_program() {
        // Simulate the existing probe result. These checks cover layout
        // compatibility only, never a claim of connected hardware support.
        let mut modes = [0; 2];
        for product in PRODUCTS.values().filter(|p| candidate(p.pid)) {
            for (id, layout) in layout::variants(product.model) {
                let strips = strips::spec(product.pid).is_some();
                let mut device = panel(product.pid, id, layout.frames, if strips { 26 } else { 5 });
                if strips {
                    assert!(device.ambient_lights().is_none());
                    device.map.as_mut().unwrap().ports = Some(strips::Ports {
                        physical: [12, 0, 0, 0, 0, 0],
                        configured: [8, 0, 0, 0, 0, 0],
                    });
                    assert_eq!(device.ambient_lights(), Some(8));
                }
                if device.ambient_lights().is_none() {
                    assert!(product.pid == hanbo::PID || nommo::supported(product.pid));
                    continue;
                }
                let output = Output::Product(product.model);
                let targets = [(output, (device, [0, 0]))].into();
                let result = plan(&targets, Area([0, 0, 100, 100]), Rate::Five, true);
                assert!(result.is_ok(), "{:04X}.{id}", product.pid);
                modes[usize::from(layout.frames)] += 1;
            }
        }
        assert!(modes[0] > 0 && modes[1] > 0);
    }

    #[test]
    fn invalid_geometry_targets_and_missing_static_control_never_start() {
        let key = Output::Product(0x26c);
        let mut panel = panel(0x26c, 1, false, 5);
        let run = |target, p| {
            plan(
                &[(target, (p, [0, 0]))].into(),
                Area([0, 0, 100, 100]),
                Rate::Five,
                true,
            )
        };
        assert!(run(Output::Product(0x228), panel.clone()).is_err());
        panel.map.as_mut().unwrap().frames = Err(FrameIssue::Dimensions([1, 1]));
        assert!(run(key, panel.clone()).is_err());
        panel.map.as_mut().unwrap().frames = Err(FrameIssue::NoCustomFrame);
        panel.zones.get_mut(&5).unwrap().mask = 1;
        assert!(run(key, panel.clone()).is_err());
        panel.map = None;
        assert!(run(key, panel).is_err());
        assert!(plan(&BTreeMap::new(), Area([5, 1, 5, 70]), Rate::Five, true).is_err());
    }
}

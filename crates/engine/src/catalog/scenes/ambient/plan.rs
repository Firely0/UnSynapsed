//! Build a temporary Ambient program from checked catalog panels. Each
//! target still passes the ordinary profile, arrival and ownership checks.
use super::super::{FrameIssue, PRODUCTS, Panel, candidate, hanbo, kraken, nommo, strips};
use crate::studio::{
    Blend, Kind, Layer, Output, Program, Timeline,
    ambient::{Extents, Projection, Rate, Tuning, View},
    layout::{self, Layout, Selection},
    quick::{Area, Live},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

/// An address table is needed only for per-LED writes. A verified backlight
/// occupies a rectangle on the canvas without acquiring a made-up LED map.
struct Surface {
    size: [u16; 2],
    pixels: Option<(u8, Arc<Layout>)>,
}

impl Surface {
    fn projection(&self, view: View, spatial: bool, rate: Rate) -> Projection {
        if spatial && let Some((_, map)) = &self.pixels {
            Projection::new(view, map, true, rate)
        } else {
            Projection::uniform(view, rate)
        }
    }
}

impl Panel {
    pub(in crate::catalog::scenes) fn supports_ambient(&self, timeline: &Timeline) -> bool {
        if self.pid != kraken::HUB {
            return self.ambient_lights().is_some();
        }
        // The hub's existing headset effect has one logical zone. Keep its
        // selector checks and restoration without exposing a Studio map.
        let [layer] = timeline.layers.as_slice() else {
            return false;
        };
        layer.kind == Kind::Static
            && layer.target == Some(Output::Product(PRODUCTS[&self.pid].model))
            && layer.mask.iter().copied().eq([0])
            && layer.pixels.is_none()
            && layer.projection.is_none()
    }

    fn ambient_layout(&self) -> Option<Surface> {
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
        if self.map.is_none() {
            // regions() has already required the matching direct USB
            // selector, shape and channel count for this backlight.
            let tx = super::super::single_backlight(self.pid)?;
            let r = self.zones.get(&5)?;
            return (self.receiver.is_none()
                && self.zones.len() == 1
                && r.tx == tx
                && r.id == 5
                && r.mask & 2 != 0)
                .then_some(Surface {
                    size: [1, 1],
                    pixels: None,
                });
        }
        // The early Kitty controller has a reversible static logo but
        // no mapping for the four-cell row. Never unlock a frame route.
        if self.pid == crate::catalog::legacy_matrix::KITTY
            && self.receiver.is_none()
            && self.zones.len() == 1
            && self.zones.get(&4).is_some_and(|r| {
                r.tx == 0x1f && r.id == 4 && r.legacy_size == Some((1, 2)) && r.mask & 2 != 0
            })
            && matches!(
                self.frame_check(),
                Err(FrameIssue::Dimensions([2, 1]) | FrameIssue::NoCustomFrame)
            )
        {
            return Some(Surface {
                size: [2, 1],
                pixels: None,
            });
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
        Some(Surface {
            size: layout.size,
            pixels: frames.then_some((id, layout)),
        })
    }

    /// Zero means the device can display a single average across its
    /// verified zones. It never grants per-LED output.
    pub fn ambient_lights(&self) -> Option<usize> {
        self.ambient_layout()
            .map(|surface| surface.pixels.map_or(0, |(_, map)| map.visible().count()))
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
    configured_plan(
        targets,
        area,
        &Options {
            rate,
            spatial,
            ..Options::default()
        },
    )
}

/// Ephemeral configuration for one explicit Start. Never a profile, trigger
/// or portable permission. Only the copied output programs reach the worker.
pub struct Options<'a> {
    pub rate: Rate,
    pub spatial: bool,
    pub display: super::Display,
    /// The dedicated player's mouse and dock have verified zones but no
    /// catalog Panel. Resolve their layouts here, never from imported data.
    pub dedicated: BTreeMap<Output, [i16; 2]>,
    pub tuning: Tuning,
    pub extents: Extents,
    pub orientations: BTreeMap<Output, crate::studio::Orientation>,
    pub canvas_count: Option<usize>,
    pub overlay: Option<(&'a Timeline, Blend, u8)>,
}
impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            rate: Rate::default(),
            spatial: true,
            display: super::Display::default(),
            tuning: Tuning::default(),
            extents: Extents::new(),
            orientations: BTreeMap::new(),
            dedicated: BTreeMap::new(),
            canvas_count: None,
            overlay: None,
        }
    }
}

pub fn configured_plan(
    targets: &BTreeMap<Output, (Panel, [i16; 2])>,
    area: Area,
    options: &Options<'_>,
) -> Result<BTreeMap<Output, Program>> {
    area.rect(100, 100)?;
    options.tuning.validate()?;
    if let Some((base, _, opacity)) = options.overlay {
        base.validate()?;
        ensure!(
            (1..=100).contains(&opacity)
                && base.level > 0
                && base.layers.len() < 32
                && base
                    .layers
                    .iter()
                    .all(|l| l.quick.is_none() && l.projection.is_none()),
            "Check the timeline brightness, layer count and Ambient opacity."
        );
    }
    let mut items = BTreeMap::new();
    let mut layouts = BTreeMap::new();
    for (&output, (panel, position)) in targets {
        ensure!(
            PRODUCTS
                .get(&panel.pid)
                .is_some_and(|p| output == Output::Product(p.model)),
            "The lighting target changed."
        );
        let surface = panel
            .ambient_layout()
            .context("Check the lighting layout and live frame support")?;
        items.insert(output, (*position, surface.size));
        layouts.insert(output, (Some(panel), surface));
    }
    for (&output, &position) in &options.dedicated {
        let model = match output {
            Output::Mouse => crate::model::WIRED,
            Output::Dock => crate::model::DOCK,
            Output::Product(_) => anyhow::bail!("The lighting target changed."),
        };
        let layout = layout::shared(model, 0)
            .filter(|l| !l.frames && l.visible().next().is_some())
            .context("Check the lighting layout and live frame support")?;
        items.insert(output, (position, layout.size));
        layouts.insert(
            output,
            (
                None,
                Surface {
                    size: layout.size,
                    pixels: None,
                },
            ),
        );
    }
    for (output, turn) in &options.orientations {
        let (_, size) = items
            .get_mut(output)
            .context("Invalid Studio device position")?;
        *size = turn.size(*size);
    }
    let mut views = if options.extents.is_empty() && options.canvas_count.is_none() {
        View::arrange(&items)?
    } else {
        View::arrange_sized(
            &items,
            &options.extents,
            options.canvas_count.unwrap_or(items.len()),
        )?
    };
    for (&output, &turn) in &options.orientations {
        views
            .get_mut(&output)
            .context("Invalid Studio device position")?
            .turn = turn;
    }
    #[cfg(target_os = "linux")]
    let scanlines = crate::studio::ambient::native::Scanlines::arranged(layouts.iter().filter_map(
        |(&output, (_, surface))| {
            let (_, layout) = surface.pixels.as_ref()?;
            options.spatial.then_some((views[&output], layout.as_ref()))
        },
    ));
    let mut programs = BTreeMap::new();
    for (output, (panel, surface)) in layouts {
        let mut timeline = if let Some((base, _, _)) = options.overlay {
            let selected = base.selected(output).into_owned();
            // Starting Ambient can never implicitly enable an audio or
            // reactive keyboard listener. Those have separate live flows.
            ensure!(
                !selected
                    .layers
                    .iter()
                    .any(|l| l.enabled() && (l.kind == Kind::Audio || l.uses_keys())),
                "Turn off Audio Meter and key-triggered layers before adding Ambient."
            );
            selected
        } else {
            Timeline {
                level: 100,
                layers: Vec::new(),
                ..Default::default()
            }
        };
        let mut layer = Layer::new(Kind::Static, timeline.length);
        if let Some((_, blend, opacity)) = options.overlay {
            layer.blend = blend;
            layer.opacity = opacity;
        }
        layer.target = Some(output);
        layer.quick = Some(Live {
            rate: options.rate,
            screen: Some(area),
            random: false,
            argb_fps: None,
        });
        if let (Some(panel), Some(&(id, ref layout))) = (panel, surface.pixels.as_ref()) {
            layer.pixels = Some(Selection {
                // Studio saves one selection id for a product. Keep the
                // saved id only for editions sharing this exact LED map.
                layout: timeline
                    .layers
                    .iter()
                    .find_map(|l| l.pixels.as_ref().map(|p| p.layout))
                    .filter(|&saved| layout::same_frame_map(PRODUCTS[&panel.pid].model, saved, id))
                    .unwrap_or(id),
                cells: layout.all(),
            });
        }
        let view = if options.spatial {
            views[&output]
        } else {
            View::WHOLE
        };
        let mut projection = surface.projection(view, options.spatial, options.rate);
        #[cfg(target_os = "linux")]
        {
            projection.scanlines = scanlines;
        }
        layer.display = options.display;
        projection.tune(options.tuning)?;
        layer.projection = Some(projection);
        timeline.layers.insert(0, layer);
        let program = Program::Layers(timeline);
        ensure!(
            panel.map_or_else(
                || program.supports(output == Output::Dock),
                |p| p.supports(&program)
            ),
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
                frames: frames
                    .then_some(matrix::Coverage::Full)
                    .ok_or(FrameIssue::ZonesOnly),
                ports: None,
            }),
            zones: [(
                zone,
                Region::new(31, zone, if frames { 0x10b } else { 0xb }),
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
        let programs = plan(&targets, monitor, Rate::FIVE, true)?;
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
        let mut mono = plan(&targets, monitor, Rate::TWO, false)?;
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
    fn an_overlay_uses_only_equivalent_live_regional_editions() -> Result<()> {
        let device = Output::Product(0x226);
        let targets = [(device, (panel(0x226, 1, true, 5), [0, 0]))].into();
        let area = Area([0, 0, 100, 100]);
        for id in [5, 3] {
            for visible in [true, false] {
                let mut scene = Timeline::default();
                let mut layer = Layer::new(Kind::Static, scene.length);
                layer.target = Some(device);
                layer.visible = visible;
                layer.pixels = Some(Selection {
                    layout: id,
                    cells: layout::find(0x226, id).unwrap().all(),
                });
                scene.layers.insert(0, layer);
                scene.validate()?;
                let live = configured_plan(
                    &targets,
                    area,
                    &Options {
                        overlay: Some((&scene, Blend::Normal, 100)),
                        ..Options::default()
                    },
                );
                if id == 3 {
                    assert!(live.is_err(), "must reject a different map");
                    continue;
                }
                let Program::Layers(t) = &live?[&device] else {
                    unreachable!()
                };
                assert_eq!(t.matrix_layout(), Some(5));
                assert_eq!(targets[&device].0.stream_layout(t)?, Some(1));
                assert_eq!(
                    t.layers[0].pixels.as_ref().unwrap().cells,
                    layout::find(0x226, 1).unwrap().all()
                );
            }
        }
        Ok(())
    }

    #[test]
    fn an_ambient_black_threshold_does_not_override_the_blend() -> Result<()> {
        let device = Output::Product(0x26c);
        let targets = [(device, (panel(0x26c, 1, true, 5), [0, 0]))].into();
        let mut scene = Timeline::default();
        scene.layers[0] = Layer::new(Kind::Static, scene.length);
        scene.layers[0]
            .stops
            .values_mut()
            .for_each(|c| *c = [100, 0, 0]);
        for (mode, opacity, expected) in [
            (Blend::Screen, 100, [100, 0, 0]),
            (Blend::Normal, 25, [75, 0, 0]),
            (Blend::Normal, 100, [0, 0, 0]),
        ] {
            let mut program = configured_plan(
                &targets,
                Area([0, 0, 100, 100]),
                &Options {
                    overlay: Some((&scene, mode, opacity)),
                    tuning: Tuning {
                        black: Some(8),
                        ..Tuning::default()
                    },
                    ..Options::default()
                },
            )?;
            let Program::Layers(live) = program.get_mut(&device).unwrap() else {
                unreachable!()
            };
            super::super::paint(&mut live.layers[0], &Grid([[4, 1, 7]; TILES]), None);
            let layout = layout::find(0x26c, 1).unwrap();
            assert_eq!(
                live.pixel(0, 5, layout, layout.visible().next().unwrap(), 0.)?,
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn a_live_overlay_respects_the_draft_but_cannot_save_a_sample_or_request() -> Result<()> {
        let device = Output::Product(0x26c);
        let targets = [(device, (panel(0x26c, 1, true, 5), [0, 0]))].into();
        let mut scene = Timeline::default();
        scene.layers[0] = Layer::new(Kind::Static, scene.length);
        scene.layers[0]
            .stops
            .values_mut()
            .for_each(|c| *c = [100, 0, 0]);
        let draft = scene.clone();
        let area = Area([0, 0, 100, 100]);
        let programs = configured_plan(
            &targets,
            area,
            &Options {
                overlay: Some((&scene, Blend::Normal, 25)),
                display: super::super::Display::Wayland {
                    remember: true,
                    stop_on_idle: false,
                },
                tuning: Tuning {
                    brightness: 50,
                    ..Tuning::default()
                },
                ..Options::default()
            },
        )?;
        let Program::Layers(mut live) = programs[&device].clone() else {
            unreachable!()
        };
        assert_eq!(scene, draft);
        assert_eq!(live.level, scene.level);
        assert!(live.layers[0].display.native().is_err());
        let before = serde_json::to_vec(&live)?;
        super::super::paint(&mut live.layers[0], &Grid([[0, 200, 0]; TILES]), None);
        assert_eq!(serde_json::to_vec(&live)?, before);
        let layout = layout::find(0x26c, 1).unwrap();
        let cell = layout.visible().next().unwrap();
        assert_eq!(live.pixel(0, 5, layout, cell, 0.)?, [75, 25, 0]);
        let loaded: Timeline = serde_json::from_slice(&before)?;
        assert!(loaded.layers.iter().all(|l| l.quick.is_none()
            && l.projection.is_none()
            && l.ambient_average.is_none()
            && l.display == super::super::Display::Default));
        for kind in [Kind::Audio, Kind::Reactive] {
            scene.layers[0] = Layer::new(kind, scene.length);
            assert!(
                configured_plan(
                    &targets,
                    area,
                    &Options {
                        overlay: Some((&scene, Blend::Screen, 100)),
                        ..Options::default()
                    }
                )
                .is_err()
            );
        }
        Ok(())
    }

    fn four_devices() -> BTreeMap<Output, (Panel, [i16; 2])> {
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
        targets
    }

    #[test]
    fn grouped_huntsman_viper_blade_and_stand_keep_their_separate_capabilities() -> Result<()> {
        let targets = four_devices();
        let plans = plan(&targets, Area([0, 0, 100, 100]), Rate::TEN, true)?;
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
    fn native_group_distinguishes_every_key_and_the_top_edge_light() -> Result<()> {
        use crate::studio::ambient::native::{Grid, HEIGHT, WIDTH};
        let mut plans = plan(&four_devices(), Area([0, 0, 100, 100]), Rate::TEN, true)?;
        let Program::Layers(mut t) = plans.remove(&Output::Product(0x226)).unwrap() else {
            unreachable!()
        };
        let map = layout::find(0x226, 1).unwrap();
        // Use an XY gradient in the keyboard quarter. A solid color per
        // device cannot detect two keys sharing a single native sample.
        let mut grid = Grid(std::array::from_fn(|i| {
            [((i % (WIDTH / 4)) * 6) as u8, (i / WIDTH * 3) as u8, 0]
        }));
        super::super::paint(&mut t.layers[0], &grid, None);
        let colors = map
            .visible()
            .map(|cell| t.pixel(0, 5, map, cell, 0.))
            .collect::<Result<std::collections::BTreeSet<_>>>()?;
        assert_eq!(colors.len(), 164);

        // Model a single selected 5120×2160 source analytically. The two
        // adjacent keys occupy disjoint red and blue patches. Green only
        // appears in the narrow top edge light.
        let width = 5120 / WIDTH;
        #[cfg(not(target_os = "linux"))]
        let (height, rows) = {
            let height = 2160 / HEIGHT;
            (height, (0..HEIGHT).map(|y| y * height).collect::<Vec<_>>())
        };
        #[cfg(target_os = "linux")]
        let (height, rows) = {
            let keyboard = t.layers[0].projection.as_ref().unwrap();
            let rows: Vec<_> = keyboard
                .scanlines
                .positions(2160)
                .map(|y| y as usize)
                .collect();
            assert_eq!(rows.len(), HEIGHT);
            let others = plans.values().map(|program| {
                let Program::Layers(other) = program else {
                    unreachable!()
                };
                other.layers[0].projection.as_ref().unwrap()
            });
            for p in std::iter::once(keyboard).chain(others) {
                assert_eq!(p.scanlines, keyboard.scanlines);
                for tile in p.footprints.iter() {
                    let [_, top, _, bottom] = tile.pixels([5120, 2160]);
                    assert!(rows.iter().any(|y| (top..bottom).contains(y)));
                }
            }
            (1, rows)
        };
        let boxes = [
            [134, 578, 186, 667],
            [99, 518, 172, 538],
            [188, 578, 241, 667],
        ];
        for (i, pixel) in grid.0.iter_mut().enumerate() {
            let x = i % WIDTH * width;
            let y = rows[i / WIDTH];
            *pixel = boxes.map(|[left, top, right, bottom]| {
                let w = (x + width).min(right).saturating_sub(x.max(left));
                let h = (y + height).min(bottom).saturating_sub(y.max(top));
                let area = width * height;
                ((255 * w * h + area / 2) / area) as u8
            });
        }
        super::super::paint(&mut t.layers[0], &grid, None);
        for (id, channel) in [(0x104, 0), (1, 1), (0x105, 2)] {
            let cell = map.visible().find(|c| c.id == id).unwrap();
            let color = t.pixel(0, 5, map, cell, 0.)?;
            assert!(color[channel] >= 110, "{id:X} {color:?}");
            for (i, value) in color.into_iter().enumerate() {
                assert!(i == channel || value < 20, "{id:X} {color:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn native_sampling_tracks_custom_extents_with_a_zone_only_neighbor() -> Result<()> {
        use crate::studio::ambient::native::{Grid, HEIGHT, WIDTH};
        let keyboard = Output::Product(0x226);
        let mouse = Output::Product(0x78);
        let devices = [
            (keyboard, (panel(0x226, 1, true, 5), [-750, -250])),
            (mouse, (panel(0x78, 0, false, 4), [250, 0])),
        ]
        .into();
        let options = Options {
            extents: [(keyboard, [500, 500]), (mouse, [1500, 1000])].into(),
            canvas_count: Some(4),
            ..Default::default()
        };
        let plans = configured_plan(&devices, Area([0, 0, 100, 100]), &options)?;
        let grid = Grid(std::array::from_fn(|i| {
            if i % WIDTH < WIDTH / 4 && i / WIDTH < HEIGHT / 2 {
                [200, 50, 0]
            } else {
                [0, 0, 245]
            }
        }));
        let map = layout::find(0x226, 1).unwrap();
        for (out, program) in plans {
            let Program::Layers(mut t) = program else {
                unreachable!()
            };
            super::super::paint(&mut t.layers[0], &grid, None);
            if out == keyboard {
                assert_eq!(t.layers[0].ambient_average, Some([200, 50, 0]));
                for key in map.visible() {
                    assert_eq!(t.pixel(0, 5, map, key, 0.)?, [200, 50, 0]);
                }
            } else {
                assert_eq!(t.layers[0].ambient_average, Some([0, 0, 245]));
            }
        }
        Ok(())
    }

    #[test]
    fn dedicated_mouse_and_dock_use_their_own_slice_but_never_claim_per_led_support() -> Result<()>
    {
        let keys = Output::Product(0x226);
        let targets = [(keys, (panel(0x226, 1, true, 5), [0, 0]))].into();
        let area = Area([0, 0, 100, 100]);
        let mut options = Options {
            dedicated: [(Output::Mouse, [-600, 0]), (Output::Dock, [600, 0])].into(),
            extents: [Output::Mouse, keys, Output::Dock]
                .map(|out| (out, [300, 300]))
                .into(),
            spatial: true,
            ..Default::default()
        };
        let plans = configured_plan(&targets, area, &options)?;
        assert_eq!(plans.len(), 3);
        let grid = Grid(std::array::from_fn(|i| match (i % WIDTH) * 3 / WIDTH {
            0 => [255, 0, 0],
            1 => [0, 255, 0],
            _ => [0, 0, 255],
        }));
        for (out, color) in [
            (Output::Mouse, [255, 0, 0]),
            (keys, [0, 255, 0]),
            (Output::Dock, [0, 0, 255]),
        ] {
            let program = plans[&out].clone();
            assert!(program.screen());
            if out != keys {
                assert!(program.supports(out == Output::Dock));
                assert!(!program.supports(out == Output::Mouse));
            }
            let Program::Layers(mut t) = program else {
                unreachable!()
            };
            let layer = &mut t.layers[0];
            assert_eq!(layer.pixels.is_some(), out == keys);
            assert_eq!(layer.projection.as_mut().unwrap().apply(&grid), color);
            let restored: Timeline = serde_json::from_slice(&serde_json::to_vec(&t)?)?;
            assert!(!Program::Layers(restored).screen());
            if out != keys {
                t.layers[0].projection = None;
                assert!(!Program::Layers(t).supports(out == Output::Dock));
            }
        }
        options.dedicated.insert(keys, [500, 500]);
        assert!(configured_plan(&targets, area, &options).is_err());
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
                let result = plan(&targets, Area([0, 0, 100, 100]), Rate::FIVE, true);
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
                Rate::FIVE,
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
        assert!(plan(&BTreeMap::new(), Area([5, 1, 5, 70]), Rate::FIVE, true).is_err());
    }
}

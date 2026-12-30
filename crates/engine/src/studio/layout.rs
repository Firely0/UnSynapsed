//! Physical LED maps shared by the canvas and the live renderer. A saved
//! selection contains visual IDs only. A device address always comes from
//! this build's table, never a saved file or an imported scene.
use super::{Layer, Orientation, Output};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub layout: u8,
    pub cells: BTreeSet<u16>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub id: u16,
    pub region: u8,
    pub key: Option<u8>,
    pub groups: u32,
    /// Centre and size in 4096ths of the longer edge.
    pub bounds: [u16; 4],
    pub leds: Vec<u16>,
}

impl Cell {
    fn is_key(&self) -> bool {
        // The first eight groups include macro and media keys without a scan code.
        self.key.is_some() || self.groups & 0xff != 0
    }
    pub fn visible(&self) -> bool {
        self.bounds[2] != 0 && self.bounds[3] != 0
    }
}
pub const GROUPS: &[&str] = &[
    "WASD",
    "Arrows",
    "Alphanumerics",
    "Number row",
    "Numpad",
    "Function keys",
    "Macro keys",
    "Media",
    "Underglow",
    "Left strip",
    "Right strip",
    "Logo",
    "Left",
    "Right",
    "Front",
    "Wheel",
    "Thumb grid",
    "Mat",
    "Left underglow",
    "Right underglow",
    "Vapor chamber",
    "Pump cap",
    "Fan 1",
    "Fan 2",
    "Port 1",
    "Port 2",
    "Port 3",
    "Port 4",
    "Port 5",
    "Port 6",
];

#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Layout {
    pub frames: bool,
    pub rows: u8,
    pub cols: u8,
    pub cells: Vec<Cell>,
    pub size: [u16; 2],
    /// Vertical extent of the keys alone, excluding edge lighting and wrist rests.
    pub key_span: Option<[u16; 2]>,
    /// The same key area along the original X axis for sideways boards.
    pub horizontal_key_span: Option<[u16; 2]>,
    pub outline: usize,
    pub design_size: u16,
}

impl Layout {
    /// An offline drawing has no physical matrix and no LED addresses.
    pub fn preview_only(&self) -> bool {
        self.rows == 0 && self.cols == 0
    }
    pub fn individual_lights(&self) -> bool {
        self.frames || self.preview_only()
    }
    pub fn visible(&self) -> impl Iterator<Item = &Cell> {
        self.cells.iter().filter(|c| c.visible())
    }
    pub fn all(&self) -> BTreeSet<u16> {
        self.visible().map(|c| c.id).collect()
    }
    /// Use the same square-root response as the Audio Meter colors. Fade a
    /// row in as the level crosses it instead of switching the entire row on.
    pub(super) fn meter_fill(&self, cell: &Cell, level: f32, turn: Orientation) -> f32 {
        if !cell.visible() || level <= 0. {
            return 0.;
        }
        if level >= 1. {
            return 1.;
        }
        let size = turn.size(self.size)[1];
        let span = turn.size([self.horizontal_key_span, self.key_span])[1];
        let mut span = span.filter(|_| cell.is_key()).unwrap_or([0, size]);
        if matches!(turn, Orientation::Inverted | Orientation::Left) {
            span = [size.saturating_sub(span[1]), size.saturating_sub(span[0])];
        }
        let [top, bottom] = span;
        let edge = f32::from(bottom) - level.sqrt() * f32::from(bottom.saturating_sub(top));
        let [_, y, _, h] = turn.cell(self.size, cell.bounds);
        ((f32::from(y) - edge) / f32::from(h) + 0.5).clamp(0., 1.)
    }
    fn parse(mode: &str, rows: &str, cols: &str, outline: &str, values: &str) -> Self {
        let preview = mode == "preview";
        assert!(matches!(mode, "frame" | "zones" | "preview"));
        assert_eq!((rows, cols) == ("0", "0"), preview);
        let (outline, design) = outline.split_once(':').unwrap();
        let hex = |s: &str| u16::from_str_radix(s, 16).unwrap();
        let mut size = [0; 2];
        let cells: Vec<Cell> = values
            .split_whitespace()
            .map(|s| {
                let mut input = s.split(':');
                let id = hex(input.next().unwrap());
                let region = u8::try_from(hex(input.next().unwrap())).unwrap();
                let scan = hex(input.next().unwrap());
                // Keep the five JIS LED identities even when a binding
                // backend lacks support for the corresponding key.
                // https://learn.microsoft.com/windows/win32/inputdev/about-keyboard-input
                let key = match scan {
                    0 => None,
                    0x73 => Some(0x87), // International 1, Ro
                    0x70 => Some(0x88), // International 2, Katakana/Hiragana
                    0x7d => Some(0x89), // International 3, Yen
                    0x79 => Some(0x8a), // International 4, conversion
                    0x7b => Some(0x8b), // International 5, non-conversion
                    _ => crate::bindings::keycodes::scan(i64::from(scan & 127), scan > 127).ok(),
                };
                let groups = u32::from_str_radix(input.next().unwrap(), 16).unwrap();
                let bounds: [u16; 4] = input
                    .next()
                    .unwrap()
                    .split(',')
                    .map(hex)
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap();
                let addresses = input.next().unwrap();
                let leds = if preview {
                    assert_eq!(addresses, "-");
                    Vec::new()
                } else {
                    addresses.split(',').map(hex).collect()
                };
                for i in 0..2 {
                    size[i] = size[i].max(bounds[i] + bounds[i + 2].div_ceil(2));
                }
                Cell {
                    id,
                    region,
                    key,
                    groups,
                    bounds,
                    leds,
                }
            })
            .collect();
        let key_span = |axis: usize| {
            cells
                .iter()
                .filter(|c| c.visible() && c.is_key())
                .map(|c| {
                    let (y, h) = (c.bounds[axis], c.bounds[axis + 2]);
                    [y.saturating_sub(h / 2), y + h.div_ceil(2)]
                })
                .reduce(|[a, b], [c, d]| [a.min(c), b.max(d)])
        };
        Self {
            key_span: key_span(1),
            horizontal_key_span: key_span(0),
            frames: mode == "frame",
            outline: outline.parse().unwrap(),
            design_size: design.parse().unwrap(),
            rows: rows.parse().unwrap(),
            cols: cols.parse().unwrap(),
            cells,
            size,
        }
    }
}
type Maps = BTreeMap<(u16, u8), Arc<Layout>>;
static TABLE: LazyLock<Maps> = LazyLock::new(|| {
    let mut result = Maps::new();
    let bytes = snap::raw::Decoder::new()
        .decompress_vec(include_bytes!(concat!(env!("OUT_DIR"), "/leds.tsv.snap")))
        .expect("Invalid compressed LED table");
    for row in std::str::from_utf8(&bytes)
        .expect("Invalid LED table")
        .lines()
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let mut x = row.split('\t');
        let models = x.next().unwrap();
        let layout = Arc::new(Layout::parse(
            x.next().unwrap(),
            x.next().unwrap(),
            x.next().unwrap(),
            x.next().unwrap(),
            x.next().unwrap(),
        ));
        for model in models.split(',') {
            let (pid, id) = model.split_once('.').unwrap();
            let key = (u16::from_str_radix(pid, 16).unwrap(), id.parse().unwrap());
            assert!(result.insert(key, layout.clone()).is_none());
        }
    }
    use crate::catalog::strips;
    for pid in [strips::USB, strips::WIRELESS] {
        let layout = strips::Wiring::default()
            .layout(pid, None)
            .expect("ARGB port template");
        assert!(result.insert((pid, 0), Arc::new(layout)).is_none());
    }
    result
});

/// Only the offline editor and import validation can see the address-free
/// visual maps. Hardware paths continue to use the live lookups below.
pub mod design {
    use super::*;

    pub fn find(model: u16, id: u8) -> Option<&'static Layout> {
        TABLE.get(&(model, id)).map(AsRef::as_ref)
    }
    pub fn variants(model: u16) -> impl Iterator<Item = (u8, &'static Layout)> {
        TABLE
            .range((model, 0)..=(model, 255))
            .map(|(&(_, id), item)| (id, item.as_ref()))
    }
    /// A whole-device layer can have a model but no saved pixel selection.
    pub fn preview_only(model: u16) -> bool {
        variants(model).next().is_some() && super::variants(model).next().is_none()
    }
    pub fn models() -> impl Iterator<Item = u16> {
        let mut last = None;
        TABLE
            .keys()
            .filter_map(move |&(model, _)| (last.replace(model) != Some(model)).then_some(model))
    }
}

pub fn shared(model: u16, id: u8) -> Option<Arc<Layout>> {
    TABLE
        .get(&(model, id))
        .filter(|m| !m.preview_only())
        .cloned()
}
pub fn find(model: u16, id: u8) -> Option<&'static Layout> {
    design::find(model, id).filter(|m| !m.preview_only())
}
/// Each row in leds.tsv shares one map across its regional editions.
/// Equal matrix dimensions alone do not imply the same key or LED addresses.
pub fn same_frame_map(model: u16, saved: u8, connected: u8) -> bool {
    matches!(
        (find(model, saved), find(model, connected)),
        (Some(a), Some(b)) if a.frames && std::ptr::eq(a, b)
    )
}
pub fn variants(model: u16) -> impl Iterator<Item = (u8, &'static Layout)> {
    design::variants(model).filter(|(_, m)| !m.preview_only())
}
pub fn models() -> impl Iterator<Item = u16> {
    design::models().filter(|&model| variants(model).next().is_some())
}

pub fn validate(layers: &[Layer]) -> Result<()> {
    let mut by_model = BTreeMap::new();
    for layer in layers {
        let Some(selection) = &layer.pixels else {
            continue;
        };
        let Some(Output::Product(model)) = layer.target else {
            anyhow::bail!("Choose a device for the LED selection.")
        };
        ensure!(
            layer.mask.is_empty(),
            "Select either zones or individual lights."
        );
        ensure!(
            by_model
                .insert(model, selection.layout)
                .is_none_or(|id| id == selection.layout),
            "Use the same hardware layout on every layer for this device."
        );
        ensure!(
            design::find(model, selection.layout).is_some_and(|layout| layout.individual_lights()
                && !selection.cells.is_empty()
                && selection.cells.is_subset(&layout.all())),
            "Select one or more lights on the device map."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mapped_keybed_reacts_below_full_volume() {
        let mut boards = 0;
        for (&id, map) in TABLE.iter() {
            if !map.frames || map.key_span.is_none() {
                continue;
            }
            boards += 1;
            let mut reacts = false;
            for c in map.visible().filter(|c| c.is_key()) {
                assert_eq!(map.meter_fill(c, 0., Orientation::Upright), 0.);
                let quiet = map.meter_fill(c, 0.04, Orientation::Upright);
                let loud = map.meter_fill(c, 0.65, Orientation::Upright);
                assert!(0. <= quiet && quiet <= loud && loud <= 1., "{id:?}");
                reacts |= quiet > 0.;
                assert_eq!(map.meter_fill(c, 1., Orientation::Upright), 1.);
            }
            assert!(reacts, "{id:?}");
        }
        assert!(boards > 0);
    }

    #[test]
    fn every_map_belongs_to_a_model_and_each_frame_led_has_one_owner() {
        let mut frames = 0;
        for (&(model, id), layout) in TABLE.iter() {
            assert!(
                crate::catalog::PRODUCTS
                    .get(&model)
                    .is_some_and(|p| p.model == model)
            );
            assert!(layout.visible().next().is_some());
            if layout.preview_only() {
                assert!(design::preview_only(model));
                assert_eq!(layout.visible().count(), layout.all().len());
                assert!(
                    layout
                        .cells
                        .iter()
                        .all(|cell| cell.groups >> GROUPS.len() == 0)
                );
                assert!(!layout.frames && layout.cells.iter().all(|c| c.leds.is_empty()));
                assert!(!crate::catalog::scenes::candidate(model));
                assert!(find(model, id).is_none() && shared(model, id).is_none());
                assert!(!same_frame_map(model, id, id));
                assert!(variants(model).next().is_none());
                assert!(!models().any(|m| m == model));
                continue;
            }
            assert!(!design::preview_only(model));
            let width = if let Some((_, rows, cols)) = crate::catalog::strips::spec(model) {
                assert_eq!((layout.rows, layout.cols), (rows, cols));
                128
            } else if model == 0x1013 {
                assert_eq!((id, layout.rows, layout.cols), (0, 1, 32));
                32
            } else {
                assert!((1..=16).contains(&layout.rows) && (1..=25).contains(&layout.cols));
                32
            };
            let mut used = BTreeSet::new();
            let mut ids = BTreeSet::new();
            for cell in &layout.cells {
                assert!(ids.insert(cell.id));
                assert!(!cell.leds.is_empty());
                assert_eq!(cell.groups >> GROUPS.len(), 0);
                for led in &cell.leds {
                    assert!(
                        led / width < u16::from(layout.rows)
                            && led % width < u16::from(layout.cols)
                    );
                    assert!(!layout.frames || used.insert(*led));
                }
            }
            frames += usize::from(layout.frames);
        }
        assert!(frames > 500 && TABLE.len() >= 1000);
    }

    #[test]
    fn key_groups_follow_physical_keys_not_usb_offsets() {
        let map = find(716, 1).unwrap();
        let keys = map
            .visible()
            .filter(|x| x.groups & 1 != 0)
            .filter_map(|x| x.key)
            .collect::<BTreeSet<_>>();
        assert_eq!(keys, BTreeSet::from([4, 7, 22, 26]));
        let linked = find(678, 1).unwrap();
        assert!(linked.visible().any(|x| x.leds.len() > 1));
        assert!(!find(678, 10).unwrap().frames);
    }
}

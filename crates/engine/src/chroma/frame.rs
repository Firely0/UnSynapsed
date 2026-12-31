//! Decode the Chroma REST arrays into immutable color planes. Clients never
//! provide a USB address, report, brightness or persistent device setting.
//! Coordinate references are Razer's RzChromaSDKTypes.h (RZKEY, RZLED2)
//! and the REST keyboard and mouse examples, linked in the user guide.
mod desktop;
mod keyboard;
pub(super) mod legacy;
mod mouse;
mod response;
pub(super) use response::Response;
#[cfg(test)]
mod tests;
use crate::studio::{
    Rgb,
    layout::{Cell, Layout},
};
pub(super) use keyboard::key_coordinate;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    Keyboard,
    Mouse,
    Headset,
    Mousepad,
    Keypad,
    Link,
}

impl Kind {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "keyboard" => Self::Keyboard,
            "mouse" => Self::Mouse,
            "headset" => Self::Headset,
            "mousepad" => Self::Mousepad,
            "keypad" => Self::Keypad,
            "chromalink" => Self::Link,
            _ => return None,
        })
    }

    // Only consulted after the normal catalog lighting checks. A family
    // chooses the SDK canvas, it never grants a device a lighting endpoint.
    pub fn for_product(product: &crate::catalog::Product) -> Self {
        // The SDK's logical device class isn't always its USB family.
        // https://developer.razer.com/works-with-chroma/razer-chroma-led-profiles/
        match product.model {
            0x0517 | 0x0518 | 0x055a | 0x055c => return Self::Headset,
            // SDK 3.8.6 moved the original Kraken Kitty to Chroma Link.
            // https://developer.razer.com/works-with-chroma/chroma-sdk-changelog/
            0x0f19 => return Self::Link,
            0x0f07 | 0x0f08 | 0x0f0d | 0x0f12 | 0x0f20 | 0x0f28 | 0x0f2b | 0x0f6a => {
                return Self::Mousepad;
            }
            0x0c01 | 0x0c02 | 0x0c06 | 0x0239 | 0x023b | 0x0246 | 0x024a | 0x0252 | 0x0255
            | 0x0259 | 0x0268 | 0x026f | 0x027a => return Self::Link,
            _ => {}
        }
        match product.family {
            "Keyboard" | "Laptop" => Self::Keyboard,
            "Mouse" => Self::Mouse,
            "Audio" | "Earbuds" | "Audio earphones" => Self::Headset,
            "Mouse mat" => Self::Mousepad,
            "Keypad" => Self::Keypad,
            _ => Self::Link,
        }
    }
}

#[derive(Debug)]
pub struct Frame {
    pub kind: Kind,
    image: Image,
}

#[derive(Debug)]
enum Image {
    Solid(Rgb),
    Colors(Plane),
    Hdk(Box<[[Rgb; 16]; 4]>),
}

#[derive(Clone, Debug)]
struct Plane {
    rows: usize,
    cols: usize,
    data: Box<[Rgb]>,
    keys: Option<Box<[Option<Rgb>]>>,
}

fn rgb(n: u32) -> Rgb {
    [n as u8, (n >> 8) as u8, (n >> 16) as u8]
}

fn bgr(v: &Value) -> Option<Rgb> {
    let n = v.as_u64().filter(|n| *n <= 0xff_ffff)?;
    Some(rgb(n as u32))
}

fn key_color(v: &Value) -> Option<Option<Rgb>> {
    // Razer's REST keyboard examples set bit 24 with (16777216 | ~255).
    // The complement can arrive as either a signed or unsigned 32-bit
    // integer. Only the key plane accepts the extended high byte.
    let n = v.as_i64()?;
    match n {
        0..=0xff_ffff => Some(None),
        0x0100_0000..=0x01ff_ffff | -0x0100_0000..=-1 | 0xff00_0000..=0xffff_ffff => {
            Some(Some(rgb(n as u32)))
        }
        _ => None,
    }
}

fn grid<T>(
    v: &Value,
    rows: usize,
    cols: usize,
    parse: impl Fn(&Value) -> Option<T>,
) -> Option<Box<[T]>> {
    let outer = v.as_array()?;
    let mut data = Vec::with_capacity(rows * cols);
    if rows == 1 && outer.len() == cols {
        for sample in outer {
            data.push(parse(sample)?);
        }
    } else {
        if outer.len() != rows {
            return None;
        }
        for line in outer {
            let pixels = line.as_array().filter(|r| r.len() == cols)?;
            for pixel in pixels {
                data.push(parse(pixel)?);
            }
        }
    }
    Some(data.into_boxed_slice())
}

impl Frame {
    // A local bridge opts into individual channels, even when one is
    // black. Do not substitute the base color from an unselected channel
    // or reinterpret a model-specific HDK strip as a public Link canvas.
    pub(super) fn link_channels(&self) -> Option<[Rgb; 5]> {
        if self.kind != Kind::Link {
            return None;
        }
        match &self.image {
            Image::Solid(color) => Some([*color; 5]),
            Image::Colors(plane) => plane.data.as_ref().try_into().ok(),
            Image::Hdk(_) => None,
        }
    }

    // A generated frame uses the same master canvas for both SDK effects
    // and named game events. Only received frame sizes need validation.
    pub(super) fn pattern(kind: Kind, pixel: impl Fn(f32, f32) -> Rgb) -> Self {
        let (rows, cols) = match kind {
            Kind::Keyboard => (6, 22),
            Kind::Mouse => (9, 7),
            Kind::Keypad => (4, 5),
            Kind::Mousepad => (1, 20),
            Kind::Headset | Kind::Link => (1, 5),
        };
        let data = (0..rows * cols)
            .map(|i| {
                let x = (i % cols) as f32 / (cols - 1) as f32;
                let y = if rows == 1 {
                    0.5
                } else {
                    (i / cols) as f32 / (rows - 1) as f32
                };
                pixel(x, y)
            })
            .collect();
        Self {
            kind,
            image: Image::Colors(Plane {
                rows,
                cols,
                data,
                keys: None,
            }),
        }
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + match &self.image {
                Image::Solid(_) => 0,
                Image::Hdk(rows) => std::mem::size_of_val(&**rows),
                Image::Colors(Plane { data, keys, .. }) => {
                    std::mem::size_of_val(&**data)
                        + keys.as_deref().map_or(0, std::mem::size_of_val)
                }
            }
    }

    // Only CHROMABOX addresses four strips in a padded custom effect.
    // Validate the padding too. Ordinary Link effects keep their five channels.
    // https://github.com/razerofficial/CChromaEditor/blob/6ce8b24db8e4e00ddafe027de7589b2a0b4dc618/Cpp_UnitTests/UnitTest.cpp#L706-L801
    pub(super) fn hdk(v: &Value) -> Option<Self> {
        if v["effect"] != "CHROMA_CUSTOM" || v["param"].as_array()?.len() != 30 {
            return Self::parse(Kind::Link, v);
        }
        let plane = grid(&v["param"], 30, 30, bgr)?;
        let rows = std::array::from_fn(|r| std::array::from_fn(|c| plane[r * 30 + c]));
        Some(Self {
            kind: Kind::Link,
            image: Image::Hdk(Box::new(rows)),
        })
    }

    // The native generic CUSTOM_EFFECT_TYPE carries a padded 30x30 array.
    // Validate *every* entry, then retain just the legacy class rectangle.
    // The REST class endpoints never accept this additional envelope.
    pub(super) fn device(kind: Kind, v: &Value) -> Option<Self> {
        if v["effect"] == "CHROMA_CUSTOM" {
            let input = &v["param"];
            let height = input.as_array()?.len();
            // /devid= also allows CUSTOM for a mouse's 9x7 array.
            // The mouse class endpoint requires CUSTOM2 for that shape.
            if (kind, height) == (Kind::Mouse, 9) {
                return Self::from_plane(kind, 9, 7, grid(input, 9, 7, bgr)?);
            }
            if height == 30 && input[0].is_array() {
                let plane = grid(input, 30, 30, bgr)?;
                let (rows, cols) = match kind {
                    Kind::Keyboard => (6, 22),
                    Kind::Mouse => (1, 30),
                    Kind::Headset | Kind::Link => (1, 5),
                    Kind::Mousepad => (1, 20),
                    Kind::Keypad => (4, 5),
                };
                let data = plane
                    .chunks_exact(30)
                    .take(rows)
                    .flat_map(|row| &row[..cols])
                    .copied()
                    .collect();
                return Self::from_plane(kind, rows, cols, data);
            }
        }
        Self::parse(kind, v)
    }

    // File playback and network effects must meet the same bounds before
    // the renderer can index a plane. Older mats omit the five top LEDs.
    pub(super) fn from_plane(
        kind: Kind,
        rows: usize,
        cols: usize,
        data: Box<[Rgb]>,
    ) -> Option<Self> {
        use Kind::*;
        if !matches!(
            (kind, rows, cols),
            (Keyboard, 6, 22)
                | (Keyboard, 8, 24)
                | (Mouse, 9, 7)
                | (Mouse, 1, 30)
                | (Mousepad, 1, 15 | 20)
                | (Headset | Link, 1, 5)
                | (Keypad, 4, 5)
        ) || data.len() != rows * cols
        {
            return None;
        }
        let data = if kind == Mousepad && cols == 15 {
            let mut data = data.into_vec();
            data.resize(20, [0; 3]);
            data.into_boxed_slice()
        } else {
            data
        };
        Some(Self {
            kind,
            image: Image::Colors(Plane {
                rows,
                cols: data.len() / rows,
                data,
                keys: None,
            }),
        })
    }

    pub(super) fn plane(&self) -> Option<(usize, usize, &[Rgb])> {
        match &self.image {
            Image::Colors(Plane {
                rows,
                cols,
                data,
                keys: None,
            }) => Some((*rows, *cols, data)),
            _ => None,
        }
    }

    pub(super) fn parse(kind: Kind, v: &Value) -> Option<Self> {
        let effect = v.get("effect")?.as_str()?;
        let p = &v["param"];
        // Do not turn a malformed or unknown per-LED request into a
        // class-wide paint. The native client uses an explicit envelope.
        if p.as_object().is_some_and(|o| {
            o.keys()
                .any(|key| key.eq_ignore_ascii_case("led") || key.eq_ignore_ascii_case("ledid"))
        }) {
            return None;
        }
        let param = match (kind, effect) {
            // ChromaCommon.custom sends the extended keyboard's bare
            // color plane as CUSTOM. CUSTOM2 still requires a key plane.
            // https://github.com/razerofficial/ChromaCommon/blob/72fccc965bb3ebf3393956a4161237032f3edf85/src/anim_lib.js#L6609-L6623
            (Kind::Keyboard, "CHROMA_CUSTOM") if p.as_array()?.len() == 8 => {
                return Self::from_plane(kind, 8, 24, grid(p, 8, 24, bgr)?);
            }
            // The HTML5 sample passes a {color,key} pair to a wrapper
            // that duplicates its argument. Unwrap one identical pair
            // only, then validate both arrays as usual.
            // https://github.com/razerofficial/HTML5ChromaSDK/blob/ec61d7a1924a6facc0e136a84a00b8b87f7ce4ba/KeyboardEffects.js#L85-L87
            // https://github.com/razerofficial/HTML5ChromaSDK/blob/ec61d7a1924a6facc0e136a84a00b8b87f7ce4ba/ChromaSDKImpl.js#L136-L138
            (Kind::Keyboard, "CHROMA_CUSTOM_KEY") if p["color"].is_object() => {
                let pair = &p["color"];
                if p.as_object()?.len() != 2 || pair.as_object()?.len() != 2 || pair != &p["key"] {
                    return None;
                }
                pair
            }
            // Razer sends an object. Colore's static converters send the
            // COLORREF directly. Both forms share identical range checks.
            (_, "CHROMA_STATIC") if p.is_object() => p.get("color")?,
            _ => p,
        };
        Self::decode(kind, effect, param)
    }

    // Razer's UnityChromaSDK ChromaApi.cs sends the operation in the
    // endpoint and serializes a bare integer or array for the body.
    pub(super) fn unity(kind: Kind, operation: &str, body: &Value) -> Option<Self> {
        let effect = match operation {
            "none" if body.is_null() => "CHROMA_NONE",
            "static" => "CHROMA_STATIC",
            "custom2" if kind == Kind::Mouse => "CHROMA_CUSTOM2",
            "custom" if kind != Kind::Mouse => "CHROMA_CUSTOM",
            _ => return None,
        };
        Self::decode(kind, effect, body)
    }

    fn decode(kind: Kind, effect: &str, p: &Value) -> Option<Self> {
        let image = match effect {
            "CHROMA_NONE"
                if p.is_null()
                    || p.as_object()
                        .is_some_and(|o| o.values().all(Value::is_null)) =>
            {
                Image::Solid([0; 3])
            }
            "CHROMA_STATIC" => Image::Solid(bgr(p)?),
            effect => {
                use Kind::*;
                let (rows, cols, colors) = match (kind, effect) {
                    (Keyboard, "CHROMA_CUSTOM") => (6, 22, p),
                    (Keyboard, "CHROMA_CUSTOM_KEY") => (6, 22, &p["color"]),
                    (Keyboard, "CHROMA_CUSTOM2") => (8, 24, &p["color"]),
                    (Mouse, "CHROMA_CUSTOM2") => (9, 7, p),
                    (Mouse, "CHROMA_CUSTOM") => (1, 30, p),
                    (Headset | Link, "CHROMA_CUSTOM") => (1, 5, p),
                    (Mousepad, "CHROMA_CUSTOM") => {
                        let cols = match p.as_array()?.as_slice() {
                            [Value::Array(row)] => row.len(),
                            row => row.len(),
                        };
                        if !matches!(cols, 15 | 20) {
                            return None;
                        }
                        (1, cols, p)
                    }
                    (Mousepad, "CHROMA_CUSTOM2") => (1, 20, p),
                    (Keypad, "CHROMA_CUSTOM") => (4, 5, p),
                    _ => return None,
                };
                let data = grid(colors, rows, cols, bgr)?;
                // The extended keyboard's *color* canvas is larger, but
                // RZKEY indexes still address the 6 x 22 key plane.
                if kind != Keyboard || effect == "CHROMA_CUSTOM" {
                    return Self::from_plane(kind, rows, cols, data);
                }
                Image::Colors(Plane {
                    rows,
                    cols,
                    data,
                    keys: Some(grid(&p["key"], 6, 22, key_color)?),
                })
            }
        };
        Some(Self { kind, image })
    }

    // Compose hotkeys without replacing another key or mutating a stored frame.
    pub(super) fn with_keys(&self, keys: &[Option<Rgb>]) -> Option<Self> {
        if self.kind != Kind::Keyboard || keys.len() != 6 * 22 {
            return None;
        }
        let mut plane = match &self.image {
            Image::Solid(color) => Plane {
                rows: 6,
                cols: 22,
                data: vec![*color; 6 * 22].into_boxed_slice(),
                keys: None,
            },
            Image::Colors(plane) => plane.clone(),
            Image::Hdk(_) => return None,
        };
        let layer = plane
            .keys
            .get_or_insert_with(|| vec![None; 6 * 22].into_boxed_slice());
        for (target, &value) in layer.iter_mut().zip(keys) {
            if value.is_some() {
                *target = value;
            }
        }
        Some(Self {
            kind: self.kind,
            image: Image::Colors(plane),
        })
    }

    pub fn cell(&self, layout: &Layout, cell: &Cell, index: usize) -> Rgb {
        let plane = match &self.image {
            Image::Solid(color) => return *color,
            Image::Colors(plane) => plane,
            Image::Hdk(rows) => {
                // Studio draws two folded strips per line. Use the same
                // five-bit column addresses as the catalog matrix renderer.
                let [led] = cell.leds.as_slice() else {
                    return [0; 3];
                };
                let led = usize::from(*led);
                return rows
                    .get(led / 32)
                    .and_then(|row| row.get(led % 32))
                    .copied()
                    .unwrap_or_default();
            }
        };
        let [x, y, ..] = cell.bounds.map(usize::from);
        let [width, height] = layout.size.map(usize::from);
        match self.kind {
            Kind::Keyboard => plane.keyboard(layout, cell, index),
            Kind::Mouse => plane.mouse(layout, cell),
            Kind::Mousepad => mat_color(&plane.data, layout, cell),
            Kind::Keypad => {
                // Keypads use a 4x5 master plane even on staggered hardware.
                // The optional thumb button shares the bottom-right cell.
                let [row, col] = cell.id.to_be_bytes().map(usize::from);
                plane.data[row.min(3) * 5 + col.min(4)]
            }
            Kind::Link if layout.cells.len() > 1 => {
                // A single LED on a separate part of the device keeps CL1.
                // The Core X has one outer logo and a strip below it.
                if layout.cells.len() == 16
                    && crate::studio::layout::find(0x0f1a, 0)
                        .is_some_and(|map| std::ptr::eq(map, layout))
                {
                    if cell.id == 0 {
                        return plane.data[0];
                    }
                    return link_color(&plane.data, scale(index.saturating_sub(1), 15, 4));
                }
                let segment = if height > width {
                    scale(y, height, 4)
                } else {
                    scale(x, width, 4)
                };
                link_color(&plane.data, segment)
            }
            Kind::Headset | Kind::Link => self.zone(cell.region, index, layout.cells.len()),
        }
    }

    pub fn zone(&self, id: u8, index: usize, count: usize) -> Rgb {
        let plane = match &self.image {
            Image::Solid(color) => return *color,
            Image::Colors(plane) => plane,
            Image::Hdk(rows) => {
                // Zone-only playback can resolve a complete set of strips
                // or blend the whole image when the strip order is unknown.
                if count == rows.len()
                    && let Some(row) = rows.get(index)
                {
                    return blend_lit(row.iter().copied());
                }
                return blend_lit(rows.as_flattened().iter().copied());
            }
        };
        let data = &plane.data;
        match self.kind {
            Kind::Mouse => plane.mouse_zone(id),
            Kind::Headset => {
                data[match id {
                    17 => 0,
                    16 => 1,
                    _ => index.min(4),
                }]
            }
            Kind::Link if count > 1 => link_color(data, scale(index, count, 4)),
            Kind::Link => data[0],
            Kind::Mousepad => data[scale(index, count, data.len())],
            Kind::Keyboard | Kind::Keypad => plane.blend(0..plane.cols),
        }
    }
}

fn scale(position: usize, size: usize, count: usize) -> usize {
    (position.saturating_mul(count) / size.max(1)).min(count - 1)
}

// One-key flashes should remain visible on a single-zone device.
fn blend_lit(pixels: impl Iterator<Item = Rgb>) -> Rgb {
    let mut sums = [0usize; 3];
    let mut lit = 0;
    for pixel in pixels.filter(|p| *p != [0; 3]) {
        for i in 0..3 {
            sums[i] += usize::from(pixel[i]);
        }
        lit += 1;
    }
    sums.map(|s| (s / lit.max(1)) as u8)
}

// Chroma Link 1 is the base for the whole product. Channels 2–5 can
// temporarily illuminate a section, returning to the base when cleared.
fn link_color(data: &[Rgb], segment: usize) -> Rgb {
    let over = data[1 + segment];
    if over == [0; 3] { data[0] } else { over }
}

fn mat_color(data: &[Rgb], layout: &Layout, cell: &Cell) -> Rgb {
    // The wide Strider geometry has eight lamps along each long side
    // and just three between the corners. Project the five virtual
    // samples per edge onto those spans. Share a sample at each split
    // so a single-position flash never falls between two lamps.
    if layout.cells.len() == 19 && layout.cells.last().is_some_and(|c| c.id == 0x408) {
        const LONG: [(usize, usize); 8] = [
            (0, 0),
            (1, 1),
            (2, 2),
            (2, 3),
            (3, 4),
            (4, 4),
            (5, 5),
            (6, 7),
        ];
        let [row, col] = cell.id.to_be_bytes();
        let (a, b) = match (row, col) {
            (0, 1..=8) => {
                let (a, b) = LONG[usize::from(col - 1)];
                ((14 + a) % 20, (14 + b) % 20)
            }
            (2, 8) => (2, 2),
            (4, 1..=8) => {
                let (a, b) = LONG[usize::from(col - 1)];
                (10 - b, 10 - a)
            }
            (3, 0) => (11, 12),
            (1, 0) => (12, 13),
            _ => return data[ring(layout, cell)],
        };
        return blend_lit([data[a], data[b]].into_iter());
    }
    data[ring(layout, cell)]
}

// Clockwise from the top right, five addresses per edge. Never assume the
// controller's wire order is the same as the visual perimeter.
fn ring(layout: &Layout, cell: &Cell) -> usize {
    // A nearest-edge projection loses entire channels on accessories
    // where the three legacy edges are folded into a single strip. Use
    // the local visual grid on those and on the regular three-sided mats.
    let [r, c] = cell.id.to_be_bytes().map(usize::from);
    let end = layout.cells.last().map(|c| c.id);
    match (layout.cells.len(), end, r, c) {
        (15, Some(0x00e | 0x90e), _, 0..=14) => return 14 - c,
        (12, Some(0xb00), 0..=11, 0) => return (r * 14 + 5) / 11,
        // Firefly, Firefly V2 and Base Station. Five positions per
        // side, with an optional fourth edge above the legacy ring.
        (15 | 19, Some(0x406 | 0x806), 0..=8, 0..=6) => {
            let step = if end == Some(0x806) { r / 2 } else { r };
            return match c {
                0 => 14 - step,
                6 => step,
                _ if r == 0 => 14 + c,
                _ => 10 - c,
            };
        }
        // Raptor has four lamps along each of the three edges.
        (12, Some(0x305), 0..=3, 0..=5) => {
            let step = |i: usize| [0, 1, 3, 4][i];
            return match c {
                0 => 14 - step(r),
                5 => step(r),
                _ => 5 + step(4 - c),
            };
        }
        _ => {}
    }
    let [x, y, ..] = cell.bounds.map(usize::from);
    let [width, height] = layout.size.map(usize::from);
    let x = scale(x, width, 1024);
    let y = scale(y, height, 1024);
    let edge = [1023 - x, 1023 - y, x, y]
        .into_iter()
        .enumerate()
        .min_by_key(|v| v.1)
        .unwrap()
        .0;
    edge * 5 + scale([y, 1023 - x, 1023 - y, x][edge], 1024, 5)
}

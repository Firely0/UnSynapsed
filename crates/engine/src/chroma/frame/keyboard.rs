//! RZKEY selects a key independently of the background canvas. Keep the
//! same logical addresses across compact, ISO, JIS and bordered layouts.
use super::{Cell, Layout, Plane, Rgb, scale};
use std::ops::Range;

impl Plane {
    pub(super) fn keyboard(&self, layout: &Layout, cell: &Cell, index: usize) -> Rgb {
        if layout.rows == 1 {
            // A strip keyboard's scan codes mark a representative key for
            // each zone. Include the other keys in that part of the canvas.
            let count = layout.cells.len().max(1);
            let i = index.min(count - 1);
            return self.blend(i * self.cols / count..(i + 1) * self.cols / count);
        }
        let address = key(layout, cell, index);
        if let Some(keys) = &self.keys
            && let Some((r, c)) = address.or_else(|| macro_coordinate(layout, cell))
            && let Some(color) = keys[r * 22 + c]
        {
            return color;
        }
        if let Some((r, c)) = address {
            let border = usize::from(self.rows == 8);
            return self.data[(r + border) * self.cols + c + border];
        }
        let [x, y, ..] = cell.bounds.map(usize::from);
        let [width, height] = layout.size.map(usize::from);
        let mut col = scale(x, width, self.cols);
        let mut row = scale(y, height, self.rows);
        if self.rows == 8 && cell.groups & (1 << 8) != 0 {
            // The border of the 8x24 canvas is reserved for underglow,
            // including lights on a wrist rest below the keys.
            if col.min(23 - col) < row.min(7 - row) {
                col = if col < 12 { 0 } else { 23 };
            } else {
                row = if row < 4 { 0 } else { 7 };
            }
        }
        self.data[row * self.cols + col]
    }

    // A single zone can't reproduce the grid. Blend lit cells, applying
    // explicit overrides (including black) before counting the lit cells.
    pub(super) fn blend(&self, columns: Range<usize>) -> Rgb {
        let border = usize::from(self.rows == 8);
        super::blend_lit(self.data.iter().enumerate().filter_map(|(i, &pixel)| {
            let row = i / self.cols;
            let col = i % self.cols;
            if !columns.contains(&col) {
                return None;
            }
            let key = self
                .keys
                .as_ref()
                .filter(|_| {
                    (border..border + 6).contains(&row) && (border..border + 22).contains(&col)
                })
                .and_then(|k| k[(row - border) * 22 + col - border]);
            Some(key.unwrap_or(pixel))
        }))
    }
}

fn key(layout: &Layout, cell: &Cell, index: usize) -> Option<(usize, usize)> {
    if cell.groups & (1 << 11) != 0 {
        return Some((0, 20)); // RZLED_LOGO
    }
    let same_row = |other: &&Cell| other.id >> 8 == cell.id >> 8;
    if let Some(hid) = cell.key {
        // Scan 2B can be ANSI backslash or the ISO key beside Return.
        if hid == 49
            && layout
                .cells
                .iter()
                .filter(same_row)
                .any(|c| c.key == Some(52))
        {
            return Some((3, 13)); // RZKEY_EUR_1
        }
        return key_coordinate(hid);
    }
    if cell.groups & ((1 << 6) | (1 << 7) | (1 << 8)) != 0 {
        return None;
    }
    if (layout.rows, layout.cols) == (8, 23)
        && crate::studio::layout::variants(0x0266).any(|(_, map)| std::ptr::eq(map, layout))
    {
        return analog_key(layout, cell.id);
    }
    // The catalog has no standalone set-1 scan for Pause or Fn. Recognize
    // them only next to their labelled neighbours on the same visual row.
    let previous = layout
        .cells
        .get(index.checked_sub(1)?)
        .filter(same_row)?
        .key?;
    match previous {
        71 => Some((0, 17)),  // Scroll Lock, Pause
        230 => Some((5, 12)), // Right Alt, Fn
        224 if layout.cells.get(index + 1).filter(same_row)?.key == Some(227) => Some((5, 12)),
        _ => None,
    }
}

// The Huntsman V2 Analog has a full visual key grid in devices/leds.tsv,
// including a left light strip, but no PC scans. Its visible IDs retain
// the ISO and JIS gaps. These coordinates affect colors only.
fn analog_key(layout: &Layout, id: u16) -> Option<(usize, usize)> {
    let has = |id| layout.visible().any(|c| c.id == id);
    let [row, col] = id.to_be_bytes().map(usize::from);
    let col = match (row, col) {
        (0, 1) | (1 | 2, 1..=13) | (2, 14) | (4, 1 | 3..=12 | 14) | (5, 1..=4 | 7) => col,
        (1, 14) if has(0x10f) => return Some((0, 21)), // Yen
        (1, 14) => 14,
        (3, 14) if !has(0x30f) => 14, // ANSI Enter
        (4, 2) => {
            if has(0x401) {
                2
            } else {
                1
            }
        }
        (4, 13) => {
            if has(0x40e) {
                13
            } else {
                14
            }
        }
        (0, 4..=18) | (1..=2, 15..=22) | (3, 2..=22) | (4, 17..=22) | (5, 10..=22) => col - 1,
        _ => return None,
    };
    Some((row, col))
}

// The BlackWidow layouts number the column from M1 at the bottom.
// RZKEY_MACRO1..5 are explicit key overrides. M6 and unmasked keys
// continue to follow the visual color plane, including its top row.
fn macro_coordinate(layout: &Layout, cell: &Cell) -> Option<(usize, usize)> {
    let is_macro = |c: &Cell| c.groups & (1 << 6) != 0 && c.visible();
    if !is_macro(cell) {
        return None;
    }
    let number = 1 + layout
        .cells
        .iter()
        .filter(|c| is_macro(c) && c.bounds[1] > cell.bounds[1])
        .count();
    (number <= 5).then_some((number, 0))
}

pub(in crate::chroma) fn key_coordinate(hid: u8) -> Option<(usize, usize)> {
    // USB keyboard page 0x07 to RZKEY. Keep the column gaps for the
    // function row, navigation block and number pad.
    const LETTERS: [u16; 26] = [
        0x302, 0x407, 0x405, 0x304, 0x204, 0x305, 0x306, 0x307, 0x209, 0x308, 0x309, 0x30a, 0x409,
        0x408, 0x20a, 0x20b, 0x202, 0x205, 0x303, 0x206, 0x208, 0x406, 0x203, 0x404, 0x207, 0x403,
    ];
    let address = match hid {
        4..=29 => LETTERS[usize::from(hid - 4)],
        30..=39 => 0x102 + u16::from(hid - 30),
        40..=57 => [
            0x30e, 0x001, 0x10e, 0x201, 0x507, 0x10c, 0x10d, 0x20c, 0x20d, 0x20e, 0x30d, 0x30b,
            0x30c, 0x101, 0x40a, 0x40b, 0x40c, 0x301,
        ][usize::from(hid - 40)],
        58..=69 => 3 + u16::from(hid - 58),
        70..=88 => [
            0x00f, 0x010, 0x011, 0x10f, 0x110, 0x111, 0x20f, 0x210, 0x211, 0x511, 0x50f, 0x510,
            0x410, 0x112, 0x113, 0x114, 0x115, 0x215, 0x415,
        ][usize::from(hid - 70)],
        89..=97 => 0x412 - u16::from((hid - 89) / 3) * 256 + u16::from((hid - 89) % 3),
        98..=101 => [0x513, 0x514, 0x402, 0x50d][usize::from(hid - 98)],
        // USB International 1..5: Ro, Kana, Yen, Henkan, Muhenkan.
        0x87..=0x8b => [0x40d, 0x50a, 0x015, 0x509, 0x504][usize::from(hid - 0x87)],
        0x90 => 0x509, // Korean Hangul/English
        224..=231 => {
            [0x501, 0x401, 0x503, 0x502, 0x50e, 0x40e, 0x50b, 0x50c][usize::from(hid - 224)]
        }
        _ => return None,
    };
    Some((usize::from(address / 256), usize::from(address % 256)))
}

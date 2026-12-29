//! Use the named RZLED / RZLED2 addresses. The virtual 9x7 mouse has
//! many unused cells, so a plain resize can lose entire strips.
use super::{Cell, Layout, Plane, Rgb, scale};

impl Plane {
    // Map a validated, one-based RZLED to either native mouse canvas.
    // The legacy array reserves entry zero. Bottom LEDs only exist in V2.
    pub(super) fn mouse_led(&self, led: usize) -> usize {
        debug_assert!((1..=17).contains(&led));
        if self.rows == 1 {
            return led;
        }
        match led {
            1 => 2 * 7 + 3,
            2 => 7 * 7 + 3,
            3 => 4 * 7 + 3,
            4..=10 => (led - 3) * 7,
            _ => (led - 10) * 7 + 6,
        }
    }

    fn side(&self, left: bool, position: usize) -> Rgb {
        self.data[self.mouse_led(if left { 4 } else { 11 } + position)]
    }

    pub(super) fn mouse_zone(&self, id: u8) -> Rgb {
        let legacy = self.rows == 1;
        match id {
            1 => self.data[self.mouse_led(1)],
            4 => self.data[self.mouse_led(2)],
            16 | 17 => self.side(id == 17, if legacy { 0 } else { 3 }),
            10 | 11 => {
                // A unified underglow or side-strip zone cannot address the
                // individual LEDs. Include the bottom edge for underglow.
                let sides = (0..7).flat_map(|i| [self.side(true, i), self.side(false, i)]);
                let bottom = if id == 10 && !legacy {
                    &self.data[8 * 7 + 1..8 * 7 + 6]
                } else {
                    &[]
                };
                super::blend_lit(sides.chain(bottom.iter().copied()))
            }
            _ => self.data[self.mouse_led(3)],
        }
    }

    pub(super) fn mouse(&self, layout: &Layout, cell: &Cell) -> Rgb {
        if cell.groups & (1 << 15) != 0 || cell.region == 1 {
            return self.mouse_zone(1);
        }
        if cell.groups & (1 << 11) != 0 || cell.region == 4 {
            return self.mouse_zone(4);
        }
        if cell.groups & (1 << 16) != 0 || cell.region == 5 {
            return self.mouse_zone(5);
        }
        let [x, y, ..] = cell.bounds.map(usize::from);
        let [width, height] = layout.size.map(usize::from);
        // Scale each side independently. Lancehead stops well before the
        // logo. Basilisk Ultimate has different strip lengths on each side.
        for (left, group) in [(true, (1 << 9) | (1 << 12)), (false, (1 << 10) | (1 << 13))] {
            if cell.groups & group != 0 {
                let mut count = 0;
                let mut rank = 0;
                for other in layout.visible().filter(|c| c.groups & group != 0) {
                    count += 1;
                    rank += usize::from(other.bounds[1] < cell.bounds[1]);
                }
                let position = if count <= 1 {
                    3
                } else {
                    ((rank * 6 + (count - 1) / 2) / (count - 1)).min(6)
                };
                return self.side(left, position);
            }
        }
        let side = scale(y, height, 7);
        if matches!(cell.region, 16 | 17) {
            return self.side(cell.region == 17, side);
        }
        if cell.region == 10
            || cell.groups & (1 << 8) != 0
            || (cell.region == 0 && layout.cells.len() > 2)
        {
            let col = scale(x, width, 7);
            if self.rows == 9 {
                // Some mice have only a row of bottom LEDs, including both
                // corners. Their visual columns already span the five slots.
                if cell.groups & (1 << 8) != 0
                    && cell.id >> 8 == 6
                    && cell.id & 255 < 5
                    && layout
                        .cells
                        .iter()
                        .filter(|c| c.groups & (1 << 8) != 0)
                        .all(|c| c.id >> 8 == 6)
                {
                    return self.data[8 * 7 + 1 + usize::from(cell.id & 255)];
                }
                if (1..=5).contains(&col) && scale(y, height, 8) >= 6 {
                    return self.data[8 * 7 + col];
                }
            }
            return self.side(x < width / 2, side);
        }
        self.mouse_zone(cell.region)
    }
}

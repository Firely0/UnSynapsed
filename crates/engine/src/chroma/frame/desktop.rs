//! The SDK defines a 19 by 37 virtual device. It doesn't supply a physical
//! desk layout with each frame. Sample the whole canvas for each registered
//! class, keeping gradients and edge colors consistent across devices.
//! <https://assets.razerzone.com/dev_portal/REST/html/md__r_e_s_t_external_03_desktop.html>
use super::{Frame, Kind, Rgb, Value, bgr, grid};
use std::collections::BTreeSet;

const ROWS: usize = 19;
const COLS: usize = 37;

impl Frame {
    pub(in crate::chroma) fn desktop(kinds: &BTreeSet<Kind>, v: &Value) -> Option<Vec<Self>> {
        match v.get("effect")?.as_str()? {
            "CHROMA_STATIC" | "CHROMA_NONE" => {
                kinds.iter().map(|&kind| Self::parse(kind, v)).collect()
            }
            "CHROMA_CUSTOM" => {
                let pixels = grid(&v["param"], ROWS, COLS, bgr)?;
                kinds.iter().map(|&kind| project(kind, &pixels)).collect()
            }
            _ => None,
        }
    }
}

fn project(kind: Kind, pixels: &[Rgb]) -> Option<Frame> {
    let (rows, cols) = match kind {
        Kind::Keyboard => (8, 24),
        Kind::Keypad => (4, 5),
        Kind::Mouse => (9, 7),
        Kind::Mousepad => (1, 20),
        Kind::Headset | Kind::Link => (1, 5),
    };
    let step = |i: usize, n: usize, size: usize| (i * (size - 1) + (n - 1) / 2) / (n - 1);
    let sample = |i| {
        let (x, y) = match kind {
            // Each edge owns five samples clockwise from the upper right.
            Kind::Mousepad => {
                let t = i % 5;
                match i / 5 {
                    0 => (COLS - 1, step(t, 6, ROWS)),
                    1 => (step(5 - t, 6, COLS), ROWS - 1),
                    2 => (0, step(5 - t, 6, ROWS)),
                    _ => (step(t, 6, COLS), 0),
                }
            }
            // The first two channels address the left and right ear.
            Kind::Headset => (step([0, 4, 1, 2, 3][i], 5, COLS), ROWS / 2),
            // Base color at the center, then the four spatial overlays.
            Kind::Link => (
                if i == 0 {
                    COLS / 2
                } else {
                    step(i - 1, 4, COLS)
                },
                ROWS / 2,
            ),
            _ => (step(i % cols, cols, COLS), step(i / cols, rows, ROWS)),
        };
        pixels[y * COLS + x]
    };
    Frame::from_plane(kind, rows, cols, (0..rows * cols).map(sample).collect())
}

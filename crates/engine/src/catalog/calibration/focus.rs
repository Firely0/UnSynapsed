//! Surface modes on the Smart PixArt engine. A mat name is local metadata.
//! The sensor stores curves, not the requested level or the original sample.
//! Compare the actual curves on readback. Several samples can produce the
//! same bytes, so never infer a particular mat (or sample) from a reply.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

mod protocol;
pub(super) use protocol::Sampling;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Curves {
    Symmetric([u8; 8]),
    Separate { landing: [u8; 8], lift: [u8; 5] },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    sampled: bool,
    curves: Curves,
}

impl Profile {
    pub(super) fn new(lift: u8, landing: Option<u8>, sample: Option<[u8; 2]>) -> Result<Self> {
        ensure!(
            (1..=10).contains(&lift),
            "Choose a lift-off value from 1 to 10"
        );
        ensure!(
            landing.is_none_or(|v| (1..lift).contains(&v)),
            "Landing must be below lift-off"
        );
        ensure!(
            sample.is_none_or(|v| usable(v, lift)),
            "The optical sensor did not return a complete calibration."
        );
        Ok(Self {
            sampled: sample.is_some(),
            curves: match landing {
                None => Curves::Symmetric(symmetric(lift, sample)),
                Some(n) => Curves::Separate {
                    landing: down(n, sample),
                    lift: up(lift, sample),
                },
            },
        })
    }

    pub(super) fn mode(self) -> u8 {
        match (self.sampled, self.curves) {
            (false, Curves::Symmetric(_)) => 3,
            (false, Curves::Separate { .. }) => 4,
            (true, Curves::Symmetric(_)) => 5,
            (true, Curves::Separate { .. }) => 6,
        }
    }

    pub(super) fn fits(self, custom: bool, asymmetric: bool) -> bool {
        (!self.sampled || custom) && (asymmetric || matches!(self.curves, Curves::Symmetric(_)))
    }

    // Deserialization, sensor reports and user-created profiles share one
    // allowlist. The third byte determines B for each candidate level. In
    // separate mode both curves must have come from the very same sample.
    pub(super) fn valid(self) -> bool {
        match self.curves {
            Curves::Symmetric(row) => possible(self.sampled, row[2], 1..=10, |n, ab| {
                symmetric(n, ab) == row
            }),
            Curves::Separate { landing, lift } => {
                possible(self.sampled, lift[2], 2..=10, |n, ab| {
                    up(n, ab) == lift && (1..n).any(|k| down(k, ab) == landing)
                })
            }
        }
    }
}

fn possible(
    sampled: bool,
    scaled: u8,
    mut levels: std::ops::RangeInclusive<u8>,
    test: impl Fn(u8, Option<[u8; 2]>) -> bool,
) -> bool {
    levels.any(|n| {
        if !sampled {
            return test(n, None);
        }
        let Some(b) = scaled.checked_sub((n - 1) * 3) else {
            return false;
        };
        (1..=255).any(|a| usable([a, b], n) && test(n, Some([a, b])))
    })
}

fn usable([a, b]: [u8; 2], level: u8) -> bool {
    a != 0 && b != 0 && b.checked_add(3 * (level - 1)).is_some()
}

// Level 10 has a separate ceiling. Keep the interpolation in tenths until
// quantization to avoid rounding in the middle or wrapping large samples.
fn measured(n: u8, [a, b]: [u8; 2]) -> (u8, u8) {
    let k = u16::from(n - 1);
    let x = ((u16::from(a) * (10 - k) + 8 * k) / 10) as u8;
    (if n == 10 { x.min(10) } else { x }, b + 3 * (n - 1))
}

fn speed(n: u8) -> u8 {
    match n {
        1 => 15,
        2 => 13,
        3..=5 => 10,
        _ => 8,
    }
}

fn height(n: u8) -> u8 {
    if n > 6 { 56 } else { 48 }
}

fn symmetric(n: u8, sample: Option<[u8; 2]>) -> [u8; 8] {
    let (x, z) = if let Some(ab) = sample {
        measured(n, ab)
    } else {
        (
            57 - 5 * n,
            [3, 8, 11, 14, 17, 19, 23, 26, 29, 32][usize::from(n - 1)],
        )
    };
    let (p, q) = if (n > 6) == sample.is_some() {
        (5, 15)
    } else {
        (0, 14)
    };
    [x, height(n), z, 8, z.max(10), p, q, speed(n)]
}

fn up(n: u8, sample: Option<[u8; 2]>) -> [u8; 5] {
    let (x, z) = match sample {
        Some(ab) => measured(n, ab),
        None => (if n == 10 { 10 } else { 51 - 4 * n }, n * 3),
    };
    [x, height(n), z, z.max(10), speed(n)]
}

fn down(n: u8, sample: Option<[u8; 2]>) -> [u8; 8] {
    let [x, y, z, max, last] = up(n, sample);
    let flags = if sample.is_some() { 8 } else { 0x88 };
    let offset = match n {
        1 => 5,
        2..=6 => 15,
        _ => 0,
    };
    let tail = if (n > 6) == sample.is_some() { 15 } else { 14 };
    [x, y, z, flags, max, offset, tail, last]
}

#[cfg(test)]
mod tests;

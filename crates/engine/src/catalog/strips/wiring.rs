//! Port geometry used for both hit testing in Studio and spatial playback.
//! Bends move LEDs without changing their wire order or selection IDs.
use super::{Ports, TOTAL, spec};
use crate::{
    product::{Preference, Preferences},
    studio::layout::{Cell, Layout},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub const KEY: &str = "Customize\u{1f}ARGB Port\u{1f}Layout";
pub const FANS: [u8; 14] = [6, 8, 9, 10, 12, 15, 16, 18, 20, 22, 24, 25, 32, 40];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub fan: bool,
    pub lengths: Vec<u8>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wiring(pub [Port; 6]);
impl Port {
    pub fn count(&self) -> u32 {
        self.lengths
            .iter()
            .fold(0u32, |sum, &v| sum.saturating_add(u32::from(v)))
    }
    pub fn validate(&self, limit: u8) -> bool {
        self.name.chars().count() <= 64
            && !self.name.chars().any(char::is_control)
            && self.count() <= u32::from(limit)
            && if self.fan {
                self.lengths.iter().all(|v| FANS.contains(v))
            } else {
                self.lengths.len() <= 4 && !self.lengths.contains(&0) && !self.crosses()
            }
    }
    pub fn crosses(&self) -> bool {
        self.lengths.len() == 4
            && (self.lengths[3] > self.lengths[1]
                || (self.lengths[3] == self.lengths[1] && self.lengths[2] < self.lengths[0]))
    }
    pub fn points(&self) -> Vec<[f32; 2]> {
        let mut pts = Vec::new();
        let mut x = 0.;
        let mut y = 0.;
        for (i, &size) in self.lengths.iter().enumerate() {
            if self.fan {
                let radius = f32::from(size) / std::f32::consts::TAU;
                for j in 0..size {
                    let theta = std::f32::consts::TAU * f32::from(j) / f32::from(size);
                    pts.push([x + radius * (1. + theta.sin()), -radius * theta.cos()]);
                }
                x += 2. * radius + 2.;
            } else {
                let [dx, dy] = [[1., 0.], [0., 1.], [-1., 0.], [0., -1.]][i];
                for _ in 0..size {
                    x += dx;
                    y += dy;
                    pts.push([x, y])
                }
            }
        }
        pts
    }
}
impl Wiring {
    pub fn get(values: &Preferences) -> Self {
        if let Some(Preference::Wiring(w)) = values.get(KEY) {
            (**w).clone()
        } else {
            Self::default()
        }
    }
    pub fn validate(&self, pid: u16) -> Result<()> {
        let Some((_, rows, n)) = spec(pid) else {
            anyhow::bail!("Not an addressable lighting controller")
        };
        ensure!(
            self.0
                .iter()
                .enumerate()
                .all(|(i, p)| p.validate(n) && (i < usize::from(rows) || *p == Port::default())),
            "Check the ARGB layout"
        );
        ensure!(
            self.0.iter().map(Port::count).sum::<u32>() <= u32::from(TOTAL),
            "This controller allows up to {TOTAL} LEDs."
        );
        Ok(())
    }
    pub fn layout(&self, pid: u16, active: Option<&Ports>) -> Result<Layout> {
        self.validate(pid)?;
        if let Some(p) = active {
            p.limits(pid)?
        }
        let (_, rows, cols) = spec(pid).unwrap();
        let mut all = Vec::new();
        let (mut width, mut height) = (0f32, 0f32);
        for i in 0..rows {
            let idx = usize::from(i);
            let length = active.map_or(u16::from(cols), |c| c.length(idx));
            if length == 0 {
                continue;
            }
            let saved = &self.0[idx];
            let port = if saved.count() == u32::from(length) {
                saved.clone()
            } else {
                Port {
                    lengths: vec![length as u8],
                    ..Default::default()
                }
            };
            let mut pts = port.points();
            let min = |d: usize| pts.iter().map(|p| p[d]).fold(f32::INFINITY, f32::min);
            let left = min(0);
            let top = min(1);
            let row_top = height;
            for pos in &mut pts {
                pos[0] += 0.5 - left;
                pos[1] += row_top + 0.5 - top;
                width = width.max(pos[0] + 0.5);
                height = height.max(pos[1] + 0.5);
            }
            all.push((i, pts));
            height += 1.5;
        }
        ensure!(!all.is_empty(), "Connect at least one strip or fan.");
        height -= 1.5;
        let unit = 4096. / width.max(height);
        let fixed = |v: f32| (v * unit).round() as u16;
        let mut cells = vec![];
        for (i, row) in all {
            for (j, [x, y]) in row.into_iter().enumerate() {
                cells.push(Cell {
                    id: u16::from(i) * 256 + j as u16,
                    region: 26 + i,
                    key: None,
                    groups: 1 << (24 + i),
                    bounds: [fixed(x), fixed(y), fixed(0.77), fixed(0.77)],
                    leds: vec![u16::from(i) * 128 + j as u16],
                })
            }
        }
        Ok(Layout {
            frames: true,
            key_span: None,
            horizontal_key_span: None,
            rows,
            cols,
            cells,
            size: [fixed(width), fixed(height)],
            outline: 247,
            design_size: 1280,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::strips::WIRELESS;
    #[test]
    fn bends_and_fan_rings_keep_the_wire_ids() -> Result<()> {
        let mut w = Wiring::default();
        let p = Ports {
            physical: [32, 16, 0, 0, 0, 0],
            configured: [0; 6],
        };
        let before = w.layout(WIRELESS, Some(&p))?;
        w.0[0].lengths = vec![8; 4];
        w.0[1].lengths = vec![8, 8];
        w.0[1].fan = true;
        let after = w.layout(WIRELESS, Some(&p))?;
        assert_eq!(before.all(), after.all());
        assert_eq!(after.cells.len(), 48);
        assert_ne!(before.cells[9].bounds, after.cells[9].bounds);
        assert_eq!(
            after
                .cells
                .iter()
                .map(|c| c.bounds)
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            48
        );
        assert!(after.cells.iter().all(|c| c.region == 26 || c.region == 27));
        w.0[1].lengths.push(7);
        assert!(w.validate(WIRELESS).is_err());
        Ok(())
    }
}

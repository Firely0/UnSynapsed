//! External fans use three distinct formats. An enclosure owns its airflow
//! until opted into a temperature curve. A PWM channel reports measured RPM
//! separately from its duty cycle and the pad uses 50 RPM steps.
use super::{Control, Link, Session, Value};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod hardware;
pub use hardware::Reading;
pub(super) use hardware::{pad_power, pwm, read};
pub mod session;
pub mod shortcut;
#[cfg(test)]
mod tests;

pub const PAD: u16 = 0xf43;
pub const CORE: u16 = 0xf51;
pub const PWM: u16 = 0xf3c;

pub fn ports(pid: u16) -> std::ops::RangeInclusive<u8> {
    1..=match pid {
        PAD | CORE => 1,
        PWM => 8,
        _ => 0,
    }
}
pub fn name(pid: u16, n: u8) -> String {
    match pid {
        PAD => "Cooling pad".into(),
        CORE => "Chassis fan".into(),
        _ => format!("Fan {n}"),
    }
}
pub fn tab(pid: u16) -> &'static str {
    if pid == CORE {
        "Customize"
    } else {
        "Performance"
    }
}
pub fn key(pid: u16) -> String {
    crate::product::preference_key(tab(pid), "Fan Control", "Programs")
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Auto,
    Fixed,
    Curve,
    Off,
}
impl Mode {
    pub fn label(self, pid: u16) -> &'static str {
        match (pid, self) {
            (PWM, Self::Auto) => "Preset",
            (PWM, Self::Fixed) => "Manual",
            (PWM, Self::Curve) => "Advanced",
            (PAD, Self::Auto) => "On device",
            (_, Self::Auto) => "Auto",
            (_, Self::Fixed) => "Fixed RPM",
            (_, Self::Curve) => "Smart Fan Curve",
            (_, Self::Off) => "Fan off",
        }
    }
}
pub fn modes(pid: u16) -> &'static [Mode] {
    use Mode::*;
    match pid {
        CORE => &[Auto, Curve],
        PAD => &[Fixed, Curve, Auto, Off],
        PWM => &[Auto, Fixed, Curve],
        _ => &[],
    }
}
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Cpu,
    Gpu,
    Both,
    Chassis,
}
impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Chassis => "Chassis",
            Self::Both => "CPU + GPU",
        }
    }
}
pub fn sources(pid: u16) -> &'static [Source] {
    use Source::*;
    match pid {
        CORE => &[Gpu, Chassis],
        PAD => &[Cpu, Gpu, Both],
        PWM => &[Cpu],
        _ => &[],
    }
}

pub type Points = Vec<(u8, u16)>;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Curve {
    pub source: Source,
    pub index: u8,
    pub points: Points,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub mode: Mode,
    pub index: u8,
    pub fixed: u8,
    pub levels: [u16; 3],
    // A sparse imported pad preset has no speed. Its zero placeholder
    // cannot be used as a setpoint or a complete shortcut speed table.
    #[serde(default, skip_serializing_if = "all_present")]
    pub unset: [bool; 3],
    pub source: Source,
    pub curves: Vec<Curve>,
}
fn all_present(unset: &[bool; 3]) -> bool {
    !unset.iter().any(|v| *v)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Plans {
    pub channels: BTreeMap<u8, Program>,
    #[serde(default)]
    pub names: BTreeMap<u8, String>,
    #[serde(default)]
    pub show_rpm: bool,
    #[serde(default)]
    pub linked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<u8>,
}

impl Plans {
    pub fn validate(&self, pid: u16) -> Result<()> {
        self.check(pid, false)
    }

    /// Storage can retain PWM labels without a thermal plan and unavailable
    /// pad speeds while the user reviews a draft. Device requests cannot.
    pub fn validate_saved(&self, pid: u16) -> Result<()> {
        self.check(pid, true)
    }

    fn check(&self, pid: u16, draft: bool) -> Result<()> {
        let labels = draft && pid == PWM && !self.linked && !self.names.is_empty();
        ensure!(
            (!self.channels.is_empty() || labels) && self.channels.len() <= 8,
            "Choose at least one fan"
        );
        ensure!(
            (!self.linked || pid == PWM) && self.selected.is_none_or(|n| ports(pid).contains(&n)),
            "Invalid fan group"
        );
        for (&port, p) in &self.channels {
            ensure!(ports(pid).contains(&port), "Unrecognized fan channel");
            if draft {
                p.validate_saved(pid)?;
            } else {
                p.validate(pid)?;
            }
        }
        for (&port, name) in &self.names {
            ensure!(
                pid == PWM
                    && ports(pid).contains(&port)
                    && !name.trim().is_empty()
                    && name.chars().count() <= 40
                    && !name.chars().any(char::is_control),
                "Invalid fan name"
            );
        }
        Ok(())
    }
}
pub fn limits(pid: u16) -> (u16, u16) {
    match pid {
        PAD => (500, 2700),
        CORE => (1000, 3000),
        PWM => (20, 100),
        _ => (0, 0),
    }
}
impl Program {
    pub fn default_for(pid: u16) -> Self {
        Self {
            mode: if pid == PAD { Mode::Fixed } else { Mode::Auto },
            index: if pid == CORE { 0 } else { 1 },
            fixed: if pid == PAD { 1 } else { 0 },
            source: if pid == CORE {
                Source::Gpu
            } else {
                Source::Cpu
            },
            curves: vec![],
            unset: [false; 3],
            levels: match pid {
                PAD => [1600, 2200, 2700],
                CORE => [1000; 3],
                _ => [66; 3],
            },
        }
    }
    pub fn fixed_speed(&self) -> Option<u16> {
        let i = usize::from(self.fixed);
        (!*self.unset.get(i)?).then_some(self.levels[i])
    }

    pub fn validate(&self, pid: u16) -> Result<()> {
        self.validate_saved(pid)?;
        ensure!(
            self.mode != Mode::Fixed || self.fixed_speed().is_some(),
            "Missing fixed fan speed"
        );
        Ok(())
    }

    pub fn validate_saved(&self, pid: u16) -> Result<()> {
        ensure!(
            modes(pid).contains(&self.mode)
                && sources(pid).contains(&self.source)
                && self.index < 3
                && self.fixed < if pid == PAD { 3 } else { 1 },
            "Unsupported fan selection"
        );
        let (min, max) = limits(pid);
        ensure!(
            self.levels.iter().zip(self.unset).all(|(v, missing)| {
                if missing {
                    pid == PAD && *v == 0
                } else {
                    (min..=max).contains(v) && (pid != PAD || v % 50 == 0)
                }
            }),
            "Invalid fan speed"
        );
        ensure!(self.curves.len() <= 9, "Too many fan curves");
        for (i, c) in self.curves.iter().enumerate() {
            ensure!(
                sources(pid).contains(&c.source)
                    && c.index < 3
                    && (pid != PWM || c.index == 0)
                    && !self.curves[..i]
                        .iter()
                        .any(|prev| prev.source == c.source && prev.index == c.index),
                "Invalid fan curve selector"
            );
            ensure!(
                (2..=16).contains(&c.points.len())
                    && c.points
                        .iter()
                        .all(|&(t, n)| (10..=110).contains(&t) && (min..=max).contains(&n))
                    && c.points
                        .windows(2)
                        .all(|w| w[0].0 < w[1].0 && w[0].1 <= w[1].1),
                "Use increasing temperatures and non-decreasing speeds inside the supported range"
            );
        }
        Ok(())
    }
    pub fn preset(&self, pid: u16) -> &'static str {
        self.options(pid)[self.index_for(pid) as usize]
    }
    pub fn index_for(&self, pid: u16) -> u8 {
        if self.mode == Mode::Fixed && pid == PAD {
            self.fixed
        } else if pid == PWM && self.mode == Mode::Curve {
            0
        } else {
            self.index
        }
    }
    pub fn options(&self, pid: u16) -> [&'static str; 3] {
        match (pid, self.mode) {
            (PAD, Mode::Fixed) => ["Low", "Medium", "High"],
            (PWM, _) => ["Quiet", "Normal", "Performance"],
            _ => ["Quiet", "Balanced", "Performance"],
        }
    }
    pub fn points(&self, pid: u16) -> &[(u8, u16)] {
        let index = self.index_for(pid);
        self.curves
            .iter()
            .find(|c| c.index == index && c.source == self.source)
            .map_or_else(|| factory(pid, self.source, index), |c| c.points.as_slice())
    }
    pub fn replace(&mut self, pid: u16, points: Points) {
        let index = self.index_for(pid);
        self.curves
            .retain(|c| !(c.index == index && c.source == self.source));
        if factory(pid, self.source, index) != points {
            self.curves.push(Curve {
                source: self.source,
                index,
                points,
            });
        }
    }
    pub fn at(&self, pid: u16, t: u16) -> u16 {
        let pts = self.points(pid);
        let (lo, hi) = limits(pid);
        // PWM sets the duty of the next temperature bucket. The other two
        // controllers use linear interpolation at the measured temperature.
        let target = if pid == PWM {
            pts.iter()
                .find(|(x, _)| u16::from(*x) * 10 > t)
                .map_or(hi, |p| p.1)
        } else if t <= u16::from(pts[0].0) * 10 {
            pts[0].1
        } else {
            pts.windows(2)
                .find_map(|w| {
                    let [(a, b), (x, y)] = [w[0], w[1]];
                    let x = u32::from(x) * 10;
                    let a = u32::from(a) * 10;
                    let t = u32::from(t);
                    if t > x {
                        return None;
                    }
                    let span = x - a;
                    Some(b + (((t - a) * u32::from(y - b) + span / 2) / span) as u16)
                })
                .unwrap_or(pts.last().unwrap().1)
        };
        if t >= 1000 {
            hi
        } else if pid == PAD {
            target / 50 * 50
        } else {
            target.clamp(lo, hi)
        }
    }
}

pub fn factory(pid: u16, source: Source, index: u8) -> &'static [(u8, u16)] {
    use Source::*;
    match (pid, source, index) {
        (PWM, _, _) => &[
            (20, 33),
            (30, 33),
            (40, 50),
            (50, 66),
            (60, 75),
            (70, 85),
            (80, 95),
            (90, 100),
            (100, 100),
        ],
        (PAD, Cpu, 0) => &[(40, 500), (50, 500), (85, 1000), (90, 1600), (100, 1600)],
        (PAD, Cpu, 1) => &[(40, 1000), (90, 2200), (100, 2200)],
        (PAD, Cpu, _) => &[(40, 1000), (55, 2000), (80, 2700), (100, 2700)],
        (PAD, _, 0) => &[(30, 500), (40, 500), (75, 1000), (80, 1600), (90, 1600)],
        (PAD, _, 1) => &[(30, 1000), (80, 2200), (90, 2200)],
        (PAD, _, _) => &[(30, 1000), (45, 2000), (70, 2700), (90, 2700)],
        (CORE, Gpu, 0) => &[
            (50, 1000),
            (60, 1200),
            (65, 1400),
            (70, 1650),
            (75, 1900),
            (80, 2200),
            (85, 2500),
        ],
        (CORE, Gpu, 1) => &[
            (45, 1050),
            (55, 1300),
            (60, 1600),
            (65, 1900),
            (70, 2200),
            (75, 2450),
            (80, 2650),
            (85, 2800),
        ],
        (CORE, Gpu, _) => &[
            (40, 1200),
            (50, 1600),
            (60, 2000),
            (65, 2300),
            (70, 2500),
            (75, 2650),
            (80, 2750),
            (85, 2800),
        ],
        (CORE, _, 0) => &[
            (30, 1000),
            (35, 1150),
            (40, 1300),
            (45, 1500),
            (50, 1750),
            (55, 2000),
            (60, 2250),
        ],
        (CORE, _, 1) => &[
            (25, 1000),
            (30, 1150),
            (35, 1300),
            (40, 1550),
            (45, 1800),
            (50, 2050),
            (55, 2300),
            (60, 2550),
        ],
        (CORE, _, _) => &[
            (20, 1000),
            (25, 1150),
            (30, 1300),
            (35, 1550),
            (40, 1800),
            (45, 2050),
            (50, 2300),
            (55, 2550),
            (60, 2800),
        ],
        _ => &[],
    }
}

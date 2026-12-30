//! Local system power preferences. Curves are authored in RPM, independent
//! of the 100 RPM wire unit. Loading a profile never starts a sensor or fan.
use super::*;
use crate::product::preference_key;
pub fn key() -> String {
    preference_key("Performance", "Performance Modes", "Power sources")
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub c: u8,
    pub cpu: u16,
    pub gpu: u16,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sensor {
    Cpu,
    Gpu,
    Both,
}
impl Sensor {
    pub fn cpu(self) -> bool {
        self != Self::Gpu
    }
    pub fn gpu(self) -> bool {
        self != Self::Cpu
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Both => "CPU and GPU",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Curve {
    pub source: Sensor,
    pub cpu: Vec<Point>,
    pub gpu: Vec<Point>,
}
static CURVES: LazyLock<BTreeMap<(u16, u8), Curve>> = LazyLock::new(|| {
    include_str!("../../../../../../devices/fan-curves.tsv")
        .lines()
        .filter(|s| !s.starts_with('#') && !s.trim().is_empty())
        .map(|s| {
            let words = s.split('\t').collect::<Vec<_>>();
            let &[pid, mode, cpu, gpu] = words.as_slice() else {
                panic!("Invalid fan curve row")
            };
            let series = |v: &str| {
                v.split_ascii_whitespace()
                    .map(|p| {
                        let mut a = p.split(':');
                        Point {
                            c: a.next().unwrap().parse().unwrap(),
                            cpu: a.next().unwrap().parse().unwrap(),
                            gpu: a.next().unwrap().parse().unwrap(),
                        }
                    })
                    .collect::<Vec<_>>()
            };
            (
                (u16::from_str_radix(pid, 16).unwrap(), mode.parse().unwrap()),
                Curve {
                    source: Sensor::Cpu,
                    cpu: series(cpu),
                    gpu: series(gpu),
                },
            )
        })
        .collect()
});
pub fn factory(pid: u16, mode: u8) -> Option<&'static Curve> {
    CURVES.get(&(pid, mode))
}
pub fn graph(pid: u16) -> bool {
    factory(pid, 0).is_some()
}
pub fn offset(pid: u16, mode: u8) -> u16 {
    factory(pid, mode).map_or(0, |c| c.cpu[0].cpu.saturating_sub(c.cpu[0].gpu))
}
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Control {
    #[default]
    Auto,
    Fixed,
    Curve,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tuning {
    pub control: Control,
    pub fixed: Option<u16>,
    pub curve: Option<Curve>,
    pub levels: Option<[u8; 2]>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bank {
    pub mode: u8,
    pub settings: BTreeMap<u8, Tuning>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub plugged: Bank,
    pub battery: Bank,
}
impl Plan {
    // A saved bank can differ from the EC after a cancelled confirmation,
    // a power transition, or an offline edit. Offer one verified change at
    // a time. A mode switch invalidates the previous mode's RPM limits.
    pub fn next_change(&self, live: Setting) -> Result<Option<Setting>> {
        self.validate(live.pid)?;
        let bank = self.bank(live.battery);
        let mode = bank.definition(live.pid, live.battery)?;
        let tune = bank.tuning();
        let mut next = live;
        if live.code != mode.code(live.battery) {
            next.select(mode.code(live.battery));
        } else {
            match tune.control {
                Control::Auto if live.fixed() => next.set_rpm(0),
                Control::Fixed => {
                    let rpm = tune.fixed.context("Select a fixed speed first.")?;
                    let speed = (rpm / 100) as u8;
                    if live.target() != Some(speed) {
                        let limits = live
                            .limits
                            .context("Refresh to read the fan limits for this mode.")?;
                        ensure!(
                            limits.allows(speed),
                            "Choose a speed within the current fan limits."
                        );
                        next.set_rpm(speed);
                    }
                }
                _ => (),
            }
            if next == live
                && let Some(pair) = tune.levels
            {
                let current = live
                    .levels
                    .context("Refresh to read the CPU and GPU presets.")?;
                next.levels = Some(mode.next_levels(current, pair)?);
            }
        }
        if next == live {
            return Ok(None);
        }
        live.validate_change(next)?;
        Ok(Some(next))
    }

    pub fn at(&mut self, battery: bool) -> &mut Bank {
        if battery {
            &mut self.battery
        } else {
            &mut self.plugged
        }
    }
    pub fn bank(&self, battery: bool) -> &Bank {
        if battery {
            &self.battery
        } else {
            &self.plugged
        }
    }
    /// Keep both banks portable. Running the rule requires current
    /// hardware evidence even when it starts on the AC bank.
    pub fn validate_follow(&self, live: Setting) -> Result<()> {
        self.validate(live.pid)?;
        if self.battery.mode == 3
            && let Some(reason) = saver_warning(live.pid, Some(live))
        {
            bail!("{reason}");
        }
        Ok(())
    }
    pub fn new(pid: u16, live: Option<Setting>) -> Self {
        let mut plan = Self::default();
        if let Some(live) = live
            && live.pid == pid
            && let Ok(m) = mode(pid, live.code, live.battery)
            && !m.pad
        {
            let bank = plan.at(live.battery);
            bank.mode = m.code;
            let tuning = bank.settings.entry(m.code).or_default();
            if m.fixed
                && !live.battery
                && let Some(rpm) = live.target()
                && live.limits.is_some_and(|l| l.allows(rpm))
            {
                tuning.control = Control::Fixed;
                tuning.fixed = Some(u16::from(rpm) * 100);
            }
            tuning.levels = live.levels.filter(|&pair| m.allows_levels(pair));
        }
        plan
    }
    pub fn validate(&self, pid: u16) -> Result<()> {
        for battery in [false, true] {
            let b = self.bank(battery);
            b.definition(pid, battery)?;
            ensure!(
                b.settings.len() <= modes(pid).len(),
                "Unexpected system mode count"
            );
            for (&code, tuning) in &b.settings {
                let m = definition(pid, battery, code)?;
                if tuning.control != Control::Auto
                    || tuning.fixed.is_some()
                    || tuning.curve.is_some()
                {
                    ensure!(
                        !battery && m.fixed,
                        "Fixed fan control is unavailable for this mode"
                    );
                }
                if let Some(n) = tuning.fixed {
                    ensure!(
                        (100..=25400).contains(&n) && n % 100 == 0,
                        "Invalid fan target"
                    );
                }
                if tuning.control == Control::Fixed {
                    ensure!(tuning.fixed.is_some(), "Missing fixed fan speed");
                }
                if let Some(levels) = tuning.levels {
                    ensure!(m.allows_levels(levels), "Invalid CPU or GPU preset");
                }
                if let Some(c) = &tuning.curve {
                    ensure!(factory(pid, code).is_some(), "Unsupported fan curve");
                    c.validate()?;
                }
                if tuning.control == Control::Curve {
                    ensure!(tuning.curve.is_some(), "No curve selected");
                }
            }
        }
        Ok(())
    }
}
fn definition(pid: u16, battery: bool, code: u8) -> Result<&'static Mode> {
    modes(pid)
        .iter()
        .find(|m| m.code == code && m.shown(battery) && !m.pad)
        .context("Unavailable laptop power preset")
}
impl Bank {
    pub fn definition(&self, pid: u16, battery: bool) -> Result<&'static Mode> {
        definition(pid, battery, self.mode)
    }
    pub fn tuning(&self) -> Tuning {
        self.settings.get(&self.mode).cloned().unwrap_or_default()
    }
}
pub fn axis(gpu: bool) -> std::ops::RangeInclusive<u8> {
    if gpu { 30..=90 } else { 40..=100 }
}
impl Curve {
    pub fn validate(&self) -> Result<()> {
        for (gpu, points) in [(false, &self.cpu), (true, &self.gpu)] {
            ensure!(
                (2..=20).contains(&points.len()),
                "A curve needs 2 to 20 points"
            );
            ensure!(
                points.iter().all(|v| axis(gpu).contains(&v.c)
                    && (100..=25400).contains(&v.cpu)
                    && (100..=25400).contains(&v.gpu)),
                "Invalid point"
            );
            ensure!(
                points
                    .windows(2)
                    .all(|x| x[0].c < x[1].c && x[0].cpu <= x[1].cpu && x[0].gpu <= x[1].gpu),
                "The curve must rise with temperature"
            );
        }
        Ok(())
    }
    // Temperature in tenths of a degree C. Extend to the minimum on the
    // left and hold the last point on the right, as in the device editor.
    pub fn sample(points: &[Point], gpu: bool, temp: u16, base: u16) -> [u16; 2] {
        let mut prev = Point {
            c: *axis(gpu).start(),
            cpu: base,
            gpu: base,
        };
        for &point in points {
            let t = u16::from(point.c) * 10;
            if temp < t {
                let start = u16::from(prev.c) * 10;
                let blend = |a: u16, b: u16| {
                    let n = u32::from(temp.saturating_sub(start));
                    let range = u32::from(t - start).max(1);
                    ((u32::from(a) * (range - n) + u32::from(b) * n + range / 2) / range) as u16
                };
                return [blend(prev.cpu, point.cpu), blend(prev.gpu, point.gpu)];
            }
            prev = point;
        }
        [prev.cpu, prev.gpu]
    }
    pub fn targets(&self, temps: Temperatures, bounds: Limits) -> Result<[u8; 2]> {
        self.validate()?;
        ensure!(bounds.valid(), "Invalid fan limits");
        let min = u16::from(bounds.min) * 100;
        let mut targets = [0; 2];
        for (enabled, gpu, points, value) in [
            (self.source.cpu(), false, &self.cpu, temps.cpu),
            (self.source.gpu(), true, &self.gpu, temps.gpu),
        ] {
            if !enabled {
                continue;
            }
            let c = value.context(if gpu {
                "GPU temperature unavailable"
            } else {
                "CPU package temperature unavailable"
            })?;
            ensure!((10..=1250).contains(&c), "Out-of-range temperature");
            // At the high end of the sensor axis return cooling to the EC.
            ensure!(
                c < u16::from(*axis(gpu).end()) * 10,
                "Temperature is at the graph limit"
            );
            let rpm = Self::sample(points, gpu, c, min);
            // Both curves describe *pairs*. Compare the CPU target
            // before rounding and keep both targets from the same
            // curve. The reference controller gives ties to CPU.
            if rpm[0] > targets[0] {
                targets = rpm;
            }
        }
        Ok(targets.map(|v| ((v / 100) as u8).clamp(bounds.min, bounds.max)))
    }
}
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct Temperatures {
    pub cpu: Option<u16>,
    pub gpu: Option<u16>,
}

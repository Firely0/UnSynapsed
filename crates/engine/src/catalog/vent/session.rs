//! A curve owns only the handles and ports explicitly approved at start.
//! Fixed device presets do not require an idle writer. A manual PWM duty
//! and local curves are leases, restored on stop, error or application exit.
use super::hardware::{Driver, chassis};
use super::*;
use crate::catalog::system::cooling::{profile::Sensor, sensors::Reader};
use std::time::{Duration, Instant};

pub struct Request {
    pub pid: u16,
    pub profile: String,
    pub start: Option<(Plans, BTreeMap<u8, Reading>)>,
}
impl Request {
    pub fn temporary(pid: u16, s: &Plans) -> bool {
        s.channels
            .values()
            .any(|p| p.mode == Mode::Curve || pid == PWM && p.mode == Mode::Fixed)
    }
    pub fn confirmation(&self) -> String {
        let Some((s, expected)) = &self.start else {
            return "Stop the fan session and restore the previous settings?".into();
        };
        let mut lines = vec![format!("Change fan settings for {}?", self.profile)];
        for (&port, p) in &s.channels {
            let what = match p.mode {
                Mode::Fixed if self.pid == PWM => format!("{}% duty", p.levels[0]),
                Mode::Fixed => p.fixed_speed().map_or_else(
                    || "Missing fixed fan speed".into(),
                    |speed| format!("{speed} RPM"),
                ),
                Mode::Auto if self.pid == CORE => "Automatic chassis control".into(),
                Mode::Auto => p.preset(self.pid).into(),
                Mode::Curve => format!("{} temperature curve", p.source.name()),
                Mode::Off => "Turn off the cooling pad fan".into(),
            };
            lines.push(format!("{} · {what}", name(self.pid, port)));
        }
        if Self::temporary(self.pid, s) {
            lines.push("Keep UnSynapsed running. Stopping restores the previous settings on channels still under its control.".into());
        }
        if expected
            .values()
            .any(|v| matches!(v, Reading::PadUnknown(_) | Reading::PadTargets { .. }))
        {
            lines.push("The pad did not report its previous fan setting. It cannot be restored if this change fails.".into());
        }
        if self.pid == PWM && s.channels.values().any(|p| p.mode != Mode::Auto) {
            lines.push(
                "Check that each fan spins at the selected duty and provides enough airflow."
                    .into(),
            );
        }
        lines.join("\n")
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub profile: String,
    pub active: Plans,
    pub reported: BTreeMap<u8, Reading>,
    pub temperature: Option<u16>,
}
pub type Active = BTreeMap<u16, Status>;

pub struct Rule {
    link: Link,
    drivers: Vec<Driver>,
    meter: Option<Reader>,
    source: Option<Source>,
    last: Instant,
    status: Status,
    release: bool,
}

impl Rule {
    pub fn status(&self) -> Status {
        self.status.clone()
    }
    pub fn begin(s: &mut Session, r: Request) -> Result<Option<Self>> {
        let pid = r.pid;
        let (plans, expected) = r.start.context("Choose a fan plan")?;
        ensure!(!r.profile.trim().is_empty(), "Choose a profile");
        plans.validate(pid)?;
        let (l, allowed) = s.0.as_mut().context("Read fan settings first")?;
        ensure!(
            l.pid == pid && plans.channels.len() == expected.len(),
            "Reopen the correct fan controller"
        );
        let mut drivers = Vec::new();
        let mut source = None;
        for (&port, p) in &plans.channels {
            let old = *expected.get(&port).context("Check the selected port")?;
            ensure!(
                allowed.contains(&(Control::Vent(port), Value::Vent(old))) && old.allows(p.mode),
                "Refresh the original fan settings first"
            );
            let mut d = Driver::new(port, old);
            d.check(l)?;
            drivers.push(d);
            if p.mode == Mode::Curve {
                ensure!(
                    source.is_none_or(|v| p.source == v),
                    "Select a common temperature source"
                );
                source = Some(p.source);
            }
        }
        let meter = match source {
            Some(Source::Cpu) => Some(Reader::new(Sensor::Cpu)?),
            Some(Source::Gpu) => Some(Reader::new(Sensor::Gpu)?),
            Some(Source::Both) => Some(Reader::new(Sensor::Both)?),
            _ => None,
        };
        let (link, _) = s.0.take().unwrap();
        let mut rule = Self {
            link,
            drivers,
            meter,
            source,
            last: Instant::now(),
            status: Status {
                profile: r.profile,
                active: plans,
                reported: BTreeMap::new(),
                temperature: None,
            },
            release: true,
        };
        if let Err(e) = rule.sample().and_then(|t| rule.update(t)) {
            if let Err(restore) = rule.restore() {
                bail!("{e:#}. {restore:#}")
            }
            return Err(e);
        }
        rule.release = Request::temporary(pid, &rule.status.active);
        Ok(rule.release.then_some(rule))
    }
    fn sample(&mut self) -> Result<Option<u16>> {
        let Some(source) = self.source else {
            return Ok(None);
        };
        if source == Source::Chassis {
            return chassis(&mut self.link).map(Some);
        }
        let t = self
            .meter
            .as_mut()
            .context("Missing temperature reader")?
            .read()?;
        let cpu = || t.cpu.context("CPU temperature unavailable");
        let gpu = || t.gpu.context("GPU temperature unavailable");
        let v = match source {
            Source::Cpu => cpu()?,
            Source::Gpu => gpu()?,
            Source::Both => cpu()?.max(gpu()?),
            Source::Chassis => unreachable!(),
        };
        ensure!((10..=1250).contains(&v), "Invalid temperature reading");
        Ok(Some(v))
    }
    fn update(&mut self, t: Option<u16>) -> Result<()> {
        for d in &mut self.drivers {
            let p = &self.status.active.channels[&d.port];
            let desire = if p.mode == Mode::Curve {
                Some(p.at(self.link.pid, t.context("Missing temperature")?))
            } else {
                None
            };
            let result = d.apply(&mut self.link, p, desire)?;
            self.status.reported.insert(d.port, result);
        }
        self.status.temperature = t;
        self.last = Instant::now();
        Ok(())
    }
    pub fn tick(&mut self) -> Result<()> {
        if self.last.elapsed() >= Duration::from_secs(1) {
            let current = self.sample()?;
            self.update(current)?;
        }
        Ok(())
    }
    fn restore(&mut self) -> Result<()> {
        if !self.release {
            return Ok(());
        }
        self.release = false;
        let mut failed = Vec::new();
        for d in self.drivers.iter_mut().rev() {
            if let Err(e) = d.restore(&mut self.link) {
                failed.push(format!("{} · {e:#}", name(self.link.pid, d.port)));
            }
        }
        ensure!(
            failed.is_empty(),
            "Check fan control. {}",
            failed.join("\n")
        );
        Ok(())
    }
    pub fn stop(mut self) -> Result<()> {
        self.restore()
    }
}
impl Drop for Rule {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

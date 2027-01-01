//! A fan curve is a deliberate, local session. Keep its original HID
//! handle until the automatic fans have been restored, even if the user
//! reads other controls or the UI's next inventory refresh fails.
use super::{
    profile::{Control as FanControl, Curve, Plan, Temperatures},
    recovery::{auto_warning, return_auto},
    sensors::Reader,
    *,
};
use crate::catalog::{Control, Session, Value, units::Unit};
use std::time::{Duration, Instant};

pub enum Policy {
    Follow(Plan),
    HyperBoost { blade: Unit, pad: Unit },
}
pub struct Request {
    pub pid: u16,
    pub profile: String,
    pub plan: Option<(Policy, Setting)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub plan: Plan,
    pub profile: String,
    pub setting: Setting,
    pub temps: Temperatures,
    pub readings: Option<[u16; 4]>,
    pub curve: bool,
    pub pad_rpm: Option<u16>,
}
pub type Active = BTreeMap<u16, Status>;
pub struct Rule {
    link: Link,
    power: Power,
    track: Option<(Curve, Reader)>,
    status: Status,
    last: Instant,
    monitor: bool,
    separate: bool,
    boost: Option<Box<hyperboost::Boost>>,
}

impl Rule {
    pub fn status(&self) -> Status {
        self.status.clone()
    }
    pub fn hyperboost(&self) -> bool {
        self.boost.is_some()
    }
    pub fn start(
        s: &mut Session,
        pid: u16,
        profile: String,
        policy: Policy,
        prev: Setting,
        attempted: &mut bool,
    ) -> Result<Self> {
        ensure!(
            pid == prev.pid && !profile.trim().is_empty(),
            "Select a system profile"
        );
        let plan = match &policy {
            Policy::Follow(plan) => {
                plan.validate_follow(prev)?;
                plan.clone()
            }
            Policy::HyperBoost { .. } => Plan::new(pid, Some(prev)),
        };
        let (link, allowed) = s.0.as_mut().context("Read performance controls first")?;
        ensure!(
            link.pid == pid
                && allowed.contains(&(Control::PerformanceMode, Value::PerformanceMode(prev))),
            "Refresh the requested system first"
        );
        ensure!(
            prev == read(link)?,
            "Cooling settings changed. Refresh the system."
        );
        // Checking the firmware, SKU and pad does not start a session.
        // Keep the editor link and distinguish a refused start from a
        // failed activation (which may already have changed either fan).
        let boost = match policy {
            Policy::Follow(_) => None,
            Policy::HyperBoost { blade, pad } => {
                Some(hyperboost::Boost::open(link, prev, blade, pad)?)
            }
        };
        let (link, _) = s.0.take().unwrap();
        let mut rule = Self::new(link, source, plan, profile, prev);
        *attempted = true;
        let startup = match boost {
            None => rule.select(),
            Some(mut boost) => {
                let result = boost.begin(&mut rule.link, source).map(|setting| {
                    rule.status.setting = setting;
                    rule.status.pad_rpm = Some(boost.target());
                    // Discovery and sensor startup precede the verified
                    // session. Time the first monitoring interval from here.
                    rule.last = Instant::now();
                });
                // Keep the link for rollback even on partial activation.
                rule.boost = Some(Box::new(boost));
                rule.monitor = true;
                result
            }
        };
        if let Err(err) = startup {
            if let Err(restore) = rule.release() {
                return Err(err.context(format!("{restore:#}")));
            }
            return Err(err);
        }
        Ok(rule)
    }
    pub(super) fn new(
        link: Link,
        power: Power,
        plan: Plan,
        profile: String,
        prev: Setting,
    ) -> Self {
        Self {
            link,
            power,
            track: None,
            status: Status {
                plan,
                profile,
                setting: prev,
                temps: Temperatures::default(),
                readings: None,
                curve: false,
                pad_rpm: None,
            },
            last: Instant::now(),
            monitor: false,
            separate: false,
            boost: None,
        }
    }
    fn read(&mut self) -> Result<Setting> {
        read_with(&mut self.link, self.power)
    }
    fn update(&mut self, edit: impl FnOnce(&mut Setting)) -> Result<()> {
        let old = self.status.setting;
        let mut next = old;
        edit(&mut next);
        if old != next {
            // Keep the exact verified result. A new read can fail after a
            // successful write or adopt another controller's newer target.
            let (setting, separate) = change_with(&mut self.link, self.power, old, next)?;
            if !old.fixed() && setting.fixed() {
                self.separate = separate;
            }
            self.status.setting = setting;
        }
        Ok(())
    }

    pub(super) fn select(&mut self) -> Result<()> {
        let current = self.status.setting;
        if let Some(reason) = current.fan_warning() {
            bail!("{reason}");
        }
        let pid = current.pid;
        self.status.plan.validate_follow(current)?;
        let bank = self.status.plan.bank(current.battery);
        let m = bank.definition(pid, current.battery)?;
        let code = m.code(current.battery);
        let tune = bank.tuning();
        let mut track = None;
        let mut temps = Temperatures::default();
        // Even an otherwise valid mode change is deferred if the selected
        // curve cannot start. No implicit downgrade to a fixed fan speed.
        if let Some(curve) = tune.curve
            && tune.control == FanControl::Curve
        {
            let mut reader = Reader::new(curve.source)?;
            temps = reader.read()?;
            curve.targets(temps, m.reference)?;
            track = Some((curve, reader));
        }
        self.update(|v| v.select(code))?;
        if let Some(pair) = tune.levels {
            for _ in 0..2 {
                let current = self
                    .status
                    .setting
                    .levels
                    .context("System did not return the current CPU and GPU levels")?;
                if current == pair {
                    break;
                }
                let next = m.next_levels(current, pair)?;
                self.update(|s| s.levels = Some(next))?;
                ensure!(
                    self.status.setting.levels == Some(next),
                    "The system adjusted the performance preset. Refresh to see the current levels."
                );
            }
        }
        self.status.temps = temps;
        self.track = track;
        self.status.curve = self.track.is_some();
        if self.track.is_some() {
            self.monitor = true;
            self.drive(temps)?;
        } else {
            let speed = if tune.control == FanControl::Fixed {
                let v = (tune.fixed.context("No fan speed")? / 100) as u8;
                ensure!(
                    self.status.setting.limits.is_some_and(|l| l.allows(v)),
                    "The configured fan speed is outside this system’s live range"
                );
                v
            } else {
                0
            };
            self.update(|s| s.set_rpm(speed))?;
            self.monitor = speed != 0;
        }
        self.last = Instant::now();
        Ok(())
    }
    fn drive(&mut self, temps: Temperatures) -> Result<()> {
        let curve = &self.track.as_ref().context("No active curve")?.0;
        let old = self.status.setting;
        let limits = old.limits.context("No verified fan range")?;
        let targets = curve.targets(temps, limits)?;
        self.set_targets(targets)?;
        self.status.temps = temps;
        Ok(())
    }

    fn set_targets(&mut self, targets: [u8; 2]) -> Result<()> {
        let old = self.status.setting;
        if let Some(reason) = old.fan_warning() {
            bail!("{reason}");
        }
        let ids = old.fans.map(|f| f.id);
        ensure!(
            !old.battery
                && old.adequate()
                && old.code != 7
                && ids.contains(&1)
                && ids.contains(&2)
                && ids[2] == 0,
            "The curve requires separate CPU and GPU fans on AC power"
        );
        let bounds = old.limits.context("No usable fan range")?;
        ensure!(
            targets.iter().all(|&rpm| bounds.allows(rpm)),
            "Invalid targets"
        );
        let mut desired = old;
        for fan in &mut desired.fans {
            if fan.id != 0 {
                fan.target = targets[(fan.id - 1) as usize];
            }
        }
        ensure!(
            self.read()? == old,
            "Fan settings changed outside UnSynapsed"
        );
        if desired == old {
            return Ok(());
        }
        let mut writes = FanWrites::default();
        if let Err(e) = apply_fans(&mut self.link, self.power, old, desired, &mut writes) {
            // A stopped curve cannot safely coast at either temperature's
            // target. Release the last confirmed and interrupted sample.
            if let Err(release) = self.release_owned(desired, writes) {
                return Err(e.context(format!("{release:#}")));
            }
            return Err(e.context("Check the fan controller"));
        }
        if !old.fixed() {
            self.separate = writes.separate;
        }
        self.status.setting = desired;
        Ok(())
    }
    fn release(&mut self) -> Result<()> {
        if let Some(boost) = self.boost.take() {
            self.monitor = false;
            return boost.release(&mut self.link, self.power);
        }
        self.release_owned(self.status.setting, FanWrites::default())
    }
    fn release_owned(&mut self, requested: Setting, mut writes: FanWrites) -> Result<()> {
        if !self.monitor {
            return Ok(());
        }
        self.monitor = false;
        self.track = None;
        let prior = self.status.setting;
        let l = &mut self.link;
        ensure!(
            read_ids(l)? == prior.fans.map(|x| x.id),
            "The fan list changed. Check cooling manually."
        );
        let separate = if prior.fixed() {
            self.separate
        } else {
            writes.separate
        };
        writes.observe_manual(l, requested);
        let failed = return_auto(l, requested, prior.code, separate, |l, i, fan| {
            let previous = prior.fans[i].target;
            if previous == 0 && !writes.mode[i] {
                return Ok(None);
            }
            let mut state = read_mode(l, fan.id)?;
            if previous == 0 && state == (prior.code, false) {
                settle(200);
                state = read_mode(l, fan.id)?;
            }
            if state != (prior.code, true) {
                return Ok(None);
            }
            if !writes.owns_target(l, i, previous, fan)? {
                return Ok(None);
            }
            let code = match (self.power)() {
                Ok(b) if b != prior.battery => definition_for_power(l.pid, b)?,
                _ => prior.code,
            };
            Ok(Some(code))
        });
        // On unplug the EC can move the whole pair to its battery preset
        // before we request Auto. A different preset still blocks a SET.
        // Accept the handoff only after verifying every selector together.
        if !failed.is_empty()
            && prior.fixed()
            && !separate
            && read_with(l, self.power).is_ok_and(|now| {
                now.battery != prior.battery
                    && !now.fixed()
                    && now.fans.map(|f| f.id) == prior.fans.map(|f| f.id)
            })
        {
            return Ok(());
        }
        ensure!(failed.is_empty(), auto_warning(&failed));
        Ok(())
    }
    pub fn stop(mut self) -> Result<()> {
        self.release()
    }
    pub fn tick(&mut self) -> Result<()> {
        if let Some(boost) = &mut self.boost {
            if !hyperboost::due(self.last.elapsed())? {
                return Ok(());
            }
            boost.step(&mut self.link, self.power, &mut self.status)?;
            self.last = Instant::now();
            return Ok(());
        }
        if self.last.elapsed() < Duration::from_secs(1) {
            return Ok(());
        }
        let battery = (self.power)()?;
        if battery != self.status.setting.battery {
            self.release()?;
            let next = self.read()?;
            // Release leaves external targets alone. Never reclaim them as
            // the baseline for the next bank, even on the same preset.
            ensure!(
                next.battery == battery
                    && next.fans.map(|f| f.id) == self.status.setting.fans.map(|f| f.id),
                CHANGED
            );
            ensure!(
                !next.fixed()
                    && (next.code == self.status.setting.code
                        || next.name() == "Balanced"
                        || next.name() == "Battery Saver"),
                "An external power preset is active"
            );
            self.status.setting = next;
            return self.select();
        }
        if let Some((_, r)) = self.track.as_mut() {
            ensure!(
                self.last.elapsed() < Duration::from_secs(5),
                "Temperature sampling was interrupted"
            );
            let temps = r.read()?;
            self.drive(temps)?;
        } else {
            ensure!(
                self.read()? == self.status.setting,
                "The controller changed performance settings"
            );
        }
        self.status.readings = current_rpm(&mut self.link).ok();
        self.last = Instant::now();
        Ok(())
    }
}
fn definition_for_power(pid: u16, battery: bool) -> Result<u8> {
    Ok(modes(pid)
        .iter()
        .find(|m| m.code == 0)
        .context("No balanced setting")?
        .code(battery))
}
impl Drop for Rule {
    fn drop(&mut self) {
        // Only act on our original handle and verified targets if the
        // worker exits unexpectedly. Normal shutdown reports errors.
        if self.monitor {
            let _ = self.release();
        }
    }
}

#[cfg(test)]
impl Rule {
    pub(super) fn simulate_curve(&mut self, targets: [u8; 2]) -> Result<()> {
        self.monitor = true;
        self.set_targets(targets)
    }
    pub(super) fn switch_supply(&mut self, power: Power) -> Result<()> {
        self.last = Instant::now() - Duration::from_secs(2);
        self.power = power;
        self.tick()
    }
}

impl Request {
    pub fn confirmation(&self) -> String {
        let plan = match &self.plan {
            None => return "Stop following power changes?".to_owned(),
            Some((Policy::Follow(plan), _)) => plan,
            Some((Policy::HyperBoost { .. }, _)) => return "Start HyperBoost on this Blade and the connected cooling pad? Keep the vents clear. The app targets 2400 RPM if either temperature is missing and keeps any higher target. Stopping restores the previous automatic mode if power permits. After an unexpected exit, check the laptop and pad settings.".into(),
        };
        let summary = |battery| {
            let bank = plan.bank(battery);
            let definition = bank.definition(self.pid, battery).ok();
            let mode = definition.map_or("Unavailable", |v| v.name);
            let tuning = bank.tuning();
            let speed = match tuning.control {
                FanControl::Auto => "Auto".to_owned(),
                FanControl::Fixed => format!("{} RPM", tuning.fixed.unwrap_or_default()),
                FanControl::Curve => format!(
                    "{} temperature curve",
                    tuning.curve.as_ref().map_or("Manual", |v| v.source.name())
                ),
            };
            let mut summary = format!("{mode} · {speed}");
            if let Some(pair) = tuning.levels {
                summary.push_str(" · ");
                summary.push_str(&describe_levels(definition, pair));
            }
            summary
        };
        format!(
            "Use “{}” on {} and follow power changes?\n\nPlugged In    {}\nOn Battery    {}\n\nThe current preset applies now. Manual curves use local sensors while UnSynapsed runs. Slower speeds can increase temperatures. Stopping returns managed fans to Auto. The performance mode may persist.",
            self.profile,
            crate::catalog::PRODUCTS[&self.pid].name,
            summary(false),
            summary(true)
        )
    }
}

//! A reviewed, temporary performance session for a Blade and one pad.
//! Never a saved performance preset, generic profile write or startup job.
//! Pin both handles and verify cooling *before* touching the performance
//! selector. On exit lower laptop power before returning control of the pad.
use super::{
    profile::{self, Temperatures},
    sensors::Reader,
    *,
};
use crate::catalog::{
    PRODUCTS,
    units::{self, Unit},
    vent::PAD,
};
use pad::Pad;
use policy::Policy;

mod pad;
mod policy;
#[cfg(test)]
mod tests;

pub(super) const MODE: u8 = 7;
pub fn supported(pid: u16) -> bool {
    policy::supported(pid)
        && modes(pid)
            .iter()
            .any(|m| m.pad && m.code == MODE && m.adapter)
}
/// Only these hosts can identify the discrete laptop GPU. Keep the
/// protocol table testable elsewhere without offering an unusable start.
pub fn host_supported(pid: u16) -> bool {
    cfg!(any(windows, target_os = "linux")) && supported(pid)
}

/// An ordinary pad shortcut must not take a pad from an active or
/// partially stopped session. Observe all fan selectors and the accessory
/// list. No performance change, registration, GPU probe or power override.
pub(in crate::catalog) fn shortcut_owner(blade: &mut Link, pad: &mut Link, tx: u8) -> Result<u8> {
    ensure!(
        supported(blade.pid) && pad.pid == PAD,
        "Unsupported cooling controller"
    );
    let ids = read_ids(blade)?;
    let first = read_mode(blade, ids[0])?;
    ensure!(
        first.0 != MODE
            && [false, true]
                .into_iter()
                .any(|battery| { mode(blade.pid, first.0, battery).is_ok_and(|m| !m.pad) }),
        "Stop HyperBoost before changing cooling pad settings."
    );
    for id in ids.into_iter().skip(1).filter(|id| *id != 0) {
        ensure!(
            read_mode(blade, id)? == first,
            "Fan modes differ. Refresh once power settles."
        );
    }
    let edition = Pad::edition(pad, tx)?;
    ensure!(
        !Pad::listed(blade, edition)?,
        "The cooling pad is already managed by another controller."
    );
    Ok(edition)
}

pub(super) fn due(elapsed: std::time::Duration) -> Result<bool> {
    ensure!(
        elapsed.as_secs() < 5,
        "Temperature sampling was interrupted"
    );
    Ok(elapsed.as_secs() >= 1)
}

const USB: &str = "Cooling pad USB connection";
const FIRMWARE: &str = "Firmware and laptop GPU";
const POWER: &str = "Cooling pad power and speed";
const LIST: &str = "Accessory list";
const TARGET: &str = "HyperBoost cooling target";
const REGISTER: &str = "Cooling pad registration";

/// Opening this list cannot claim a device. Checks run only by the
/// worker stay unverified until the session has actually started.
pub fn checks(
    pid: u16,
    live: Option<Setting>,
    controller: bool,
    pad: bool,
    running: bool,
) -> [(&'static str, Option<bool>); 10] {
    let verified = running.then_some(true);
    [
        (
            "Controller",
            if controller {
                live.map(|v| v.pid == pid && !v.hyperboost_mismatch)
            } else {
                Some(false)
            },
        ),
        (
            "Power",
            live.map(|v| !v.battery && v.adapter.is_some_and(enough_power)),
        ),
        (
            "Fan Control",
            live.map(|v| !v.fixed() && v.fan_warning().is_none()),
        ),
        (USB, Some(pad)),
        (FIRMWARE, verified),
        (POWER, verified),
        (LIST, verified),
        (TARGET, verified),
        (REGISTER, verified),
        (
            "Performance Mode",
            live.filter(|v| running || v.code == MODE)
                .map(|v| running && v.code == MODE),
        ),
    ]
}

fn after<T>(stage: &str, result: Result<T>) -> Result<T> {
    result.with_context(|| format!("Last verified HyperBoost step · {stage}"))
}

fn unchanged(blade: &mut Link, power: Power, previous: Setting) -> Result<()> {
    ensure!(
        previous == read_with(blade, power)?,
        "Cooling settings changed. Refresh the system."
    );
    Ok(())
}

pub(in crate::catalog) fn check_host_model(pid: u16) -> Result<()> {
    use super::super::panel;
    for label in panel::model_labels().chain(panel::system_sku()) {
        policy::check_model(pid, &label)?;
    }
    Ok(())
}

/// Explain the first controller-side reason a session cannot start.
/// The worker also checks both live USB devices, firmware, GPU and SKU.
pub fn blocker(pid: u16, previous: Setting) -> Option<&'static str> {
    if previous.pid != pid || !supported(pid) {
        Some("HyperBoost is unavailable for this Blade.")
    } else if previous.hyperboost_mismatch {
        Some(policy::MODEL_MISMATCH)
    } else if previous.code == MODE {
        Some("Check that the Blade has left HyperBoost.")
    } else if previous.battery || !previous.adapter.is_some_and(enough_power) || previous.fixed() {
        Some("HyperBoost needs AC power, the recommended adapter and automatic laptop fans.")
    } else {
        previous.fan_warning()
    }
}

pub(super) struct Boost {
    pad: Pad,
    policy: Policy,
    previous: Setting,
    writes: FanWrites,
    temperatures: Option<Reader>,
}

impl Boost {
    fn open_pad(
        pid: u16,
        computer: Unit,
        pad: Unit,
        attached: impl Fn(Unit, Unit) -> Result<bool>,
        open: impl FnOnce() -> Result<Link>,
    ) -> Result<Link> {
        ensure!(
            supported(pid)
                && computer.pid == pid
                && !computer.bluetooth
                && units::selected() == Some(computer)
                && pad.pid == PAD
                && !pad.bluetooth
                && attached(computer, pad)?,
            "Connect one Razer Laptop Cooling Pad directly by USB."
        );
        // The worker pins the Blade. Borrow only the reviewed pad's scope
        // while opening its handle, then recheck both arrivals before I/O.
        let device = units::Scope::Device(pad).run(open)?;
        ensure!(attached(computer, pad)?, "The cooling pad changed.");
        Ok(device)
    }

    pub(super) fn open(
        blade: &mut Link,
        previous: Setting,
        computer: Unit,
        pad: Unit,
    ) -> Result<Self> {
        ensure!(
            !crate::TEST_SUPPORT,
            "HyperBoost is unavailable for this Blade."
        );
        check_host_model(blade.pid)?;
        let device = after(
            "Controller",
            Self::open_pad(blade.pid, computer, pad, units::attached_pair, || {
                PRODUCTS[&PAD].open_controls()
            }),
        )?;
        let mut boost = Self::prepare(
            blade,
            previous,
            device,
            sensors::discrete_id(),
            super::super::panel::system_sku().as_deref(),
            source,
        )?;
        boost.temperatures = Reader::new(profile::Sensor::Both).ok();
        Ok(boost)
    }

    fn prepare(
        blade: &mut Link,
        previous: Setting,
        pad: Link,
        gpu: Option<u32>,
        sku: Option<&str>,
        power: Power,
    ) -> Result<Self> {
        ensure!(
            blade.io.paired_receiver().is_none(),
            "HyperBoost is unavailable for this Blade."
        );
        if let Some(reason) = blocker(blade.pid, previous) {
            bail!("{reason}");
        }
        let version = after(USB, blade.request(TX, 0, 0x87, 4, &[]))?;
        let policy = after(USB, Policy::new(blade.pid, &version, gpu, sku))?;
        let pad = after(FIRMWARE, Pad::inspect(pad))?;
        after(POWER, pad.available(blade))?;
        after(LIST, unchanged(blade, power, previous))?;
        Ok(Self {
            pad,
            policy,
            previous,
            writes: FanWrites::default(),
            temperatures: None,
        })
    }

    fn guard(&mut self, blade: &mut Link) -> Result<()> {
        self.pad.check()?;
        ensure!(
            self.pad.connected(blade)?,
            "The Blade did not confirm the cooling pad connection."
        );
        Ok(())
    }

    pub(super) fn begin(&mut self, blade: &mut Link, power: Power) -> Result<Setting> {
        let mut target = self.previous;
        target.select(MODE);
        after(LIST, ensure_power(blade, power, target))?;
        after(LIST, self.follow(Temperatures::default()))?;
        after(TARGET, unchanged(blade, power, self.previous))?;
        after(TARGET, self.pad.attach(blade))?;
        after(REGISTER, self.activate(blade, power, target))
    }

    fn activate(&mut self, blade: &mut Link, power: Power, target: Setting) -> Result<Setting> {
        let pad = &mut self.pad;
        apply_modes_checked(
            blade,
            power,
            self.previous,
            target,
            &mut self.writes,
            |blade| {
                pad.check()?;
                ensure!(
                    pad.connected(blade)?,
                    "The Blade did not confirm the cooling pad connection."
                );
                Ok(())
            },
        )?;
        self.guard(blade)?;
        let current = read_with(blade, power)?;
        ensure!(
            current.code == MODE
                && current.fans == target.fans
                && current.adapter == target.adapter
                && !current.battery
                && current.fan_warning().is_none(),
            "Controller did not retain the requested fan settings"
        );
        Ok(current)
    }

    fn follow(&mut self, temps: Temperatures) -> Result<()> {
        // Missing or hot sensors select the highest app policy step. Do
        // not lower a pad already above it until both sensors cool down.
        let mut rpm = self.policy.rpm(temps);
        if rpm == policy::MAX_RPM {
            rpm = rpm.max(self.pad.target());
        }
        self.pad.set(rpm)
    }
    pub(super) fn target(&self) -> u16 {
        self.pad.target()
    }

    pub(super) fn step(
        &mut self,
        blade: &mut Link,
        power: Power,
        status: &mut session::Status,
    ) -> Result<()> {
        self.guard(blade)?;
        ensure!(
            read_with(blade, power)? == status.setting,
            "The controller changed performance settings"
        );
        let temps = self
            .temperatures
            .as_mut()
            .and_then(|r| r.read().ok())
            .unwrap_or_default();
        ensure_power(blade, power, status.setting)?;
        self.follow(temps)?;
        status.temps = temps;
        status.pad_rpm = Some(self.target());
        Ok(())
    }

    fn exit_mode(&self, blade: &mut Link, power: Power) -> Result<()> {
        if !self.writes.mode.contains(&true) {
            return Ok(());
        }
        let ids = read_ids(blade)?;
        ensure!(ids == self.previous.fans.map(|f| f.id), "Fan list changed");
        let battery = power()?;
        let mut target = self.previous;
        if battery
            || !adapter_rating(blade, false)
                .ok()
                .flatten()
                .is_some_and(enough_power)
        {
            target.battery = battery;
            target.select(mode(blade.pid, 0, false)?.code(battery));
        }
        // A pair may latch only after the second fan command. If entry
        // was interrupted, only complete settings that we recognize.
        let mut restore = Vec::new();
        let mut other_preset = false;
        for (id, touched) in ids
            .into_iter()
            .zip(self.writes.mode)
            .filter(|(id, _)| *id != 0)
        {
            let state = read_mode(blade, id)?;
            if state.0 == MODE {
                // A mirrored change is indistinguishable from an outside
                // selection on a fan whose SET was refused or never sent.
                ensure!(touched && !state.1, "Fan mode changed externally");
                restore.push(id);
            } else if state != (target.code, false) {
                other_preset = true;
            }
        }
        for &id in &restore {
            ensure_power(blade, power, target)?;
            if !self.writes.separate {
                // Switching one selector can change both. Preserve a new
                // preset even if it arrived during the adapter check.
                ensure!(!other_preset, "Fan mode changed externally");
                for peer in ids.into_iter().filter(|&p| p != 0 && p != id) {
                    let now = read_mode(blade, peer)?;
                    ensure!(
                        now == (target.code, false)
                            || (now == (MODE, false) && restore.contains(&peer)),
                        "Fan mode changed externally"
                    );
                }
            }
            match read_mode(blade, id)? {
                (MODE, false) => {
                    // A lost acknowledgement may still have lowered power.
                    // A paired EC can wait for both selectors before latching.
                    let mut sent = false;
                    if let Err(error) = send_mode(blade, id, (target.code, false), &mut sent) {
                        // A refused selector cannot be retried through a mirror.
                        // Other independent fans should still leave boost.
                        if !sent && !self.writes.separate {
                            return Err(error);
                        }
                        settle(200);
                        ensure!(
                            matches!(read_mode(blade,id)?, (code, false)
                            if code == target.code || code == MODE),
                            "Check that the Blade has left HyperBoost."
                        );
                    }
                }
                (now, false) if now == target.code => (),
                _ => bail!("Fan mode changed externally"),
            }
        }
        settle(200);
        for id in ids.into_iter().filter(|id| *id != 0) {
            ensure!(
                read_mode(blade, id)?.0 != MODE,
                "Check that the Blade has left HyperBoost."
            );
        }
        Ok(())
    }

    pub(super) fn release(mut self, blade: &mut Link, power: Power) -> Result<()> {
        let mode = self.exit_mode(blade, power);
        let detached = self.pad.detach(blade);
        // Interrupted entry can leave the pad at a new target without
        // sending a single Blade SET. Another controller could have changed
        // one or both selectors in the meantime. Recheck the pair after
        // detaching before we can reduce cooling, even on that path.
        if (mode.is_err() || self.pad.needs_restore())
            && !read_with(blade, power).is_ok_and(|s| {
                s.code != MODE && s.fans.map(|f| f.id) == self.previous.fans.map(|f| f.id)
            })
        {
            // Do not take ownership back from an external fan control,
            // or repeat a SET of uncertain outcome.
            if self.pad.can_raise() {
                let _ = self.pad.set(policy::MAX_RPM);
            }
            bail!("Check that the Blade has left HyperBoost.");
        }
        if self.pad.needs_restore() {
            // A refused attach can coincide with a different owner
            // registering this same pad. Leave its cooling target alone.
            self.pad.available(blade)?;
        }
        let pad = self.pad.restore();
        detached?;
        pad?;
        mode
    }
}

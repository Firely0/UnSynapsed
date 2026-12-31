//! A headset rule owns one verified effect on one attachment. Save its
//! exact starting state before arming, never a stored brightness level.
//! A change, a lost receipt, or an ambiguous child ends ownership.
use super::*;
use crate::catalog::{kraken as legacy, nxp};

pub fn headset_effect(pid: u16) -> bool {
    matches!(pid, 0x0527 | 0x0560) || nxp::known(pid)
}

pub(super) struct Headset {
    unit: Unit,
    pub(super) settings: Settings,
    controller: Controller,
}

enum Controller {
    Registers(legacy::Dimmer),
    Child(nxp::Dimmer),
}

fn current(unit: Unit) -> Result<()> {
    let pid = unit.pid;
    ensure!(
        headset_effect(pid) && !unit.bluetooth && same_arrival(pid, Some(unit)),
        "The headset changed"
    );
    if nxp::known(pid) {
        // A cable and receiver can refer to the same child.
        let other = if pid == 0x052c { 0x052d } else { 0x052c };
        ensure!(
            super::super::lighting_arrival(other).is_none_or(|u| u.pid != other),
            "The headset changed"
        );
    }
    require_device_management(pid)
}

fn scoped<T>(unit: Unit, action: impl FnOnce() -> Result<T>) -> Result<T> {
    current(unit)?;
    Scope::Device(unit).run(|| with_device_target(unit.pid, action))
}

impl Headset {
    fn start(unit: Unit, settings: Settings) -> Result<Self> {
        let controller = scoped(unit, || {
            Ok(if nxp::known(unit.pid) {
                Controller::Child(nxp::Dimmer::start(unit)?)
            } else {
                Controller::Registers(legacy::Dimmer::start(unit)?)
            })
        })?;
        Ok(Self {
            unit,
            settings,
            controller,
        })
    }

    fn apply(&mut self, dark: bool) -> Result<()> {
        scoped(self.unit, || match &mut self.controller {
            Controller::Registers(r) => r.apply(dark),
            Controller::Child(r) => r.apply(dark),
        })
    }
    fn stop(&mut self) -> Result<()> {
        scoped(self.unit, || match &mut self.controller {
            Controller::Registers(r) => r.stop(),
            Controller::Child(r) => r.apply(false),
        })
    }

    pub(super) fn attached(&self, ids: &[u16]) -> bool {
        ids.contains(&self.unit.pid)
            && same_arrival(self.unit.pid, Some(self.unit))
            && (!nxp::known(self.unit.pid)
                || ids
                    .iter()
                    .copied()
                    .filter(|p| nxp::known(*p))
                    .eq([self.unit.pid]))
    }

    pub(super) fn overlay(&self, editor: &mut Session, rows: &mut Readings) {
        if current(self.unit).is_err() {
            return;
        }
        match &self.controller {
            Controller::Registers(r) => r.overlay(editor, rows),
            Controller::Child(r) => r.overlay(editor, rows),
        }
    }
}

impl Rules {
    /// Kraken replies have no request identifier. Do not hold a second
    /// handle while a rule owns the mode register.
    pub fn prepare_headset(pid: u16, editor: &mut Session) {
        if matches!(pid, 0x0527 | 0x0560) {
            legacy::Dimmer::detach(pid, editor);
        }
    }

    pub fn settle_headset(&mut self, pid: u16) -> Result<()> {
        if let Some(h) = self.headsets.get_mut(&pid)
            && let Controller::Registers(dimmer) = &mut h.controller
        {
            current(h.unit)?;
            dimmer.settle()?;
        }
        Ok(())
    }

    pub(super) fn change_headset(&mut self, r: Request, signal: Activity) -> Result<()> {
        let pid = r.pid;
        let unit = super::super::lighting_arrival(pid)
            .filter(|u| u.pid == pid && r.scene.is_none())
            .context("The headset changed")?;
        current(unit)?;
        ensure!(
            self.headsets.get(&pid).is_none_or(|h| h.unit == unit),
            "The headset changed"
        );
        let Some(settings) = r.target else {
            ensure!(
                self.headsets.contains_key(&pid),
                "The active lighting rule changed"
            );
            return self.stop_headsets(Some(pid));
        };
        let dark = transient_options(pid, &settings, signal)?.percent(signal, false) == 0;
        let mut rule = match self.headsets.remove(&pid) {
            Some(mut rule) => {
                rule.settings = settings;
                rule
            }
            None => Headset::start(unit, settings)?,
        };
        rule.apply(dark)?;
        self.headsets.insert(pid, rule);
        Ok(())
    }

    pub(super) fn stop_headsets(&mut self, pid: Option<u16>) -> Result<()> {
        let mut error = None;
        for (_, mut rule) in self
            .headsets
            .extract_if(.., |&id, _| pid.is_none_or(|p| p == id))
        {
            if let Err(e) = rule.stop() {
                error = Some(e);
            }
        }
        error.map_or(Ok(()), Err)
    }

    pub(super) fn advance_headsets(&mut self, signal: Activity, event: Update) -> Result<()> {
        if event != Update::Desktop {
            return Ok(());
        }
        let mut error = None;
        self.headsets.retain(|_, rule| {
            let opts = rule.settings.options;
            if let Err(e) = opts.check(signal) {
                error = Some(rule.stop().err().unwrap_or(e));
                return false;
            }
            if let Err(e) = rule.apply(opts.percent(signal, false) == 0) {
                // A failed write may already have taken effect. The backend
                // checks readback once. Do not send another blind restore.
                error = Some(e);
                return false;
            }
            true
        });
        error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
pub(in crate::catalog) fn exercise_headset_rule(
    unit: Unit,
    mut check: impl FnMut(&Rules, bool) -> Result<()>,
) -> Result<()> {
    let pid = unit.pid;
    let mut rules = Rules::default();
    let mut bank = Bank::default();
    let opts = Options {
        minutes: idle_range(pid).map(|(n, _)| n),
        display: true,
        ..Default::default()
    };
    let settings = Settings {
        profile: "USB".into(),
        slot: None,
        options: opts,
    };
    let mut r = Request {
        pid,
        scene: None,
        target: Some(settings),
    };
    let signal = |off, idle| Activity {
        display_off: Some(off),
        idle: Some(Duration::from_secs(idle)),
        pointer: None,
    };
    assert!(
        rules
            .change_headset(r.clone(), Activity::default())
            .is_err()
    );
    rules.change_headset(r.clone(), signal(false, 0))?;
    assert_eq!(rules.status()[&pid].options, opts);
    check(&rules, false)?;
    let now = Instant::now();
    let limit = 60 * u64::from(opts.minutes.unwrap_or(1));
    for (off, idle, dark) in [
        (true, 0, true),
        (true, 1, true),
        (false, limit - 1, false),
        (false, limit, opts.minutes.is_some()),
        (true, 0, true),
    ] {
        rules.advance(&mut bank, signal(off, idle), now, Update::Desktop)?;
        rules.settle_headset(pid)?;
        check(&rules, dark)?;
    }
    assert!(
        rules
            .advance(&mut bank, Activity::default(), now, Update::Desktop)
            .is_err()
    );
    assert!(!rules.has_session(pid));
    check(&rules, false)?;
    rules.change_headset(r.clone(), signal(true, 0))?;
    rules.settle_headset(pid)?;
    check(&rules, true)?;
    r.target = None;
    rules.change_headset(r, Activity::default())?;
    assert!(!rules.has_session(pid));
    check(&rules, false)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_headset_effects_never_authorize_levels_sleep_or_pairing() {
        let ids = PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| headset_effect(pid))
            .collect::<BTreeSet<_>>();
        assert_eq!(ids, [0x0527, 0x052c, 0x052d, 0x0560].into());
        for pid in ids {
            assert!(display_rule_defined(pid));
            assert!(!candidate(pid) && !idle_fallback(pid) && !power_rule(pid));
            assert_eq!(idle_range(pid).is_some(), pid != 0x0527);
        }
    }

    #[test]
    fn an_ambiguous_headset_or_replug_blocks_every_access() {
        let first = Unit::new(0x052c, b"receiver", 1);
        let second = Unit::new(0x052d, b"headset", 2);
        super::super::super::with_device_lighting(Default::default(), || {
            super::super::super::device_lighting_routes(
                [(first.pid, first), (second.pid, second)].into(),
            );
            for unit in [first, second] {
                assert!(
                    scoped(unit, || -> Result<()> {
                        panic!("opened ambiguous headset")
                    })
                    .is_err()
                );
            }
            super::super::super::device_lighting_routes(
                [(first.pid, Unit::new(first.pid, b"receiver", 3))].into(),
            );
            assert!(scoped(first, || -> Result<()> { panic!("opened replacement") }).is_err());
        })
    }
}

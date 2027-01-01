//! One local, user-registered shortcut for a Blade and its powered pad.
//! The paired and verified state never enters settings or a profile. A
//! fixed target may advance only if this exact session set it.
use super::{
    hardware::{Driver, pad_setting},
    *,
};
use crate::catalog::{
    PRODUCTS,
    system::cooling::hyperboost,
    units::{self, Scope, Unit},
};

const CHANGED: &str = "The cooling pad changed.";
const PRESET: &str = "Select Quiet, Balanced or Performance on the pad and check again.";
const CONFLICT: &str = "The cooling pad is already managed by another controller.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub blade: Unit,
    pub pad: Unit,
    pub levels: [u16; 3],
}

impl Pair {
    pub fn valid(self) -> bool {
        hyperboost::supported(self.blade.pid)
            && self.pad.pid == PAD
            && [self.blade, self.pad]
                .into_iter()
                .all(|u| !u.bluetooth && u != u.persistent())
            && self.program().validate(PAD).is_ok()
    }

    pub fn matches(
        self,
        ids: &[u16],
        others: &[Unit],
        direct: impl Fn(u16) -> Option<Unit>,
    ) -> bool {
        self.valid()
            && ids
                .iter()
                .copied()
                .filter(|&pid| hyperboost::supported(pid))
                .eq([self.blade.pid])
            && ids.iter().copied().filter(|&pid| pid == PAD).eq([PAD])
            && !others.iter().any(|&u| {
                (u.pid == PAD || hyperboost::supported(u.pid)) && u != self.blade && u != self.pad
            })
            && [self.blade, self.pad]
                .into_iter()
                .all(|u| direct(u.pid) == Some(u))
    }

    fn program(self) -> Program {
        Program {
            levels: self.levels,
            ..Program::default_for(PAD)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pair: Pair,
    tx: u8,
    edition: u8,
    setting: Reading,
}

impl Ready {
    pub fn pair(self) -> Pair {
        self.pair
    }

    pub fn setting(self) -> Reading {
        self.setting
    }

    // Keep an open editor in step with the same verified readout. No
    // session or new control is acquired here. A later edit still performs
    // the normal comparison on its own pinned handle.
    pub fn update(self, editor: &mut Session) {
        if let Some((link, allowed)) = &mut editor.0
            && link.pid == PAD
            && let Some((_, value @ Value::Vent(_))) =
                allowed.iter_mut().find(|(c, _)| *c == Control::Vent(1))
        {
            *value = Value::Vent(self.setting);
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(pair: Pair) -> Self {
        Self {
            pair,
            tx: 2,
            edition: 0,
            setting: Reading::Pad {
                software: false,
                mode: 4,
                step: 0,
            },
        }
    }

    // Pad task 6259 (0F43) steps Low / Medium / High / Quiet /
    // Balanced / Performance. Reuse the profile's fixed RPM values.
    fn advance(self) -> Result<Program> {
        let Reading::Pad {
            mode: current @ 0..=5,
            ..
        } = self.setting
        else {
            bail!(PRESET)
        };
        let mut plan = self.pair.program();
        match (current + 1) % 6 {
            level @ 0..=2 => plan.fixed = level,
            preset => {
                plan.mode = Mode::Auto;
                plan.index = preset - 3;
            }
        }
        Ok(plan)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Check(Pair),
    Refresh(Ready),
    Next(Ready),
}

impl Request {
    pub fn pair(self) -> Pair {
        match self {
            Self::Check(pair) => pair,
            Self::Refresh(ready) | Self::Next(ready) => ready.pair,
        }
    }

    pub fn execute(self, awake: impl Fn() -> bool) -> Result<Ready> {
        ensure!(
            !crate::TEST_SUPPORT,
            "Connect one Razer Laptop Cooling Pad directly by USB."
        );
        hyperboost::check_host_model(self.pair().blade.pid)?;
        self.run(
            units::attached_pair,
            |u| PRODUCTS[&u.pid].open_controls(),
            awake,
        )
    }

    // A dual readout cannot say which setpoint owns the motor. A shortcut
    // has no interactive review of unknown settings, so require both reads
    // to agree, even on firmware where the editor can show two targets.
    fn observe(pad: &mut Link, tx: u8) -> Result<Reading> {
        let first = pad_setting(pad, tx, 0)?;
        ensure!(
            first == pad_setting(pad, tx, 1)? && first == pad_setting(pad, tx, 0)?,
            CONFLICT
        );
        Ok(first)
    }

    pub(super) fn run(
        self,
        mut attached: impl FnMut(Unit, Unit) -> Result<bool>,
        mut open: impl FnMut(Unit) -> Result<Link>,
        awake: impl Fn() -> bool,
    ) -> Result<Ready> {
        let pair = self.pair();
        let mut current = || {
            ensure!(
                pair.valid() && awake() && attached(pair.blade, pair.pad)? && awake(),
                CHANGED
            );
            Ok::<_, anyhow::Error>(())
        };
        current()?;
        let mut bind = |u: Unit| {
            let link = Scope::Device(u).run(|| open(u))?;
            ensure!(
                link.pid == u.pid && link.io.paired_receiver().is_none(),
                CHANGED
            );
            Ok::<_, anyhow::Error>(link)
        };
        let mut blade = bind(pair.blade)?;
        let mut pad = bind(pair.pad)?;
        current()?;
        let expected = match self {
            Self::Check(_) => None,
            Self::Refresh(v) | Self::Next(v) => Some(v),
        };
        let tx = pad_power(&mut pad, expected.map(|v| v.tx))?;
        let edition = hyperboost::shortcut_owner(&mut blade, &mut pad, tx)?;
        let setting = Self::observe(&mut pad, tx)?;
        let proof = Ready {
            pair,
            tx,
            edition,
            setting,
        };
        match expected {
            Some(old) => ensure!(
                old == proof,
                "Cooling pad speed changed outside UnSynapsed."
            ),
            None => ensure!(
                matches!(
                    setting,
                    Reading::Pad {
                        software: false,
                        mode: 3..=5,
                        ..
                    }
                ),
                PRESET
            ),
        }
        current()?;
        pad_power(&mut pad, Some(tx))?;
        if !matches!(self, Self::Next(_)) {
            return Ok(proof);
        }
        // Both ownership and the target can change during USB enumeration.
        // Keep both handles pinned and recheck them after the last scan.
        current()?;
        ensure!(
            hyperboost::shortcut_owner(&mut blade, &mut pad, tx)? == edition,
            CHANGED
        );
        ensure!(Self::observe(&mut pad, tx)? == setting, CONFLICT);
        let result = Driver::advance(&mut pad, tx, setting, proof.advance()?, &awake);
        // Never replay or compensate a lost SET. Without a confirmed
        // single owner there is no approval for another shortcut.
        current()?;
        pad_power(&mut pad, Some(tx))?;
        let observed = Self::observe(&mut pad, tx)?;
        ensure!(result? == observed, CONFLICT);
        Ok(Ready {
            setting: observed,
            ..proof
        })
    }
}

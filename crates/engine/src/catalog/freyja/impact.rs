//! Opt-in response to short onsets from the selected playback meter.
//! One arrival, one zone and exactly the intensities approved by the
//! listener. No signal queue, auto-start, waveform input or gain changes.
use super::{
    Action, Owner, PRODUCTS, Playback, Player, Purpose, Request, SAMPLE, Value, Zone, accessory,
    supported,
};
use crate::{
    catalog::units::{self, Scope, Unit},
    chroma::haptics::MAX_GAIN,
    meter::{ImpactSource, Session},
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, sync::Arc, time::Instant};

#[cfg(test)]
mod tests;

const DISCONNECTED: &str = "Haptic device disconnected.";
const CHANGED: &str = "Haptic intensity changed. Read the levels again.";
const CANCELLED: &str = "Haptic request cancelled.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImpactTarget {
    pub unit: Unit,
    pub zone: Zone,
    pub level: u8,
    pub region: u8,
}
impl ImpactTarget {
    pub fn eligible(self) -> bool {
        supported(self.unit.pid)
            && !self.unit.bluetooth
            && self.unit != self.unit.persistent()
            && (1..=MAX_GAIN).contains(&self.level)
            && (1..=50).contains(&self.region)
    }
}

impl Playback {
    pub fn impact_request(&mut self, meter: &Session, target: ImpactTarget) -> Result<Request> {
        ensure!(self.ready(), "Wait a moment before testing again.");
        ensure!(target.eligible(), "Haptic intensity above limit");
        self.authorize(target.unit.pid, Purpose::Impact(target), |_| {
            Ok(Action::Impact(target, meter.impact_source()?))
        })
    }
}

pub(super) struct Impact {
    pub(super) owner: Arc<Owner>,
    pub(super) next: Instant,
    pub(super) target: ImpactTarget,
    source: ImpactSource,
    desktop: Desktop,
    consumed: Option<Instant>,
}

// The meter also observes desktop loss. Check the same login on the
// seat worker to cover a power transition during the USB reads.
enum Desktop {
    #[cfg(not(any(test, feature = "test-support")))]
    Live(crate::desktop::Session),
    #[cfg(any(test, feature = "test-support"))]
    Simulated(Arc<std::sync::atomic::AtomicBool>),
}

impl Desktop {
    fn open() -> Result<Self> {
        #[cfg(not(any(test, feature = "test-support")))]
        {
            crate::desktop::Session::open(crate::wake::Wake::default()).map(Self::Live)
        }
        #[cfg(any(test, feature = "test-support"))]
        {
            Ok(Self::Simulated(Arc::new(true.into())))
        }
    }

    fn check(&self) -> Result<()> {
        let active = match self {
            #[cfg(not(any(test, feature = "test-support")))]
            Self::Live(session) => session.ended().is_none(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Simulated(active) => active.load(std::sync::atomic::Ordering::Acquire),
        };
        ensure!(active, "Could not verify an unlocked desktop session.");
        Ok(())
    }
}

impl Impact {
    pub(super) fn start(
        target: ImpactTarget,
        source: ImpactSource,
        owner: Arc<Owner>,
    ) -> Result<Self> {
        ensure!(
            target.eligible() && units::accepts(target.unit.pid, || Some(target.unit)),
            DISCONNECTED
        );
        source.start()?;
        let desktop = Desktop::open()?;
        source.start()?;
        ensure!(owner.valid(), CANCELLED);
        Ok(Self {
            owner,
            source,
            desktop,
            target,
            consumed: None,
            next: Instant::now(),
        })
    }

    fn fresh(&self, hit: Instant, now: Instant) -> Result<bool> {
        ensure!(self.owner.valid(), CANCELLED);
        Ok(self.source.latest(now)? == Some(hit))
    }
}

impl Player {
    pub(super) fn tick_impact(
        &mut self,
        usb: &[u16],
        arrivals: &BTreeMap<u16, Unit>,
        pairing: bool,
    ) -> Result<()> {
        self.impact_step(usb, arrivals, pairing, units::unique_usb, Instant::now)
    }

    fn impact_step(
        &mut self,
        usb: &[u16],
        arrivals: &BTreeMap<u16, Unit>,
        pairing: bool,
        identify: impl Fn(u16) -> Result<Unit>,
        clock: impl Fn() -> Instant,
    ) -> Result<()> {
        let Some(mut impact) = self.impact.take() else {
            return Ok(());
        };
        if !impact.owner.valid() {
            return Ok(());
        }
        let unit = impact.target.unit;
        ensure!(!pairing, "Receiver pairing started.");
        ensure!(
            usb.iter().filter(|&&pid| pid == unit.pid).count() == 1
                && arrivals.get(&unit.pid) == Some(&unit)
                && units::accepts(unit.pid, || Some(unit)),
            DISCONNECTED
        );
        if clock() >= impact.next {
            impact.desktop.check()?;
            let now = clock();
            impact.next = now + SAMPLE;
            if let Some(hit) = impact.source.latest(now)?
                && impact.consumed.is_none_or(|previous| hit > previous)
            {
                // Consume before checking the budget. No backlogs and no
                // retries, even for a stale, muted or unacknowledged pulse.
                impact.consumed = Some(hit);
                if self.reserve(now) {
                    Scope::Device(unit).run(|| self.send_impact(&impact, hit, identify, clock))?;
                }
            }
        }
        self.impact = Some(impact);
        Ok(())
    }

    fn send_impact(
        &mut self,
        impact: &Impact,
        hit: Instant,
        identify: impl Fn(u16) -> Result<Unit>,
        clock: impl Fn() -> Instant,
    ) -> Result<()> {
        let target = impact.target;
        let pid = target.unit.pid;
        ensure!(identify(pid)? == target.unit, DISCONNECTED);
        if !impact.fresh(hit, clock())? {
            return Ok(());
        }
        let mut link = PRODUCTS[&pid].open_controls()?;
        if !impact.fresh(hit, clock())? {
            return Ok(());
        }
        ensure!(
            accessory::read(&mut link)?
                == Value::Haptics {
                    enabled: true,
                    level: target.level
                },
            CHANGED
        );
        if !impact.fresh(hit, clock())? {
            return Ok(());
        }
        ensure!(target.zone.read(&mut link)? == target.region, CHANGED);
        ensure!(identify(pid)? == target.unit, DISCONNECTED);
        impact.desktop.check()?;
        let when = clock();
        if impact.fresh(hit, when)? {
            self.committed(when);
            link.freyja_pulse(target.zone)?;
        }
        Ok(())
    }
}

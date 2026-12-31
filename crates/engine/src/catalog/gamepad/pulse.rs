//! Opt-in, focused preview of bass attacks on the wired V3 Pro.
//! The OS must be able to limit both amplitude and duration. No persistent
//! vibration, motor gain changes or inference from the unused 0C/07 command.
use super::{Control, Field, Setting, Value, lighting::PID};
use crate::catalog::{
    Session,
    levels::surround::spectrum::Meter,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::open;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::open;

const CHANGED: &str = "Controller or active profile changed. Read controls again";
const UNAVAILABLE: &str =
    "Timed vibration with adjustable intensity is unavailable for this controller.";
const EXPIRED: &str = "Haptic request expired.";
const STALE: &str = "The playback device stopped sending audio.";
const WINDOW: Duration = Duration::from_secs(30);
const FOCUS: Duration = Duration::from_millis(450);
const POLL: Duration = Duration::from_millis(40);
const GAP: Duration = Duration::from_millis(650);
const FRESH: Duration = Duration::from_millis(200);
pub const LENGTH_MS: u16 = 65;
#[cfg(test)]
mod tests;
#[cfg(feature = "test-support")]
pub fn sample() -> [(Control, Value); 2] {
    let control = |field| {
        Control::Gamepad(Setting {
            field,
            peer: Some([2; 16]),
            slot: Some(1),
            alternate: None,
        })
    };
    [
        (control(Field::Polling), Value::Polling(1000)),
        (control(Field::Motors), Value::Motors([3; 4])),
    ]
}
pub const AVAILABLE: bool = cfg!(any(windows, target_os = "linux"));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Strength {
    #[default]
    Low,
    Medium,
    High,
}
impl Strength {
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];
    pub fn percent(self) -> u8 {
        match self {
            Self::Low => 5,
            Self::Medium => 10,
            Self::High => 15,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Source {
    unit: Unit,
    motors: Setting,
    levels: [u8; 4],
    polling: Setting,
    rate: u16,
}
impl Source {
    /// A wireless controller can share the product ID. Only a successful
    /// cable-only polling read can accompany the four live motor gains.
    pub fn from_readings(
        unit: Unit,
        rows: impl IntoIterator<Item = (Control, Value)>,
    ) -> Option<Self> {
        if unit.pid != PID || unit.bluetooth || unit == unit.persistent() {
            return None;
        }
        let mut motor = None;
        let mut poll = None;
        for (control, value) in rows {
            let Control::Gamepad(s) = control else {
                continue;
            };
            match (s.field, value) {
                (Field::Motors, Value::Motors(levels)) if motor.is_none() => {
                    motor = Some((s, levels))
                }
                (Field::Polling, Value::Polling(rate)) if poll.is_none() => poll = Some((s, rate)),
                (Field::Motors | Field::Polling, _) => return None,
                _ => {}
            }
        }
        let (motors, levels) = motor?;
        let (polling, rate) = poll?;
        (motors.peer.is_some()
            && motors.slot.is_some()
            && motors.peer == polling.peer
            && motors.slot == polling.slot
            && polling.rates_for(PID).contains(&rate)
            && levels.iter().all(|n| (1..=6).contains(n)))
        .then_some(Self {
            unit,
            motors,
            levels,
            polling,
            rate,
        })
    }
    fn verify(self, session: &mut Session, attached: &impl Fn() -> bool) -> Result<()> {
        ensure!(
            attached() && session.1.is_none() && session.2 == self.motors.slot,
            CHANGED
        );
        let (link, allowed) = session.0.as_mut().context(CHANGED)?;
        ensure!(
            link.pid == PID
                && Self::from_readings(self.unit, allowed.iter().copied()) == Some(self),
            CHANGED
        );
        // One bounded read batch. The polling guard requires a positive
        // cable probe. Verify the slot and peer on both sides of the four
        // motor GETs, without an extra profile inventory in the middle.
        let slot = self.motors.slot.context(CHANGED)?;
        ensure!(
            self.polling.check_route(link)? == slot
                && self.polling.read_at(link, slot)? == Value::Polling(self.rate)
                && self.motors.read_at(link, slot)? == Value::Motors(self.levels)
                && self.motors.check_route(link)? == slot
                && attached(),
            CHANGED
        );
        Ok(())
    }
    fn attached(self) -> bool {
        units::accepts(PID, || Some(self.unit))
            && units::Scope::Unfiltered.run(|| units::unique_usb(PID)).ok() == Some(self.unit)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    unit: Unit,
    generation: u64,
}
impl Tag {
    pub fn unit(self) -> Unit {
        self.unit
    }
}
struct Gate {
    start: Instant,
    heartbeat: Mutex<Instant>,
    cancelled: AtomicBool,
}
impl Gate {
    fn active(&self, now: Instant, renew: bool) -> bool {
        if self.cancelled.load(Ordering::Acquire) {
            return false;
        }
        let Ok(mut last) = self.heartbeat.lock() else {
            return false;
        };
        if now.saturating_duration_since(self.start) >= WINDOW
            || now.saturating_duration_since(*last) >= FOCUS
        {
            self.cancelled.store(true, Ordering::Release);
            return false;
        }
        if renew {
            *last = now;
        }
        !self.cancelled.load(Ordering::Acquire)
    }
    fn stop(&self) {
        self.cancelled.store(true, Ordering::Release)
    }
}

/// Sole UI permit. Losing focus, changing page or closing the app drops
/// it. A stalled interface also loses the permit and cannot renew it.
pub struct Lease {
    gate: Arc<Gate>,
    source: Source,
    tag: Tag,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.gate.stop();
    }
}
impl Lease {
    pub fn begin(source: Source, strength: Strength) -> (Self, Request) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let tag = Tag {
            unit: source.unit,
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
        };
        let now = Instant::now();
        let gate = Arc::new(Gate {
            start: now,
            heartbeat: Mutex::new(now),
            cancelled: AtomicBool::new(false),
        });
        (
            Self {
                gate: gate.clone(),
                tag,
                source,
            },
            Request {
                gate,
                source,
                strength,
                tag,
            },
        )
    }
    pub fn tag(&self) -> Tag {
        self.tag
    }
    pub fn source(&self) -> Source {
        self.source
    }
    pub fn keep_focused(&self) -> bool {
        self.gate.active(Instant::now(), true)
    }
    pub fn remaining(&self) -> Duration {
        WINDOW.saturating_sub(self.gate.start.elapsed())
    }
}

pub struct Request {
    gate: Arc<Gate>,
    source: Source,
    strength: Strength,
    tag: Tag,
}
impl Request {
    pub fn tag(&self) -> Tag {
        self.tag
    }
    pub fn unit(&self) -> Unit {
        self.tag.unit
    }
    pub fn valid(&self) -> bool {
        self.gate.active(Instant::now(), false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Listening,
    Stopped,
}

trait Driver {
    fn pulse(&mut self, allowed: &dyn Fn() -> bool) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
}
#[cfg(not(any(windows, target_os = "linux")))]
fn open(_: Unit, _: Strength) -> Result<Box<dyn Driver>> {
    anyhow::bail!(UNAVAILABLE)
}

type Sample = Box<dyn Fn() -> Result<Option<(Instant, u8)>>>;
struct Monitor {
    request: Request,
    output: Box<dyn Driver>,
    sample: Sample,
    next: Instant,
    checked: Instant,
    last_sample: Option<Instant>,
    peak: Option<u8>,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.request.gate.stop();
        let _ = self.output.stop();
    }
}

impl Monitor {
    fn attack(&mut self, now: Instant) -> Result<bool> {
        let Some((stamp, level)) = (self.sample)()? else {
            ensure!(
                now.saturating_duration_since(self.request.gate.start) < Duration::from_secs(4),
                STALE
            );
            return Ok(false);
        };
        ensure!(
            level <= 60 && now.saturating_duration_since(stamp) < FRESH,
            STALE
        );
        if self.last_sample.is_some_and(|last| last >= stamp) {
            return Ok(false);
        }
        self.last_sample = Some(stamp);
        // First sample sets the baseline. No pulse on sustained loud
        // playback or a frozen monitor, even when the cooldown expires.
        let attack = self
            .peak
            .is_some_and(|peak| level >= 30 && level >= peak.saturating_add(8));
        self.peak = Some(level.max(self.peak.unwrap_or_default().saturating_sub(3)));
        Ok(attack)
    }
}

#[derive(Default)]
pub struct Player {
    monitor: Option<Monitor>,
    last: Option<Instant>,
}
impl Player {
    pub fn tag(&self) -> Option<Tag> {
        self.monitor.as_ref().map(|m| m.request.tag)
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.monitor.as_ref().map(|m| m.next)
    }
    pub fn start(&mut self, request: Request, session: &mut Session) -> Result<Status> {
        ensure!(AVAILABLE && !crate::TEST_SUPPORT, UNAVAILABLE);
        ensure!(
            self.monitor.as_ref().is_none_or(|m| !m.request.valid()),
            "Another device operation is in progress. Try again after it finishes."
        );
        self.monitor = None;
        ensure!(
            request.valid() && request.gate.start.elapsed() < Duration::from_secs(2),
            EXPIRED
        );
        let source = request.source;
        source.verify(session, &|| source.attached())?;
        ensure!(request.valid(), EXPIRED);
        let output = open(request.unit(), request.strength)?;
        ensure!(request.valid() && source.attached(), EXPIRED);
        let lease = request.gate.clone();
        let meter = Meter::bounded(move || lease.active(Instant::now(), false))?;
        let sample = Box::new(move || {
            Ok(meter
                .sample()?
                .map(|(stamp, levels)| (stamp, levels.bars(60)[0])))
        });
        let checked = Instant::now();
        self.monitor = Some(Monitor {
            request,
            output,
            sample,
            next: checked + POLL,
            checked,
            peak: None,
            last_sample: None,
        });
        Ok(Status::Listening)
    }

    /// Stop has priority over every queued sample. The UI heartbeat is
    /// checked again after all potentially blocking USB and OS calls.
    pub fn tick(&mut self, session: &mut Session, current: bool) -> Result<Option<Status>> {
        let Some(m) = &self.monitor else {
            return Ok(None);
        };
        let source = m.request.source;
        self.step(session, current, &|| source.attached(), &Instant::now)
    }
    fn step(
        &mut self,
        session: &mut Session,
        current: bool,
        attached: &impl Fn() -> bool,
        clock: &impl Fn() -> Instant,
    ) -> Result<Option<Status>> {
        let Some(mut monitor) = self.monitor.take() else {
            return Ok(None);
        };
        let now = clock();
        if !current || !monitor.request.gate.active(now, false) {
            return Ok(Some(Status::Stopped));
        }
        if now >= monitor.next {
            monitor.next = now + POLL;
            let hit = monitor.attack(now)?
                && self
                    .last
                    .is_none_or(|last| now.saturating_duration_since(last) >= GAP);
            if hit || now.saturating_duration_since(monitor.checked) >= Duration::from_secs(1) {
                monitor.request.source.verify(session, attached)?;
                monitor.checked = clock();
            }
            if hit {
                if !monitor.request.gate.active(clock(), false) {
                    return Ok(Some(Status::Stopped));
                }
                // A fresh frame during a slow USB check cannot renew the
                // original attack. Enforce its age before each motor request.
                let attack = monitor.last_sample.context(STALE)?;
                let (stamp, _) = (monitor.sample)()?.context(STALE)?;
                ensure!(stamp >= attack, STALE);
                let live = || {
                    let t = clock();
                    monitor.request.gate.active(t, false)
                        && t.saturating_duration_since(attack) < FRESH
                };
                if live() {
                    let sent = monitor.output.pulse(&live);
                    self.last = Some(clock());
                    sent?;
                }
            }
        }
        self.monitor = Some(monitor);
        Ok(None)
    }
}

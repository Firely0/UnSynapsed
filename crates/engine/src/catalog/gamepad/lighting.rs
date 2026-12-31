//! The original Wolverine V3 Pro PC identity stores its LED effect in
//! the active controller profile. Static uses a palette index, not the
//! three-byte color of a mouse. Keep this out of live RGB scenes, bulk
//! profile changes and automatic replay.
use super::{Control, Field, Link, Setting, Value};
use crate::catalog::{
    Session,
    presets::Preset,
    scenes,
    units::{self, Unit},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

mod protocol;
pub(super) use protocol::allowed;
use protocol::{Effect, Level, Palette};

pub const PID: u16 = 0x0a4c;

#[cfg(feature = "test-support")]
pub fn sample(unit: Unit) -> (Control, Value, View) {
    let setting = Setting {
        field: Field::Motors,
        slot: Some(2),
        peer: Some([1; 16]),
        alternate: None,
    };
    let (effect, level) = protocol::sample();
    (
        Control::Gamepad(setting),
        Value::Motors([3; 4]),
        View {
            source: Source { unit, setting },
            effect: Some(effect),
            level: Some(level),
            observed: Instant::now(),
        },
    )
}
const STALE: &str = "Controller or active profile changed. Read controls again";
const READ: &str = "Read the controller lighting again.";
const UNCONFIRMED: &str =
    "Lighting change unconfirmed. Read the controller lighting before retrying.";
const FRESH: Duration = Duration::from_secs(90);

/// The same peer and active slot guard works on both the cable and the
/// receiver. A polling rate would incorrectly exclude the receiver.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Source {
    unit: Unit,
    setting: Setting,
}
impl Source {
    pub fn from_reading(unit: Unit, control: Control, value: Value) -> Option<Self> {
        let (Control::Gamepad(setting), Value::Motors(_)) = (control, value) else {
            return None;
        };
        (unit.pid == PID
            && !unit.bluetooth
            && unit != unit.persistent()
            && setting.field == Field::Motors
            && setting.slot.is_some()
            && setting.peer.is_some())
        .then_some(Self { unit, setting })
    }
    pub fn slot(self) -> u8 {
        self.setting
            .slot
            .expect("A controller reading has an active profile")
    }
    fn check(self, link: &mut Link) -> Result<()> {
        ensure!(
            link.pid == PID && self.setting.check_route(link)? == self.slot(),
            STALE
        );
        // The vendor initialization may change the PC LED behavior.
        // Require the supported value already in effect. Never set it.
        ensure!(
            link.request(0, 0, 0xd6, 1, &[])? == [0],
            "Controller lighting is unavailable in the current PC LED mode."
        );
        Ok(())
    }
    fn read(self, link: &mut Link) -> Result<View> {
        self.check(link)?;
        let effect = Effect::read(link, self.slot()).ok();
        let level = Level::read(link, self.slot()).ok();
        self.check(link)?;
        ensure!(effect.is_some() || level.is_some(), READ);
        Ok(View {
            source: self,
            level,
            effect,
            observed: Instant::now(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct View {
    source: Source,
    level: Option<Level>,
    effect: Option<Effect>,
    observed: Instant,
}
impl View {
    pub fn source(self) -> Source {
        self.source
    }
    pub fn fresh(self) -> bool {
        self.observed.elapsed() < FRESH
    }
    pub fn level(self) -> Option<u8> {
        self.level.map(Level::percent)
    }
    pub fn effect(self) -> Option<Value> {
        self.effect.map(Effect::value)
    }
    pub fn colors(&self) -> Option<&[[u8; 3]]> {
        self.effect.as_ref()?.palette.as_ref().map(Palette::colors)
    }
    pub fn brightness(self, percent: u8) -> Result<Option<Request>> {
        let before = self.level.context(READ)?;
        let after = before.changed(percent)?;
        if after == before {
            return Ok(None);
        }
        Ok(Some(Request::change(self, Change::Brightness(after))?))
    }
    /// A new color is appended. If the palette is full, a replacement
    /// requires the specific custom entry selected in the review.
    pub fn lighting(self, next: Value, replace: Option<usize>) -> Result<Option<Request>> {
        let before = self.effect.context(READ)?;
        let after = before.changed(next, replace)?;
        if after == before {
            return Ok(None);
        }
        Ok(Some(Request::change(self, Change::Effect(after))?))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Brightness(Level),
    Effect(Effect),
}
impl Change {
    fn matches(self, view: View) -> bool {
        match self {
            Self::Brightness(level) => view.level == Some(level),
            Self::Effect(effect) => view.effect.is_some_and(|actual| actual.confirms(effect)),
        }
    }
    fn send(self, link: &mut Link, slot: u8) -> Result<()> {
        match self {
            Self::Brightness(level) => level.send(link, slot),
            Self::Effect(effect) => effect.send(link, slot),
        }
    }
}

pub enum Review {
    Brightness(u8, u8),
    Effect(Value, Value),
}

pub struct Request {
    source: Source,
    edit: Option<(View, Change)>,
    approved: Option<Instant>,
}
impl Request {
    pub fn read(source: Source) -> Self {
        Self {
            source,
            edit: None,
            approved: None,
        }
    }
    fn change(view: View, change: Change) -> Result<Self> {
        ensure!(view.fresh(), READ);
        Ok(Self {
            source: view.source,
            edit: Some((view, change)),
            approved: None,
        })
    }
    pub fn unit(&self) -> Unit {
        self.source.unit
    }
    pub fn writing(&self) -> bool {
        self.edit.is_some()
    }
    pub fn review(&self) -> Option<Review> {
        let (view, change) = self.edit?;
        Some(match change {
            Change::Brightness(level) => Review::Brightness(view.level()?, level.percent()),
            Change::Effect(effect) => Review::Effect(view.effect()?, effect.value()),
        })
    }
    pub fn same_review(&self, other: &Self) -> bool {
        self.edit.is_some() && self.edit == other.edit && self.source == other.source
    }
    pub fn replaced(&self) -> Option<(usize, [u8; 3])> {
        let (view, Change::Effect(effect)) = self.edit? else {
            return None;
        };
        let old = view.colors()?;
        let new = effect.palette.as_ref()?.colors();
        old.iter()
            .zip(new)
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(i, (a, _))| (i, *a))
    }
    pub fn source(&self) -> Source {
        self.source
    }
    pub fn approve(&mut self, view: View) -> bool {
        if self.approved.is_some() || !view.fresh() || !self.edit.is_some_and(|(v, _)| v == view) {
            return false;
        }
        self.approved = Some(Instant::now());
        true
    }
    fn authorized(&self, now: Instant) -> bool {
        self.edit.is_none()
            || self.approved.is_some_and(|time| {
                time <= now && now.duration_since(time) < Duration::from_secs(5)
            })
    }
    pub fn run(self, session: &mut Session) -> Result<View> {
        ensure!(!crate::TEST_SUPPORT, STALE);
        self.execute(session, Instant::now, || units::unique_usb(PID))
    }
    #[cfg(test)]
    pub(super) fn simulate(
        self,
        session: &mut Session,
        now: Instant,
        attached: Unit,
    ) -> Result<View> {
        self.execute(session, || now, || Ok(attached))
    }
    fn execute(
        self,
        session: &mut Session,
        now: impl Fn() -> Instant,
        attached: impl Fn() -> Result<Unit>,
    ) -> Result<View> {
        ensure!(
            self.authorized(now())
                && session.1.is_none()
                && session.2 == Some(self.source.slot())
                && attached()? == self.unit(),
            STALE
        );
        let (link, allowed) = session.0.as_mut().context(STALE)?;
        ensure!(
            allowed.iter().any(|&(control, value)| Source::from_reading(
                self.unit(),
                control,
                value
            ) == Some(self.source)),
            STALE
        );
        let current = self.source.read(link)?;
        let Some((before, change)) = self.edit else {
            ensure!(attached()? == self.unit(), STALE);
            return Ok(current);
        };
        ensure!(
            before.fresh()
                && match change {
                    Change::Brightness(_) => current.level == before.level,
                    Change::Effect(_) => current.effect == before.effect,
                },
            READ
        );
        ensure!(attached()? == self.unit(), STALE);
        self.source.check(link)?;
        ensure!(self.authorized(now()), READ);
        scenes::require_management()?;
        // A SET may have reached the controller even if the reply is
        // missing. No retry or blind restoration. Only a new matching
        // GET on the original attachment can confirm this one change.
        let _ = change.send(link, self.source.slot());
        let verified = self.source.read(link).ok().filter(|v| change.matches(*v));
        ensure!(attached().ok() == Some(self.unit()), UNCONFIRMED);
        verified.context(UNCONFIRMED)
    }
}

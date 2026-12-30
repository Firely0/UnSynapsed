//! Only changes the fields the user authorized, on a previously read laptop.
//! No driver calls are needed on an unchanged power source. Idle uses the
//! temporary LED selector and must never change the stored keyboard level.
use super::{banks::*, *};
use crate::{
    activity::Activity,
    catalog::{Session, backlight, units},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Edit(Control, Source),
    Off,
    Follow,
    Stop,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub pid: u16,
    pub profile: String,
    pub banks: Banks,
    pub action: Action,
    pub expected: Vec<(Control, Value)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub profile: String,
    pub controls: Vec<Control>,
    pub shutoff: bool,
}
pub type Active = BTreeMap<u16, Status>;

pub fn supported(c: Control) -> bool {
    matches!(
        c,
        Control::BladeBrightness | Control::System(Field::Lid | Field::Vapor | Field::Sleep)
    )
}

#[derive(Clone, Debug)]
struct Tracked {
    control: Control,
    last: Value,
    initial: Value,
    settings: Banks,
}
impl Tracked {
    fn target(&self, power: Supply) -> Option<Value> {
        let source = self.settings.current(power, false)?;
        let lights = self.settings.get(source).lights;
        let on_battery = if self.control == Control::System(Field::Sleep) {
            power.source? == Source::Battery
        } else {
            false
        };
        Some(
            lights
                .value(self.control, on_battery)
                .unwrap_or(self.initial),
        )
    }
}

pub struct Rule {
    pid: u16,
    unit: Option<units::Unit>,
    profile: String,
    controls: Vec<Tracked>,
    last: Option<Source>,
    idle: Option<Banks>,
    dark: Option<u8>,
}
impl Rule {
    pub fn status(&self) -> Status {
        Status {
            profile: self.profile.clone(),
            controls: self.controls.iter().map(|t| t.control).collect(),
            shutoff: self.idle.is_some(),
        }
    }

    fn link<'a>(&self, s: &'a mut Session) -> Result<&'a mut Link> {
        let (l, _) = s.0.as_mut().context("Read the system lights first.")?;
        ensure!(l.pid == self.pid, "System connection changed");
        Ok(l)
    }
    fn set_live(l: &mut Link, old: u8, target: u8) -> Result<()> {
        ensure!(
            super::level(l, 0)? == old,
            "Keyboard lighting changed outside UnSynapsed"
        );
        if old != target {
            let result = super::set_level(l, 0, target);
            let read = super::level(l, 0);
            if matches!(read,Ok(n)if n==target) {
                return Ok(());
            }
            result?;
            read?;
            bail!("The keyboard did not confirm its temporary brightness")
        }
        Ok(())
    }
    pub fn restore(&mut self, s: &mut Session) -> Result<()> {
        if let Some(raw) = self.dark.take() {
            Self::set_live(self.link(s)?, 0, raw).context("Check the keyboard brightness")?;
        }
        Ok(())
    }

    /// A deliberate shortcut edits the current brightness only. Keep the
    /// saved banks, the next source transition and the idle rule intact.
    pub fn backlight(
        &mut self,
        s: &mut Session,
        memory: &mut backlight::Memory,
        request: backlight::Request,
        supply: impl FnOnce() -> Supply,
    ) -> Result<u8> {
        let unit = self.unit.context("Keyboard connection changed")?;
        ensure!(self.pid == request.pid, "System connection changed");
        // Only the normal wake path may undo a temporary blackout.
        ensure!(self.dark.is_none(), "Live keyboard lighting unavailable");
        let source = self.last.context("Power source unavailable")?;
        let (link, rows) = s.0.as_mut().context("Read the system lights first.")?;
        let keyboard = Control::BladeBrightness;
        let (_, value) = rows
            .iter_mut()
            .find(|(c, _)| *c == keyboard)
            .context("Read lighting again before making this change.")?;
        let tracked = self.controls.iter_mut().find(|t| t.control == keyboard);
        let level = memory.on_blade(link, request, unit, |before| {
            ensure!(
                before == *value && tracked.as_ref().is_none_or(|t| t.last == before),
                "Keyboard lighting changed outside UnSynapsed"
            );
            let power = supply();
            ensure!(power.source == Some(source), "Power source changed");
            Ok(if tracked.as_ref().is_some_and(|t| t.settings.linked) {
                Source::Shared
            } else {
                source
            })
        })?;
        *value = Value::Brightness(level);
        if let Some(t) = tracked {
            t.last = *value;
        }
        Ok(backlight::percent(level))
    }
    fn apply(
        &mut self,
        s: &mut Session,
        power: Supply,
        only: Option<Control>,
    ) -> Result<Vec<(Control, Value)>> {
        let (l, allowed) = s.0.as_mut().context("Read the keyboard first")?;
        ensure!(l.pid == self.pid, "System connection changed");
        let mut edits = Vec::new();
        for (i, t) in self.controls.iter().enumerate() {
            if only.is_some_and(|c| t.control != c) {
                continue;
            }
            let Some(next) = t.target(power) else {
                continue;
            };
            let pos = allowed
                .iter()
                .position(|&(c, v)| c == t.control && v == t.last)
                .context("Read lighting again before making this change.")?;
            ensure!(
                t.control.read(l)? == t.last,
                "{} changed outside UnSynapsed",
                t.control.label()
            );
            if t.last != next {
                // The Off read omits the hidden lid style. Verify it before
                // any other write in a group that will turn the lid back on.
                if t.last == Value::Logo(Logo::Off) {
                    super::lid_style(l)?;
                }
                edits.push((i, pos, next));
            }
        }
        let mut updated = Vec::new();
        for (i, pos, next) in edits {
            let t = &mut self.controls[i];
            t.control.change(l, t.last, next).with_context(|| {
                format!(
                    "Check {}. Earlier changes may have been applied.",
                    t.control.label()
                )
            })?;
            t.last = next;
            allowed[pos].1 = next;
            updated.push((t.control, next));
        }
        Ok(updated)
    }
    fn off(&mut self, s: &mut Session, power: Supply, a: Activity) -> Result<()> {
        let Some(idle) = self.idle else { return Ok(()) };
        let Some(source) = idle.current(power, true) else {
            return self.restore(s);
        };
        if !idle.get(source).off.dark(power, a)? {
            return self.restore(s);
        }
        if self.dark.is_none() {
            let l = self.link(s)?;
            let raw = super::level(l, 0)?;
            if raw > 0 {
                Self::set_live(l, raw, 0)?;
                self.dark = Some(raw);
            }
        }
        Ok(())
    }
    pub fn tick(
        &mut self,
        s: &mut Session,
        power: Supply,
        a: Activity,
    ) -> Result<Vec<(Control, Value)>> {
        let mut changes = Vec::new();
        if power.source.is_some() && self.last != power.source {
            self.restore(s)?;
            changes = self.apply(s, power, None)?;
            self.last = power.source;
        }
        self.off(s, power, a)?;
        Ok(changes)
    }

    pub fn change(
        prior: Option<Self>,
        s: &mut Session,
        r: Request,
        power: Supply,
        a: Activity,
    ) -> Result<Option<Self>> {
        let Request {
            pid,
            profile,
            banks,
            action,
            expected,
        } = r;
        ensure!(dual_power(pid), "Unsupported lighting source");
        if let Some(mut old) = prior {
            old.restore(s)?;
            if action == Action::Stop {
                return Ok(None);
            }
            if old.profile == profile && action != Action::Follow {
                old.tick_before_change(s, power)?;
                return old.update(s, banks, action, expected, power, a);
            }
        }
        if action == Action::Stop {
            return Ok(None);
        }
        Self {
            pid,
            unit: units::selected(),
            profile,
            controls: Vec::new(),
            last: power.source,
            idle: None,
            dark: None,
        }
        .update(s, banks, action, expected, power, a)
    }
    fn tick_before_change(&mut self, s: &mut Session, power: Supply) -> Result<()> {
        if power.source.is_some() && power.source != self.last {
            self.apply(s, power, None)?;
            self.last = power.source;
        }
        Ok(())
    }
    fn update(
        mut self,
        s: &mut Session,
        banks: Banks,
        action: Action,
        expected: Vec<(Control, Value)>,
        power: Supply,
        a: Activity,
    ) -> Result<Option<Self>> {
        banks.validate(self.pid)?;
        if matches!(action, Action::Follow | Action::Off) {
            let enabled = if banks.off_linked {
                banks.shared.off != Off::default()
            } else {
                banks.plugged.off != Off::default() || banks.battery.off != Off::default()
            };
            self.idle = enabled.then_some(banks);
            if enabled {
                super::level(self.link(s)?, 0).context("Live keyboard lighting unavailable")?;
                if let Some(source) = banks.current(power, true) {
                    banks.get(source).off.dark(power, a)?;
                }
            }
        }
        let mut immediate = false;
        let mut only = None;
        if let Action::Edit(c, source) = action {
            ensure!(
                supported(c) && expected.iter().any(|(k, _)| *k == c),
                "Read {} first",
                c.label()
            );
            only = Some(c);
            immediate = Some(source) == banks.current(power, false);
        }
        if matches!(action, Action::Edit(..) | Action::Follow) {
            for (c, old) in expected {
                if !supported(c) || only.is_some_and(|k| k != c) {
                    continue;
                }
                ensure!(
                    super::super::PRODUCTS[&self.pid].controls.contains(&c),
                    "No such system light"
                );
                let sources = if banks.linked {
                    &[Source::Shared][..]
                } else {
                    &[Source::Battery, Source::Plugged][..]
                };
                if !sources
                    .iter()
                    .any(|&src| banks.get(src).lights.value(c, true).is_some())
                {
                    continue;
                }
                let found = self.controls.iter_mut().find(|t| t.control == c);
                if let Some(t) = found {
                    ensure!(t.last == old, "{} changed. Refresh first.", c.label());
                    t.settings = banks;
                } else {
                    ensure!(
                        c.read(self.link(s)?)? == old,
                        "{} changed. Refresh first.",
                        c.label()
                    );
                    self.controls.push(Tracked {
                        control: c,
                        initial: old,
                        last: old,
                        settings: banks,
                    });
                }
            }
            if immediate || action == Action::Follow {
                self.apply(s, power, only)?;
            }
        }
        // The worker checks shutoff on its next tick, after the editor has
        // read back the undimmed level.
        Ok((!self.controls.is_empty() || self.idle.is_some()).then_some(self))
    }
}

//! Live inter-device sensitivity. Class 04/05 with selector zero changes
//! only the active sensor. A shortcut never writes the stage table.
use super::{Control, Link, PRODUCTS, Value, onboard, stages};
use crate::{
    hotkeys::DevicePress,
    model::{MOUSE, ROUTES, WIRED},
    pairing::radio,
    panels,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[cfg(windows)]
pub mod gesture;
#[cfg(target_os = "linux")]
pub mod linux;

// Software-only preferences, scoped to the selected local profile.
pub const FLY_STEP: &str = "on-the-fly-dpi-step";
pub const FLY_ENABLED: &str = "on-the-fly-enabled";
pub fn wheel_choices(f: &panels::Field) -> impl Iterator<Item = u16> {
    let grid = f.input_step.map(i32::from).unwrap_or(f.step);
    [1u16, 10, 25, 50, 100, 200, 500]
        .into_iter()
        .filter(move |step| {
            grid > 0 && i32::from(*step) % grid == 0 && i32::from(*step) <= f.max - f.min
        })
}

pub fn selected_dpi(value: Value) -> Option<Value> {
    match value {
        Value::Stages { active, count, dpi }
            if (1..=5).contains(&count) && (1..=count).contains(&active) =>
        {
            let [x, y] = dpi[usize::from(active - 1)];
            Some(Value::Dpi(x, y))
        }
        Value::Dpi(..) => Some(value),
        _ => None,
    }
}

/// Manual and foreground selection must agree on both the connection and
/// the active stage. Never copy a different transport's saved DPI.
pub fn profile_dpi(set: &crate::product::Profiles, name: &str, pid: u16) -> Option<[u16; 2]> {
    if let Some((active, rows)) = set
        .stage_options
        .get(name)
        .and_then(|s| s.get(&pid))
        .and_then(|s| s.local_table(pid))
    {
        return rows.get(active).copied();
    }
    let settings = set.settings.get(name)?.get(&pid)?;
    let Value::Dpi(x, y) =
        selected_dpi(*settings.get("DPI").or_else(|| settings.get("DPI stages"))?)?
    else {
        return None;
    };
    Some([x, y])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Next,
    Previous,
    CycleUp,
    CycleDown,
    Increase,
    Decrease,
    Clutch([u16; 2]),
    OnTheFly,
}
impl Action {
    pub fn label(self) -> String {
        match self {
            Self::Next => "Next sensitivity stage".into(),
            Self::Previous => "Previous sensitivity stage".into(),
            Self::CycleUp => "Cycle sensitivity up".into(),
            Self::CycleDown => "Cycle sensitivity down".into(),
            Self::Increase => "DPI up".into(),
            Self::Decrease => "DPI down".into(),
            Self::Clutch([x, y]) => format!("Sensitivity clutch · {x} × {y}"),
            Self::OnTheFly => "On-the-fly Sensitivity".into(),
        }
    }
    fn stage(self) -> bool {
        matches!(
            self,
            Self::Next | Self::Previous | Self::CycleUp | Self::CycleDown
        )
    }
    fn select(self, current: [u16; 2], stages: &[[u16; 2]], active: usize) -> Result<[u16; 2]> {
        ensure!(active < stages.len(), "No active sensitivity stage");
        let i = if stages[active] == current {
            active
        } else {
            stages.iter().position(|v| v == &current).unwrap_or(active)
        };
        let last = stages.len() - 1;
        Ok(stages[match self {
            Self::Next => (i + 1).min(last),
            Self::Previous => i.saturating_sub(1),
            Self::CycleUp => (i + 1) % stages.len(),
            Self::CycleDown => {
                if i == 0 {
                    last
                } else {
                    i - 1
                }
            }
            _ => bail!("Not a stage action"),
        }])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sensor {
    pub pid: u16,
    pub model: u16,
    pub stages: bool,
    dpi: Control,
    table: Option<Control>,
    local: Option<(usize, usize, [[u16; 2]; 5])>,
    dedicated: bool,
}
// A receiver can multiplex a keyboard or another mouse's wheel onto the
// same Windows mouse collection. The hook cannot distinguish those children.
pub fn shared_wheel_source(
    pid: u16,
    receiver: u16,
    shared_dock: bool,
    radios: &crate::pairing::radio::Routes,
    slots: Option<&crate::pairing::Inventory>,
) -> bool {
    if (shared_dock && receiver == crate::model::DOCK)
        || radios
            .iter()
            .any(|(&child, &master)| master == receiver && child != pid)
    {
        return true;
    }
    // Routes contain only the awake, unambiguous children. A sleeping or
    // separately connected keyboard can still occupy the second radio slot.
    let mouse = if pid != receiver {
        pid
    } else if let Some(child) = crate::model::ROUTES
        .iter()
        .find(|route| route.id == pid)
        .and_then(|route| route.paired())
    {
        child
    } else {
        return false;
    };
    !slots.is_some_and(|s| s.receiver == receiver && s.sole_mouse(mouse))
}

impl Sensor {
    pub fn new(pid: u16) -> Option<Self> {
        if let Some(r) = ROUTES.iter().find(|r| r.id == pid) {
            let max = r.model.max_dpi;
            return Some(Self {
                pid,
                model: WIRED,
                stages: true,
                dpi: Control::Dpi { tx: MOUSE, max },
                table: Some(Control::Stages { tx: MOUSE, max }),
                local: None,
                dedicated: true,
            });
        }
        let p = PRODUCTS
            .get(&pid)
            .filter(|p| !p.dedicated() && p.family == "Mouse")?;
        let dpi = *p
            .controls
            .iter()
            .find(|c| matches!(c, Control::Dpi { .. }))?;
        let table = p
            .controls
            .iter()
            .copied()
            .find(|c| matches!(c, Control::Stages { .. }));
        Some(Self {
            pid,
            model: p.model,
            stages: table.is_some() || super::local_stages(pid),
            local: None,
            dpi,
            table,
            dedicated: false,
        })
    }
    pub fn with_local_table(mut self, stages: &crate::product::StageOptions) -> Self {
        if let Some((active, rows)) = stages.local_table(self.pid) {
            let mut dpi = [[0; 2]; 5];
            dpi[..rows.len()].copy_from_slice(rows);
            self.local = Some((active, rows.len(), dpi));
        }
        self
    }
    pub fn accepts(self, action: Action) -> bool {
        if action.stage() {
            return self.stages;
        }
        let Some(field) = panels::sensitivity(self.model) else {
            return false;
        };
        if let Action::Clutch(xy) = action {
            return xy
                .iter()
                .all(|&v| (field.min..=field.max).contains(&i32::from(v)))
                && stages::check_pair(if self.dedicated { WIRED } else { self.pid }, xy).is_ok();
        }
        field.step > 0
    }
    fn slot(self, l: &mut Link) -> Result<u8> {
        ensure!(l.pid == self.pid, "Device changed");
        if self.dedicated {
            l.verify()?;
            l.slot()
        } else {
            Ok(onboard::baseline(l)?.unwrap_or(1))
        }
    }
    pub fn banked(self) -> bool {
        self.dedicated || onboard::spec(self.pid).is_some_and(|s| s.slots > 1)
    }
    fn profile_key(self, l: &mut Link, slot: u8) -> Result<Option<crate::model::Slot>> {
        if !self.dedicated && onboard::spec(self.pid).is_some() {
            ensure!(l.pid == self.pid, "Device changed");
            // This reader already checks the active slot on both sides of
            // the header read and knows the default key on one-slot mice.
            return onboard::polling_key(l, slot).map(Some);
        }
        ensure!(
            self.slot(l)? == slot,
            "The active profile changed. Try again."
        );
        if !self.dedicated {
            return Ok(None);
        }
        let key = l.mouse_key(slot)?;
        ensure!(
            self.slot(l)? == slot,
            "The active profile changed. Try again."
        );
        Ok(Some(key))
    }

    fn check_profile_key(
        self,
        l: &mut Link,
        slot: u8,
        key: Option<&crate::model::Slot>,
    ) -> Result<()> {
        ensure!(
            self.profile_key(l, slot)?.as_ref() == key,
            "The active profile changed. Try again."
        );
        Ok(())
    }

    fn read(self, l: &mut Link) -> Result<[u16; 2]> {
        let Value::Dpi(x, y) = self.dpi.read_at(l, 0)? else {
            bail!("DPI unavailable")
        };
        Ok([x, y])
    }
    fn target(self, l: &mut Link, slot: u8, current: [u16; 2], action: Action) -> Result<[u16; 2]> {
        ensure!(
            self.accepts(action),
            "This mouse does not support that sensitivity action."
        );
        match action {
            Action::Clutch(pair) => Ok(pair),
            Action::OnTheFly => bail!("A held wheel gesture is required"),
            Action::Increase | Action::Decrease => {
                let f = panels::sensitivity(self.model).context("Missing DPI range")?;
                let step = if action == Action::Increase {
                    f.step
                } else {
                    -f.step
                };
                let pair = current.map(|v| (i32::from(v) + step).clamp(f.min, f.max) as u16);
                stages::check_pair(if self.dedicated { WIRED } else { self.pid }, pair)?;
                Ok(pair)
            }
            _ if super::local_stages(self.pid) => {
                let (active, count, dpi) = self
                    .local
                    .context("Add sensitivity stages to this profile before cycling.")?;
                action.select(current, &dpi[..count], active)
            }
            _ => {
                let Value::Stages { active, count, dpi } =
                    self.table.context("No DPI stages")?.read_at(l, slot)?
                else {
                    bail!("No sensitivity stages")
                };
                action.select(current, &dpi[..usize::from(count)], usize::from(active) - 1)
            }
        }
    }
    #[cfg(test)]
    fn set(self, l: &mut Link, slot: u8, old: [u16; 2], new: [u16; 2]) -> Result<()> {
        let key = self.profile_key(l, slot)?;
        self.set_if(l, slot, old, new, key.as_ref(), || Ok(true))
    }
    fn set_if(
        self,
        l: &mut Link,
        slot: u8,
        old: [u16; 2],
        new: [u16; 2],
        key: Option<&crate::model::Slot>,
        valid: impl FnOnce() -> Result<bool>,
    ) -> Result<()> {
        self.set_tracked(l, slot, (old, new), key, valid, &mut false)
    }
    fn set_tracked(
        self,
        l: &mut Link,
        slot: u8,
        (old, new): ([u16; 2], [u16; 2]),
        key: Option<&crate::model::Slot>,
        valid: impl FnOnce() -> Result<bool>,
        sent: &mut bool,
    ) -> Result<()> {
        let Control::Dpi { tx, max } = self.dpi else {
            bail!("Sensor unavailable")
        };
        ensure!(
            new.iter().all(|v| (100..=max).contains(v)),
            "DPI outside sensor range"
        );
        ensure!(
            self.slot(l)? == slot && self.read(l)? == old,
            "Profile or DPI changed outside the shortcut"
        );
        // The last DPI read may have raced a replacement at the same
        // slot and value. Pin the bank identity across the actual SET.
        if key.is_some() {
            self.check_profile_key(l, slot, key)?;
        }
        let check = || {
            ensure!(valid()?, "The sensitivity gesture ended.");
            Ok(())
        };
        if old == new {
            return check();
        }
        let [a, b] = new[0].to_be_bytes();
        let [c, d] = new[1].to_be_bytes();
        let ack = l.set_guarded(
            tx,
            (4, 5),
            &[0, a, b, c, d, 0, 0],
            Some(Box::new(check)),
            || *sent = true,
        );
        // A matching live DPI after a refusal belongs to another editor.
        // Only a possibly accepted SET can acquire a restore obligation.
        if !*sent || self.slot(l)? != slot || self.read(l)? != new {
            ack?;
            bail!("The device did not confirm the live DPI change.");
        }
        if key.is_some() {
            self.check_profile_key(l, slot, key)?;
        }
        Ok(())
    }
}

/// A manual local profile changes selector zero only. If an assignment
/// subsequently fails, undo this change only while we still own the value.
#[derive(Clone)]
pub struct LiveDpi {
    sensor: Sensor,
    slot: u8,
    key: Option<crate::model::Slot>,
    before: [u16; 2],
    applied: [u16; 2],
}
impl LiveDpi {
    pub(super) fn unchanged_baseline(&self, link: &mut Link) -> Result<bool> {
        Ok(self.sensor.pid == link.pid
            && self.sensor.slot(link)? == self.slot
            && self.sensor.read(link)? == self.before)
    }
    pub(super) fn still_applied(
        &self,
        link: &mut Link,
        expected: Option<[u16; 2]>,
    ) -> Result<bool> {
        Ok(expected == Some(self.applied)
            && self.sensor.pid == link.pid
            && self.sensor.slot(link)? == self.slot
            && self.sensor.read(link)? == self.applied)
    }
    /// A game can release the live value without switching slots. Only
    /// reapply the earlier selection over its exact original sensitivity.
    pub(super) fn reapply(
        &self,
        link: &mut Link,
        approved: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.sensor.set_if(
            link,
            self.slot,
            self.before,
            self.applied,
            self.key.as_ref(),
            || {
                approved()?;
                Ok(true)
            },
        )
    }
    pub fn apply(link: &mut Link, slot: u8, applied: [u16; 2]) -> Result<Self> {
        Self::apply_for(link, slot, None, applied)
    }
    /// A profile selection already verified its bank. Keep that identity
    /// through the sensor reads, any later release and a failed batch's undo.
    pub(crate) fn apply_for(
        link: &mut Link,
        slot: u8,
        expected: Option<&crate::model::Slot>,
        applied: [u16; 2],
    ) -> Result<Self> {
        let sensor = Sensor::new(link.pid).context("No live sensitivity control")?;
        ensure!(
            sensor.accepts(Action::Clutch(applied)),
            "Unsupported profile DPI"
        );
        let key = match expected {
            Some(key) => Some(key.clone()),
            None => sensor.profile_key(link, slot)?,
        };
        let before = sensor.read(link)?;
        sensor.set_if(link, slot, before, applied, key.as_ref(), || Ok(true))?;
        Ok(Self {
            sensor,
            slot,
            key,
            before,
            applied,
        })
    }
    pub fn restore(&self, link: &mut Link) -> Result<()> {
        if self.before != self.applied {
            self.sensor.set_if(
                link,
                self.slot,
                self.applied,
                self.before,
                self.key.as_ref(),
                || Ok(true),
            )?;
        }
        Ok(())
    }
    /// Preserve the original sensitivity across successive local choices.
    /// A physical DPI change breaks that chain.
    pub fn inherit(&mut self, previous: &Self) {
        if self.sensor.pid == previous.sensor.pid
            && self.slot == previous.slot
            && self.key == previous.key
            && self.before == previous.applied
        {
            self.before = previous.before;
        }
    }
    pub fn release(&self, link: &mut Link) -> Result<Option<Self>> {
        if self.before == self.applied {
            return Ok(None);
        }
        self.sensor
            .check_profile_key(link, self.slot, self.key.as_ref())?;
        if self.sensor.read(link)? != self.applied {
            return Ok(None);
        }
        self.restore(link)?;
        Ok(Some(Self {
            before: self.applied,
            applied: self.before,
            ..self.clone()
        }))
    }
}

pub use crate::hotkeys::HeldKey as WheelKey;
/// A program may temporarily hold the live DPI just like a clutch key.
/// Dropping the session invalidates even a request still in the worker queue.
pub enum Trigger {
    Key(u8),
    /// Keep queued presses tied to the registration that received them.
    /// A single-step action can finish after key-up, but never after the
    /// registration moved to another device, profile or stage table.
    Registered(u8, std::sync::Weak<()>, DevicePress),
    #[cfg(target_os = "linux")]
    Portal(
        crate::hotkeys::wayland::Hold,
        std::sync::Weak<()>,
        DevicePress,
    ),
    Manual([u16; 2], [u16; 2]),
    Wheel(
        WheelKey,
        std::sync::Weak<std::sync::atomic::AtomicBool>,
        i32,
        i32,
    ),
    Focus(
        crate::foreground::Target,
        std::sync::Weak<()>,
        radio::InputSource,
    ),
}
impl Trigger {
    fn shortcut(&self) -> Option<DevicePress> {
        match self {
            Self::Registered(_, _, at) => Some(*at),
            #[cfg(target_os = "linux")]
            Self::Portal(_, _, at) => Some(*at),
            _ => None,
        }
    }
    /// Check the queue deadline before releasing an existing clutch.
    /// An active clutch still follows its own key, lease and hold limit.
    pub fn can_start(&self) -> bool {
        self.registered() && self.shortcut().is_none_or(DevicePress::fresh)
    }
    fn registered(&self) -> bool {
        #[cfg(target_os = "linux")]
        if let Self::Portal(hold, lease, _) = self {
            return hold.valid() && lease.upgrade().is_some();
        }
        !matches!(self, Self::Registered(_, lease, _) if lease.upgrade().is_none())
    }
    fn pressed(&self) -> Result<bool> {
        match self {
            Self::Manual(..) => Ok(true),
            Self::Key(key) => crate::controls::pressed(*key),
            #[cfg(target_os = "linux")]
            Self::Portal(hold, ..) => Ok(self.registered() && hold.pressed()),
            Self::Registered(key, ..) => {
                Ok(self.registered() && crate::controls::pressed(*key)? && self.registered())
            }
            Self::Wheel(key, owner, _, _) => {
                use std::sync::atomic::Ordering::Acquire;
                let Some(alive) = owner.upgrade() else {
                    return Ok(false);
                };
                // A cancelled hold must not pass a delayed OS key query.
                Ok(alive.load(Acquire) && key.pressed()? && alive.load(Acquire))
            }
            Self::Focus(target, lease, _) => Ok(lease.upgrade().is_some() && target.focused()),
        }
    }
}
pub struct Request {
    pub sensor: Sensor,
    pub action: Action,
    pub trigger: Trigger,
    pub expected: Option<u8>,
    /// Profile read by the editor when the gesture started. Single-slot
    /// devices can lack an identity. Focus leases verify on acquisition.
    pub expected_key: Option<crate::model::Slot>,
    /// The worker checks this before a queued gesture may release a
    /// current clutch. Foreground leases have their own authorization.
    pub power_generation: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Change {
    pub pid: u16,
    pub slot: u8,
    pub dpi: [u16; 2],
}
// Reuse the verified editor handle and a live-selector read. Never wake
// uninspected devices or change their stored stage selection to show a tip.
pub fn sample(l: &mut Link, expected: Option<u8>) -> Option<Change> {
    let sensor = Sensor::new(l.pid)?;
    let dpi = sensor.read(l).ok()?;
    let slot = if sensor.dedicated {
        Some(l.slot().ok()?)
    } else {
        onboard::baseline(l).ok()?
    };
    if slot != expected {
        return None;
    }
    Some(Change {
        pid: l.pid,
        slot: slot.unwrap_or(1),
        dpi,
    })
}
impl super::Session {
    pub fn sample_dpi(&mut self) -> Option<Change> {
        let (l, read) = self.0.as_mut()?;
        if !read.iter().any(|(c, _)| matches!(c, Control::Dpi { .. })) {
            return None;
        }
        sample(l, self.2)
    }
}
pub struct Clutch {
    sensor: Sensor,
    link: Link,
    slot: u8,
    key: Option<crate::model::Slot>,
    before: [u16; 2],
    held: [u16; 2],
    trigger: Trigger,
    start: Instant,
}
impl Clutch {
    pub fn model(&self) -> u16 {
        self.sensor.model
    }
    pub fn pressed(&self) -> bool {
        (matches!(self.trigger, Trigger::Focus(..))
            || self.start.elapsed() < Duration::from_secs(120))
            && self.trigger.pressed().unwrap_or(false)
    }
    pub fn release(mut self) -> Result<Change> {
        self.sensor
            .check_profile_key(&mut self.link, self.slot, self.key.as_ref())?;
        self.sensor.set_if(
            &mut self.link,
            self.slot,
            self.held,
            self.before,
            self.key.as_ref(),
            || Ok(true),
        )?;
        Ok(Change {
            pid: self.sensor.pid,
            slot: self.slot,
            dpi: self.before,
        })
    }
}
// The UI offers a short list of increments. The engine accepts any positive
// multiple of the sensor's actual input grid, within its supported range.
fn wheel_target(sensor: Sensor, current: [u16; 2], ticks: i32, step: i32) -> Result<[u16; 2]> {
    ensure!(
        (-16..=16).contains(&ticks) && ticks != 0,
        "Invalid wheel delta"
    );
    let f = panels::sensitivity(sensor.model).context("Missing DPI range")?;
    ensure!(
        f.xy != Some(false) || current[0] == current[1],
        "Unsupported DPI"
    );
    let grid = f.input_step.map(i32::from).unwrap_or(f.step);
    ensure!(
        grid > 0 && f.step > 0 && f.max >= f.min,
        "Invalid DPI range"
    );
    ensure!(step > 0 && step <= f.max - f.min, "Invalid DPI increment");
    ensure!(step % grid == 0, "Invalid DPI increment");
    let max = f.min + (f.max - f.min) / grid * grid;
    let target = current.map(|v| {
        let n = (i32::from(v) + ticks * step).clamp(f.min, max);
        (f.min + (n - f.min) / grid * grid) as u16
    });
    stages::check_pair(if sensor.dedicated { WIRED } else { sensor.pid }, target)?;
    Ok(target)
}

impl Request {
    pub fn apply(
        self,
        routes: &radio::Routes,
        power: impl Fn() -> (bool, u64),
    ) -> Result<(Change, Option<Clutch>)> {
        ensure!(self.trigger.registered(), "The sensitivity gesture ended.");
        if self.action == Action::OnTheFly {
            ensure!(self.sensor.accepts(self.action), "Unsupported DPI control");
            ensure!(
                matches!(&self.trigger, Trigger::Wheel(..) | Trigger::Manual(..))
                    && self.expected.is_some()
                    && self.trigger.pressed()?,
                "The sensitivity gesture ended."
            );
        }
        let link = if let Trigger::Focus(_, _, source) = &self.trigger {
            source.open(self.sensor.pid, routes)?
        } else if self.sensor.dedicated {
            radio::dedicated(self.sensor.pid, routes)?
        } else {
            radio::controls(self.sensor.pid, routes)?
        };
        self.apply_guarded(link, Trigger::pressed, power)
    }

    #[cfg(test)]
    fn apply_on(
        self,
        link: Link,
        pressed: impl FnMut(&Trigger) -> Result<bool>,
    ) -> Result<(Change, Option<Clutch>)> {
        self.apply_guarded(link, pressed, || (false, 0))
    }

    fn apply_guarded(
        self,
        mut link: Link,
        mut pressed: impl FnMut(&Trigger) -> Result<bool>,
        power: impl Fn() -> (bool, u64),
    ) -> Result<(Change, Option<Clutch>)> {
        let Self {
            sensor,
            action,
            trigger,
            expected,
            expected_key,
            power_generation,
        } = self;
        // The final bank and DPI reads can outlast a suspend and resume.
        // A foreground clutch has a separate lease for its target window.
        let current =
            || matches!(trigger, Trigger::Focus(..)) || power() == (false, power_generation);
        if matches!(trigger, Trigger::Wheel(..)) {
            ensure!(
                link.io.paired_receiver().is_none_or(|(_, shared)| !shared),
                "This receiver can’t identify the wheel. Use the DPI slider or DPI up and down."
            );
        }
        let slot = sensor.slot(&mut link)?;
        ensure!(
            expected.is_none_or(|id| slot == id),
            "The active profile changed. Try again."
        );
        ensure!(trigger.registered(), "The sensitivity gesture ended.");
        let key = if sensor.banked()
            || expected_key.is_some()
            || matches!(action, Action::Clutch(_) | Action::OnTheFly)
        {
            // A different profile can occupy the same numbered slot, even
            // with the same live DPI. Only a focus lease starts on the worker.
            if sensor.banked() && !matches!(trigger, Trigger::Focus(..)) {
                ensure!(
                    expected == Some(slot)
                        && expected_key
                            .as_ref()
                            .is_some_and(|key| key.id == slot && key.identifies_bank()),
                    "Read controls on the same mouse first"
                );
            }
            let key = sensor.profile_key(&mut link, slot)?;
            ensure!(
                key.as_ref().is_none_or(crate::model::Slot::identifies_bank)
                    && expected_key
                        .as_ref()
                        .is_none_or(|reviewed| key.as_ref() == Some(reviewed)),
                "The active profile changed. Try again."
            );
            key
        } else {
            None
        };
        let before = sensor.read(&mut link)?;
        if action == Action::OnTheFly {
            ensure!(
                expected.is_some() && pressed(&trigger)?,
                "The sensitivity gesture ended."
            );
            let target = match &trigger {
                Trigger::Wheel(_, _, ticks, step) => wheel_target(sensor, before, *ticks, *step)?,
                Trigger::Manual(old, target) => {
                    ensure!(
                        *old == before,
                        "Profile or DPI changed outside the shortcut"
                    );
                    ensure!(sensor.accepts(Action::Clutch(*target)), "Unsupported DPI");
                    *target
                }
                _ => bail!("Invalid live DPI request"),
            };
            sensor.set_if(&mut link, slot, before, target, key.as_ref(), || {
                Ok(pressed(&trigger)? && current())
            })?;
            return Ok((
                Change {
                    pid: sensor.pid,
                    slot,
                    dpi: target,
                },
                None,
            ));
        }
        ensure!(
            !matches!(&trigger, Trigger::Wheel(..) | Trigger::Manual(..)),
            "Invalid wheel action"
        );
        let target = sensor.target(&mut link, slot, before, action)?;
        let clutch = matches!(action, Action::Clutch(_)) && target != before;
        if clutch && !pressed(&trigger)? {
            return Ok((
                Change {
                    pid: sensor.pid,
                    slot,
                    dpi: before,
                },
                None,
            ));
        }
        let mut released = false;
        let mut sent = false;
        let valid = || {
            // The profile and live DPI reads above can outlast the press.
            ensure!(trigger.registered(), "The sensitivity gesture ended.");
            let down = !clutch || pressed(&trigger)?;
            ensure!(current(), "The sensitivity gesture ended.");
            #[cfg(target_os = "linux")]
            if let Some(press) = trigger.shortcut() {
                ensure!(
                    !press.interrupted(crate::hotkeys::PressTime::now()),
                    "The sensitivity gesture ended."
                );
            }
            released = !down;
            Ok(down)
        };
        if let Err(e) = sensor.set_tracked(
            &mut link,
            slot,
            (before, target),
            key.as_ref(),
            valid,
            &mut sent,
        ) {
            if released {
                return Ok((
                    Change {
                        pid: sensor.pid,
                        slot,
                        dpi: before,
                    },
                    None,
                ));
            }
            // If validation failed before the command, we own no change.
            // A lost acknowledgement can follow a successful change. Never
            // write a rollback until the original profile and live value
            // have been read back; an already unchanged DPI needs no write.
            if clutch && sent {
                let restore = (|| -> Result<()> {
                    sensor.check_profile_key(&mut link, slot, key.as_ref())?;
                    let actual = sensor.read(&mut link)?;
                    if actual == before {
                        return Ok(());
                    }
                    ensure!(
                        actual == target,
                        "Profile or DPI changed outside the shortcut"
                    );
                    sensor.set_if(&mut link, slot, target, before, key.as_ref(), || Ok(true))
                })();
                if let Err(restore) = restore {
                    return Err(e.context(format!("Sensitivity clutch stopped. {restore:#}")));
                }
            }
            return Err(e);
        }
        let applied = Change {
            pid: sensor.pid,
            slot,
            dpi: target,
        };
        Ok((
            applied,
            clutch.then(|| Clutch {
                sensor,
                link,
                slot,
                key,
                before,
                held: target,
                trigger,
                start: Instant::now(),
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::PressTime;
    use std::{cell::RefCell, rc::Rc};
    #[derive(Default)]
    struct Mouse {
        value: [u16; 2],
        slot: u8,
        identity: u8,
        replace_after_read: Option<u8>,
        replace_after_preflight: bool,
        dpi_reads: usize,
        probes: usize,
        external_dpi: Option<[u16; 2]>,
        refuse_dpi: bool,
        dpi_status: Option<u8>,
        writes: Vec<Vec<u8>>,
    }
    struct Mock(Rc<RefCell<Mouse>>, [u8; 90]);
    impl crate::link::Transport for Mock {
        fn send_observed(&mut self, b: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
            if b[6..8] == [4, 5] && std::mem::take(&mut self.0.borrow_mut().refuse_dpi) {
                // A different editor made the same change while our receiver
                // was guarding the write.
                self.0.borrow_mut().value = [1200; 2];
                bail!("Receiver declined DPI change");
            }
            written.set(b[7] < 128);
            self.send(b)
        }
        fn send(&mut self, b: &[u8; 90]) -> Result<()> {
            let mut m = self.0.borrow_mut();
            self.1 = *b;
            let r = &mut self.1;
            r[0] = 2;
            match (b[6], b[7]) {
                (0, 0x86) => m.probes += 1,
                (5, 0x84) => r[8] = m.slot,
                (5, 0x88) => {
                    assert_eq!(r[8], m.slot);
                    if r[10] == 0 {
                        r[13..29].fill(m.identity);
                        r[29] = b'A';
                    }
                }
                (4, 0x85) => {
                    r[9..11].copy_from_slice(&m.value[0].to_be_bytes());
                    r[11..13].copy_from_slice(&m.value[1].to_be_bytes());
                    if let Some(identity) = m.replace_after_read.take() {
                        m.identity = identity;
                    }
                    m.dpi_reads += 1;
                    if m.replace_after_preflight && m.dpi_reads == 2 {
                        m.identity = 2;
                    }
                    if let Some(value) = m.external_dpi.take() {
                        m.value = value;
                    }
                }
                (4, 0x86) => {
                    assert_eq!(r[8], m.slot);
                    // Two ordinary stages at 800 and 1600 DPI.
                    r[9..25].copy_from_slice(&[1, 2, 1, 3, 32, 3, 32, 0, 0, 2, 6, 64, 6, 64, 0, 0]);
                }
                (4, 5) => {
                    r[0] = m.dpi_status.take().unwrap_or(2);
                    m.writes.push(b[8..15].to_vec());
                    m.value = [
                        u16::from_be_bytes([b[9], b[10]]),
                        u16::from_be_bytes([b[11], b[12]]),
                    ];
                }
                cmd => panic!("unexpected {cmd:?}"),
            }
            r[88] = r[2..88].iter().fold(0, |s, b| s ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.1)
        }
    }
    #[test]
    fn ending_a_local_session_cancels_even_queued_dpi_requests() -> Result<()> {
        let owner = std::sync::Arc::new(());
        let trigger = Trigger::Focus(
            crate::foreground::Target {
                app: "test".into(),
                window: 0,
            },
            std::sync::Arc::downgrade(&owner),
            radio::InputSource {
                arrival: crate::catalog::units::Unit::new(0xa8, b"mouse", 1),
                child: None,
            },
        );
        drop(owner);
        assert!(!trigger.pressed()?);
        Ok(())
    }
    #[test]
    fn cycling_wraps_but_stepping_stops_at_the_ends() -> Result<()> {
        let s = [[800, 900], [1200, 2000], [1600, 1600]];
        for (op, at, want) in [
            (Action::Previous, 0, 0),
            (Action::CycleDown, 0, 2),
            (Action::Next, 2, 2),
            (Action::CycleUp, 2, 0),
            (Action::Next, 1, 2),
        ] {
            assert_eq!(op.select(s[at], &s, 0)?, s[want]);
        }
        assert!(
            !Sensor::new(0xa8)
                .unwrap()
                .accepts(Action::Clutch([30500; 2]))
        );
        Ok(())
    }
    #[test]
    fn software_stage_shortcuts_use_only_valid_rows_and_send_a_single_dpi() -> Result<()> {
        let local = crate::product::StageOptions {
            local: vec![[800; 2], [1600; 2]],
            active: 1,
            ..Default::default()
        };
        let mut endpoints = PRODUCTS
            .keys()
            .copied()
            .filter(|p| super::super::local_stages(*p))
            .collect::<Vec<_>>();
        endpoints.sort_unstable();
        assert_eq!(
            endpoints,
            [0x46, 0x50, 0x53, 0x5c, 0x63, 0x6a, 0x6b, 0x6e, 0x71, 0x74]
        );
        for pid in endpoints {
            let m = Rc::new(RefCell::new(Mouse {
                slot: 1,
                value: [800; 2],
                ..Default::default()
            }));
            let mut l = Link {
                pid,
                io: Box::new(Mock(m.clone(), [0; 90])),
            };
            let sensor = Sensor::new(pid).unwrap();
            assert!(sensor.stages && sensor.table.is_none());
            assert!(sensor.accepts(Action::Next));
            assert!(sensor.target(&mut l, 1, [800; 2], Action::Next).is_err());
            let s = sensor.with_local_table(&local);
            let selected = s.target(&mut l, 1, [800; 2], Action::Next)?;
            assert_eq!(selected, [1600; 2]);
            s.set(&mut l, 1, [800; 2], selected)?;
            assert_eq!(m.borrow().writes, [[0, 6, 64, 6, 64, 0, 0]]);
        }
        Ok(())
    }

    #[test]
    fn a_released_wheel_lease_cannot_execute_queued_dpi_work() -> Result<()> {
        let lease = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trigger = Trigger::Wheel(104.into(), std::sync::Arc::downgrade(&lease), 1, 100);
        assert!(!trigger.pressed()?);
        drop(lease);
        assert!(!trigger.pressed()?);
        Ok(())
    }

    #[test]
    fn wheel_adjustment_clamps_and_preserves_the_live_selector() -> Result<()> {
        let pid = 0xa8;
        let sensor = Sensor::new(pid).unwrap();
        let f = panels::sensitivity(sensor.model).unwrap();
        let low = [f.min as u16; 2];
        assert_eq!(wheel_target(sensor, low, -1, 100)?, low);
        let next = wheel_target(sensor, low, 1, 100)?;
        assert_eq!(next[0], low[0] + 100);
        assert_eq!(wheel_target(sensor, low, 1, 400)?[0], low[0] + 400);
        assert!(wheel_target(sensor, low, 0, 100).is_err());
        let m = Rc::new(RefCell::new(Mouse {
            slot: 2,
            value: low,
            ..Default::default()
        }));
        let mut l = Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        assert!(
            sensor
                .set_if(&mut l, 2, low, next, None, || Ok(false))
                .is_err()
        );
        assert!(m.borrow().writes.is_empty());
        sensor.set_if(&mut l, 2, low, next, None, || Ok(true))?;
        assert_eq!(m.borrow().writes.len(), 1);
        assert_eq!(m.borrow().writes[0][0], 0);
        assert_eq!(m.borrow().value, next);
        Ok(())
    }

    #[test]
    fn a_single_axis_sensor_never_collapses_an_unexpected_split_reading() -> Result<()> {
        let mut checked = 0;
        for sensor in PRODUCTS.keys().filter_map(|pid| Sensor::new(*pid)) {
            let Some(field) = panels::sensitivity(sensor.model).filter(|f| f.xy == Some(false))
            else {
                continue;
            };
            let grid = field.input_step.map(i32::from).unwrap_or(field.step);
            let min = field.min as u16;
            assert!(wheel_target(sensor, [min, min + grid as u16], 1, grid).is_err());
            assert_eq!(wheel_target(sensor, [min; 2], -1, grid)?, [min; 2]);
            assert!(wheel_target(sensor, [min; 2], 17, grid).is_err());
            assert!(wheel_target(sensor, [min; 2], 1, 0).is_err());
            if grid > 1 {
                assert!(wheel_target(sensor, [min; 2], 1, grid - 1).is_err());
            }
            checked += 1;
        }
        assert!(checked > 0);
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn an_unreported_suspend_before_the_dpi_write_revokes_a_dispatched_press() {
        let pid = 0x0065;
        let owner = std::sync::Arc::new(());
        let mouse = Rc::new(RefCell::new(Mouse {
            slot: 1,
            value: [800; 2],
            ..Default::default()
        }));
        let link = Link {
            pid,
            io: Box::new(Mock(mouse.clone(), [0; 90])),
        };
        // Already dispatched. Only the boot clock moved while the device
        // was being read, with the same registration and power generation.
        let at = PressTime::now().before_suspend(Duration::from_secs(3));
        let request = Request {
            sensor: Sensor::new(pid).unwrap(),
            action: Action::Increase,
            trigger: Trigger::Registered(
                104,
                std::sync::Arc::downgrade(&owner),
                DevicePress::Key(at),
            ),
            expected: Some(1),
            expected_key: None,
            power_generation: 0,
        };
        let result = request.apply_on(link, |_| panic!("single press must not poll the OS"));
        assert!(result.is_err());
        let m = mouse.borrow();
        assert_eq!(m.dpi_reads, 2);
        assert!(m.writes.is_empty());
        assert_eq!(m.value, [800; 2]);
    }

    #[test]
    fn a_turret_probe_can_release_a_clutch_or_revoke_a_queued_dpi_step() -> Result<()> {
        let pid = 0x0075;
        let owner = std::sync::Arc::new(());
        for action in [Action::Increase, Action::Clutch([400; 2])] {
            let mouse = Rc::new(RefCell::new(Mouse {
                slot: 1,
                value: [800; 2],
                ..Default::default()
            }));
            let link = crate::pairing::turret::attach(
                Link {
                    pid: 0x0904,
                    io: Box::new(Mock(mouse.clone(), [0; 90])),
                },
                pid,
            )?;
            let request = Request {
                sensor: Sensor::new(pid).unwrap(),
                action,
                trigger: Trigger::Registered(
                    104,
                    std::sync::Arc::downgrade(&owner),
                    DevicePress::Key(PressTime::now()),
                ),
                expected: Some(1),
                expected_key: Some(crate::model::Slot::named(1, "Default")),
                power_generation: 7,
            };
            // One probe on attach, the second at the transport immediately
            // before forwarding a SET. No extra receiver reads are needed.
            let result = request.apply_guarded(
                link,
                |_| Ok(mouse.borrow().probes == 1),
                || {
                    if action == Action::Increase && mouse.borrow().probes == 2 {
                        (false, 8)
                    } else {
                        (false, 7)
                    }
                },
            );
            let m = mouse.borrow();
            assert_eq!(m.probes, 2);
            assert!(
                m.writes.is_empty(),
                "DPI write after the final receiver probe"
            );
            assert_eq!(m.dpi_reads, 2);
            if action == Action::Increase {
                assert_eq!(
                    result.err().unwrap().to_string(),
                    "The sensitivity gesture ended."
                );
            } else {
                let (change, held) = result?;
                assert_eq!(change.dpi, m.value);
                assert!(held.is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn a_power_change_during_the_live_dpi_read_cancels_the_write() {
        use std::sync::Arc;
        let pid = 0xa8;
        let sensor = Sensor::new(pid).unwrap();
        let owner = Arc::new(());
        for power in [(true, 7), (false, 8)] {
            for (action, trigger) in [
                (
                    Action::Increase,
                    Trigger::Registered(
                        104,
                        Arc::downgrade(&owner),
                        DevicePress::Key(PressTime::now()),
                    ),
                ),
                (
                    Action::Clutch([400; 2]),
                    Trigger::Registered(
                        104,
                        Arc::downgrade(&owner),
                        DevicePress::Key(PressTime::now()),
                    ),
                ),
                (Action::OnTheFly, Trigger::Manual([800; 2], [900; 2])),
                (
                    Action::OnTheFly,
                    Trigger::Wheel(104.into(), Default::default(), 1, 100),
                ),
            ] {
                let mouse = Rc::new(RefCell::new(Mouse {
                    slot: 1,
                    value: [800; 2],
                    ..Default::default()
                }));
                let request = Request {
                    sensor,
                    action,
                    trigger,
                    expected: Some(1),
                    expected_key: Some(crate::model::Slot::named(1, "Default")),
                    power_generation: 7,
                };
                let link = Link {
                    pid,
                    io: Box::new(Mock(mouse.clone(), [0; 90])),
                };
                let result = request.apply_guarded(
                    link,
                    |_| Ok(true),
                    || {
                        if mouse.borrow().dpi_reads < 2 {
                            (false, 7)
                        } else {
                            power
                        }
                    },
                );
                assert_eq!(
                    result.err().unwrap().to_string(),
                    "The sensitivity gesture ended."
                );
                let m = mouse.borrow();
                assert_eq!(m.dpi_reads, 2);
                assert!(m.writes.is_empty());
            }
        }
    }

    #[test]
    fn manual_dpi_checks_identity_even_when_slot_name_and_value_match() -> Result<()> {
        let pid = 0xa8;
        let m = Rc::new(RefCell::new(Mouse {
            slot: 2,
            value: [800; 2],
            identity: 1,
            ..Default::default()
        }));
        let key = crate::model::Slot {
            id: 2,
            label: "A".into(),
            identity: Some([1; 16]),
        };
        let request = |reviewed| Request {
            sensor: Sensor::new(pid).unwrap(),
            action: Action::OnTheFly,
            trigger: Trigger::Manual([800; 2], [1200; 2]),
            expected: Some(2),
            expected_key: reviewed,
            power_generation: 0,
        };
        let link = || Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        assert!(request(None).apply_on(link(), Trigger::pressed).is_err());
        for empty in [0, u8::MAX] {
            m.borrow_mut().identity = empty;
            let blank = crate::model::Slot {
                identity: Some([empty; 16]),
                ..key.clone()
            };
            assert!(
                request(Some(blank))
                    .apply_on(link(), Trigger::pressed)
                    .is_err()
            );
        }
        assert!(m.borrow().writes.is_empty());
        m.borrow_mut().identity = 1;
        m.borrow_mut().replace_after_read = Some(2);
        assert!(
            request(Some(key.clone()))
                .apply_on(link(), Trigger::pressed)
                .is_err()
        );
        assert_eq!(m.borrow().identity, 2);
        assert!(
            request(Some(key.clone()))
                .apply_on(link(), Trigger::pressed)
                .is_err()
        );
        // A mismatched held shortcut fails before polling any OS key.
        for (action, trigger) in [
            (Action::Clutch([1200; 2]), Trigger::Key(104)),
            (
                Action::OnTheFly,
                Trigger::Wheel(104.into(), Default::default(), 1, 100),
            ),
        ] {
            let mut r = request(Some(key.clone()));
            r.action = action;
            r.trigger = trigger;
            assert_eq!(
                r.apply_on(link(), |_| panic!("stale trigger"))
                    .err()
                    .unwrap()
                    .to_string(),
                "The active profile changed. Try again."
            );
        }
        assert!(m.borrow().writes.is_empty());
        m.borrow_mut().identity = 1;
        let (change, held) = request(Some(key)).apply_on(link(), Trigger::pressed)?;
        assert_eq!(change.dpi, [1200; 2]);
        assert!(held.is_none());
        assert_eq!(m.borrow().writes, [[0, 4, 176, 4, 176, 0, 0]]);
        Ok(())
    }

    #[test]
    fn single_press_actions_require_the_original_bank_and_registration_but_not_key_down()
    -> Result<()> {
        let pid = 0xa8;
        let sensor = Sensor::new(pid).unwrap();
        let key = crate::model::Slot {
            id: 2,
            label: "A".into(),
            identity: Some([1; 16]),
        };
        for action in [
            Action::Next,
            Action::Previous,
            Action::CycleUp,
            Action::CycleDown,
            Action::Increase,
            Action::Decrease,
        ] {
            let m = Rc::new(RefCell::new(Mouse {
                slot: 2,
                value: [800; 2],
                identity: 1,
                ..Default::default()
            }));
            let link = || Link {
                pid,
                io: Box::new(Mock(m.clone(), [0; 90])),
            };
            let lease = std::sync::Arc::new(());
            let request = |reviewed| Request {
                sensor,
                action,
                trigger: Trigger::Registered(
                    104,
                    std::sync::Arc::downgrade(&lease),
                    DevicePress::Key(PressTime::now()),
                ),
                expected: Some(2),
                expected_key: reviewed,
                power_generation: 0,
            };
            let apply =
                |r: Request| r.apply_on(link(), |_| panic!("single press must not poll the OS"));
            assert!(apply(request(None)).is_err());
            m.borrow_mut().replace_after_preflight = true;
            assert!(apply(request(Some(key.clone()))).is_err());
            assert_eq!(m.borrow().identity, 2);
            assert!(apply(request(Some(key.clone()))).is_err());
            assert!(m.borrow().writes.is_empty());
            m.borrow_mut().identity = 1;
            let queued = request(Some(key.clone()));
            let (change, held) = apply(request(Some(key.clone())))?;
            assert!(held.is_none());
            assert_eq!(change.dpi, m.borrow().value);
            let writes = m.borrow().writes.clone();
            assert_eq!(writes.len(), usize::from(action != Action::Previous));
            drop(lease);
            assert!(apply(queued).is_err());
            assert_eq!(m.borrow().writes, writes);
        }
        Ok(())
    }

    #[test]
    fn unbanked_single_press_needs_no_slot_inventory() -> Result<()> {
        let pid = 0x0065;
        let sensor = Sensor::new(pid).unwrap();
        assert!(!sensor.banked());
        let m = Rc::new(RefCell::new(Mouse {
            slot: 1,
            value: [800; 2],
            ..Default::default()
        }));
        let request = Request {
            sensor,
            action: Action::Increase,
            trigger: Trigger::Key(104),
            expected: Some(1),
            expected_key: None,
            power_generation: 0,
        };
        let link = Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        let (change, held) =
            request.apply_on(link, |_| panic!("single press must not poll the OS"))?;
        assert!(held.is_none());
        assert!(change.dpi[0] > 800);
        assert_eq!(m.borrow().writes.len(), 1);
        Ok(())
    }

    #[test]
    fn linked_clutch_accepts_the_observed_default_on_a_single_slot_mouse() -> Result<()> {
        let pid = 0x0065;
        let sensor = Sensor::new(pid).unwrap();
        assert!(!sensor.banked());
        let m = Rc::new(RefCell::new(Mouse {
            slot: 1,
            value: [800; 2],
            ..Default::default()
        }));
        let request = Request {
            sensor,
            action: Action::Clutch([1200; 2]),
            trigger: Trigger::Focus(
                crate::foreground::Target {
                    app: "test".into(),
                    window: 0,
                },
                Default::default(),
                radio::InputSource {
                    arrival: crate::catalog::units::Unit::new(pid, b"mouse", 1),
                    child: None,
                },
            ),
            expected: Some(1),
            expected_key: Some(crate::model::Slot::named(1, "Default")),
            power_generation: 0,
        };
        let link = Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        let (_, held) = request.apply_on(link, |_| Ok(true))?;
        assert_eq!(m.borrow().value, [1200; 2]);
        assert_eq!(held.unwrap().release()?.dpi, [800; 2]);
        Ok(())
    }

    #[test]
    fn clutch_never_restores_a_value_it_did_not_write() -> Result<()> {
        let pid = 0xa8;
        let m = Rc::new(RefCell::new(Mouse {
            slot: 1,
            value: [800; 2],
            ..Default::default()
        }));
        let request = || Request {
            sensor: Sensor::new(pid).unwrap(),
            action: Action::Clutch([1200; 2]),
            trigger: Trigger::Key(104),
            expected: Some(1),
            expected_key: Some(crate::model::Slot::named(1, "Default")),
            power_generation: 0,
        };
        let link = || Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        // Releasing while the final profile and DPI checks are in progress
        // must not cause a transient write or create a restore obligation.
        let mut held = true;
        let (change, lease) = request().apply_on(link(), |_| Ok(std::mem::take(&mut held)))?;
        assert_eq!(change.dpi, [800; 2]);
        assert!(lease.is_none() && m.borrow().writes.is_empty());
        // Another app can choose exactly the requested clutch value while
        // we're checking. A preflight failure must leave that value alone.
        m.borrow_mut().external_dpi = Some([1200; 2]);
        assert!(request().apply_on(link(), |_| Ok(true)).is_err());
        assert!(m.borrow().writes.is_empty());
        assert_eq!(m.borrow().value, [1200; 2]);
        m.borrow_mut().value = [800; 2];
        let (_, lease) = request().apply_on(link(), |_| Ok(true))?;
        let lease = lease.unwrap();
        assert_eq!(lease.model(), crate::model::NAGA_V2);
        let released = lease.release()?;
        assert_eq!(released.dpi, [800; 2]);
        assert_eq!(
            m.borrow().writes,
            [[0, 4, 176, 4, 176, 0, 0], [0, 3, 32, 3, 32, 0, 0]]
        );

        // A hardware switch can also happen outside the worker. Even a
        // coincidentally identical live DPI must not authorize a restore.
        let (_, lease) = request().apply_on(link(), |_| Ok(true))?;
        m.borrow_mut().slot = 2;
        assert!(lease.unwrap().release().is_err());
        assert_eq!(m.borrow().writes.len(), 3);
        assert_eq!(m.borrow().value, [1200; 2]);
        Ok(())
    }

    #[test]
    fn a_rejected_dpi_change_cannot_claim_a_matching_external_value() -> Result<()> {
        for status in [None, Some(3), Some(4), Some(5)] {
            for clutch in [false, true] {
                let mouse = Rc::new(RefCell::new(Mouse {
                    slot: 1,
                    value: [800; 2],
                    refuse_dpi: status.is_none(),
                    dpi_status: status,
                    ..Default::default()
                }));
                let pid = 0xa8;
                let mut link = Link {
                    pid,
                    io: Box::new(Mock(mouse.clone(), [0; 90])),
                };
                let target = [1200; 2];
                let accepted = if clutch {
                    let request = Request {
                        sensor: Sensor::new(pid).unwrap(),
                        action: Action::Clutch(target),
                        trigger: Trigger::Key(104),
                        expected: Some(1),
                        expected_key: Some(crate::model::Slot::named(1, "Default")),
                        power_generation: 0,
                    };
                    match request.apply_on(link, |_| Ok(true)) {
                        Ok((_, Some(lease))) => {
                            lease.release()?;
                            true
                        }
                        Ok((_, None)) => panic!("Missing clutch"),
                        Err(_) => false,
                    }
                } else if let Ok(change) = LiveDpi::apply(&mut link, 1, target) {
                    change.restore(&mut link)?;
                    true
                } else {
                    false
                };
                // Only the ambiguous timeout can be confirmed by readback.
                assert_eq!(accepted, status == Some(4), "{status:?}, clutch={clutch}");
                let m = mouse.borrow();
                assert_eq!(m.value, if accepted { [800; 2] } else { target });
                assert_eq!(
                    m.writes.len(),
                    usize::from(status.is_some()) + usize::from(accepted)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_local_dpi_restore_cannot_adopt_the_replacement_bank() -> Result<()> {
        let mouse = Rc::new(RefCell::new(Mouse {
            slot: 2,
            identity: 1,
            value: [800; 2],
            ..Default::default()
        }));
        let mut link = Link {
            pid: 0xa8,
            io: Box::new(Mock(mouse.clone(), [0; 90])),
        };
        let change = LiveDpi::apply(&mut link, 2, [1200; 2])?;
        mouse.borrow_mut().identity = 2;
        assert!(change.restore(&mut link).is_err());
        assert!(change.release(&mut link).is_err());
        // A different DPI on another slot must still fail the slot guard.
        // A physical DPI change on the original slot is a normal release.
        mouse.borrow_mut().value = [900; 2];
        mouse.borrow_mut().slot = 1;
        assert!(change.release(&mut link).is_err());
        mouse.borrow_mut().slot = 2;
        mouse.borrow_mut().identity = 1;
        assert!(change.release(&mut link)?.is_none());
        assert_eq!(mouse.borrow().writes, [[0, 4, 176, 4, 176, 0, 0]]);
        mouse.borrow_mut().value = [1200; 2];
        change.restore(&mut link)?;
        assert_eq!(mouse.borrow().value, [800; 2]);
        Ok(())
    }

    #[test]
    fn manual_dpi_changes_pin_the_bank_across_the_final_sensor_read() -> Result<()> {
        for restore in [false, true] {
            let mouse = Rc::new(RefCell::new(Mouse {
                slot: 2,
                identity: 1,
                value: [800; 2],
                ..Default::default()
            }));
            let mut link = Link {
                pid: 0xa8,
                io: Box::new(Mock(mouse.clone(), [0; 90])),
            };
            if restore {
                let change = LiveDpi::apply(&mut link, 2, [1200; 2])?;
                mouse.borrow_mut().replace_after_read = Some(2);
                assert!(change.restore(&mut link).is_err());
                assert_eq!(mouse.borrow().writes, [[0, 4, 176, 4, 176, 0, 0]]);
            } else {
                mouse.borrow_mut().replace_after_preflight = true;
                assert!(LiveDpi::apply(&mut link, 2, [1200; 2]).is_err());
                assert!(mouse.borrow().writes.is_empty());
            }
        }
        Ok(())
    }

    #[test]
    fn clutch_restores_only_the_same_slot_and_live_value() -> Result<()> {
        let pid = 0xa8;
        let m = Rc::new(RefCell::new(Mouse {
            slot: 2,
            value: [2600, 1600],
            ..Default::default()
        }));
        let mut l = Link {
            pid,
            io: Box::new(Mock(m.clone(), [0; 90])),
        };
        let sensor = Sensor::new(pid).unwrap();
        sensor.set(&mut l, 2, [2600, 1600], [800; 2])?;
        m.borrow_mut().slot = 3;
        assert!(sensor.set(&mut l, 2, [800; 2], [2600, 1600]).is_err());
        m.borrow_mut().slot = 2;
        m.borrow_mut().value = [1400; 2];
        assert!(sensor.set(&mut l, 2, [800; 2], [2600, 1600]).is_err());
        m.borrow_mut().value = [800; 2];
        sensor.set(&mut l, 2, [800; 2], [2600, 1600])?;
        assert_eq!(
            m.borrow().writes,
            [[0, 3, 32, 3, 32, 0, 0], [0, 10, 40, 6, 64, 0, 0]]
        );
        Ok(())
    }
}

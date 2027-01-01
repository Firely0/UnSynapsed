//! Resume only the properties this PC actually set and verified. A profile
//! selected for preview, a file import and a device read grant no permission.
//! Brightness and effect have separate lifetimes even on a combined report.
use super::*;
use crate::catalog::units::Unit;
use crate::worker::{KeyRead, profiles::Local};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) enum Value {
    Button(u16, [u8; 32]),
    Stages(Vec<[u16; 2]>, usize),
    Rate(u16),
    Fullscreen(bool, u16, String),
    Threshold(u8),
    Cap(bool, u16),
    Wheel(u8),
    Modes(u8),
    Reel(bool),
    Sensitivity(u8),
    Acceleration(bool),
    Speed(u8),
    Level(u8, bool, u8),
    Effect(u8, Light),
    Display(bool),
    SleepLighting(bool),
    Idle(bool, u8),
    Dimming(bool, usize),
}

impl Value {
    fn button(key: u16, binding: &Binding, sequence: Option<&Sequence>) -> Option<Self> {
        if key as u8 == 1
            || binding.kind == ActionKind::SavedSetting
            || binding.kind.is_macro() != sequence.is_some()
            || binding.kind.is_macro() && binding.value != 0
        {
            return None;
        }
        Some(Self::Button(
            key,
            crate::ui::resume::stamp(&(key, binding, sequence))?,
        ))
    }

    pub(in crate::ui) fn same_property(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Button(a, _), Self::Button(b, _)) => a == b,
            (Self::Level(a, ..), Self::Level(b, ..)) | (Self::Effect(a, _), Self::Effect(b, _)) => {
                a == b
            }
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    fn area(&self) -> Section {
        use Value::*;
        match self {
            Button(..) => Section::Keys,
            Stages(..) | Rate(_) | Fullscreen(..) => Section::Sensor,
            Threshold(_) | Cap(..) => Section::Power,
            Wheel(_) | Modes(_) | Reel(_) | Sensitivity(_) | Acceleration(_) | Speed(_) => {
                Section::Wheel
            }
            Level(..) | Effect(..) | Display(_) | SleepLighting(_) | Idle(..) | Dimming(..) => {
                Section::Lights
            }
        }
    }

    // A missing register is not a default. Restore other verified controls
    // in the same section without depending on the unavailable value.
    pub(in crate::ui) fn readable(&self, s: &Snapshot, p: &Profile, local: bool) -> bool {
        use Value::*;
        let mut f = Fields::default();
        match self {
            Button(..) => return false,
            Stages(..) => f.dpi = true,
            Rate(_) => f.rate = true,
            Fullscreen(..) => f.policy = true,
            Threshold(_) => f.low = true,
            Cap(enabled, _) => {
                f.cap = true;
                if *enabled
                    && (s.hz.is_none()
                        || !s.can_edit(
                            Fields {
                                low: true,
                                ..Default::default()
                            },
                            p,
                        ))
                {
                    return false;
                }
            }
            Wheel(_) => f.mode = true,
            Modes(_) => f.modes = true,
            Reel(_) => f.reel = true,
            Sensitivity(_) => f.sensitivity = true,
            Acceleration(_) => f.accel = true,
            Speed(_) => f.speed = true,
            Level(id, ..) | Effect(id, _) => {
                return if local {
                    s.profile.lights.contains_key(id)
                } else {
                    s.stored_lights.contains_key(id)
                };
            }
            Dimming(..) => return !local || s.native_dim.is_none(),
            Display(_) | SleepLighting(_) | Idle(..) => return true,
        }
        s.can_edit(f, p)
    }

    fn apply(&self, p: &mut Profile, pid: u16) {
        use Value::*;
        match *self {
            Button(..) => {}
            Stages(ref table, active) if active < table.len() && table.len() <= 5 => {
                p.stages.clone_from(table);
                p.active = active;
            }
            Stages(..) => {}
            Rate(hz) => {
                if p.rates(pid)[0] != hz {
                    *p.edit_rate(pid, false) = hz;
                }
            }
            Fullscreen(on, hz, ref games) => {
                p.smart = on;
                if p.rates(pid)[1] != hz {
                    *p.edit_rate(pid, true) = hz;
                }
                p.games.clone_from(games);
            }
            Threshold(v) => p.low = v,
            Cap(on, hz) => {
                p.eco = on;
                p.eco_hz = hz;
            }
            Wheel(v) if v <= 2 => p.mode = v,
            Wheel(_) => {}
            Modes(v) => p.enabled = v,
            Reel(v) => p.reel = v,
            Sensitivity(v) => p.sensitivity = v,
            Acceleration(v) => p.accel = v,
            Speed(v) => p.speed = v,
            Level(id, off, n) => {
                if let Some(l) = p.lights.get_mut(&id) {
                    l.level = n;
                    l.disabled = off;
                }
            }
            Effect(id, next) => {
                if let Some(l) = p.lights.get_mut(&id) {
                    *l = Light {
                        level: l.level,
                        disabled: l.disabled,
                        ..next
                    };
                }
            }
            Display(v) => p.options.display = v,
            SleepLighting(v) => p.options.sleep_off = v,
            Idle(on, n) => {
                p.options.idle = on;
                p.options.minutes = n;
            }
            Dimming(on, n) => {
                p.options.dim = on;
                p.options.percent = n;
            }
        }
    }

    /// A later local-only edit invalidates just its property. Do not replay
    /// a conflicting setting from a previous generation of the same profile.
    fn unchanged(&self, profile: &Profile, pid: u16) -> bool {
        if let Self::Level(id, ..) | Self::Effect(id, _) = self
            && !profile.lights.contains_key(id)
        {
            return false;
        }
        let mut check = profile.clone();
        self.apply(&mut check, pid);
        check == *profile
    }
}

fn difference(
    pid: u16,
    area: Section,
    fields: Fields,
    before: &Profile,
    p: &Profile,
) -> Vec<Value> {
    use Value::*;
    let mut edits = Vec::new();
    match area {
        Section::Sensor => {
            if fields.dpi {
                edits.push(Stages(p.stages.clone(), p.active));
            }
            if fields.rate {
                edits.push(Rate(p.rates(pid)[0]));
            }
            if fields.policy {
                edits.push(Fullscreen(p.smart, p.rates(pid)[1], p.games.clone()));
            }
        }
        Section::Power => {
            // All dedicated mouse connections read sleep from the device.
            // Keep it in explicit exports, never in the startup override.
            if fields.low {
                edits.push(Threshold(p.low));
            }
            if fields.cap {
                edits.push(Cap(p.eco, p.eco_hz));
            }
        }
        Section::Wheel => {
            if fields.mode {
                edits.push(Wheel(p.mode));
            }
            if fields.modes {
                edits.push(Modes(p.enabled));
            }
            if fields.reel {
                edits.push(Reel(p.reel));
            }
            if fields.sensitivity {
                edits.push(Sensitivity(p.sensitivity));
            }
            if fields.accel {
                edits.push(Acceleration(p.accel));
            }
            if fields.speed {
                edits.push(Speed(p.speed));
            }
        }
        Section::Lights => {
            for (&id, &next) in &p.lights {
                if id >= 32 || fields.zones & (1 << id) == 0 {
                    continue;
                }
                let Some(old) = before.lights.get(&id) else {
                    continue;
                };
                if old.level != next.level || old.disabled != next.disabled {
                    edits.push(Level(id, next.disabled, next.level));
                }
                if (Light {
                    level: old.level,
                    disabled: old.disabled,
                    ..next
                }) != *old
                {
                    edits.push(Effect(
                        id,
                        Light {
                            level: 0,
                            disabled: false,
                            ..next
                        },
                    ));
                }
            }
            let (a, b) = (&before.options, &p.options);
            if a.sleep_off != b.sleep_off {
                edits.push(SleepLighting(b.sleep_off));
            }
            if a.display != b.display {
                edits.push(Display(b.display));
            }
            if (a.idle, a.minutes) != (b.idle, b.minutes) {
                edits.push(Idle(b.idle, b.minutes));
            }
            if fields.dim {
                edits.push(Dimming(b.dim, b.percent));
            }
        }
        _ => {}
    }
    edits
}

// A reviewed profile transfer has already verified the complete set, even
// the fields which happened to equal the device defaults. Reopen those
// settings individually. A transfer never approves another macro upload.
fn reviewed_lighting(p: &Profile, stored: bool) -> Vec<Value> {
    let mut edits = Vec::new();
    for (&id, &light) in &p.lights {
        if (id == DOCK_ZONE) != (p.target == Target::Dock) || stored && light.live() {
            continue;
        }
        edits.push(Value::Level(id, light.disabled, light.level));
        edits.push(Value::Effect(
            id,
            Light {
                level: 0,
                disabled: false,
                ..light
            },
        ));
    }
    if p.target == Target::Mouse {
        edits.push(Value::Dimming(p.options.dim, p.options.percent));
    }
    if !stored {
        edits.push(Value::Display(p.options.display));
        edits.push(Value::SleepLighting(p.options.sleep_off));
        edits.push(Value::Idle(p.options.idle, p.options.minutes));
    }
    edits
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Key {
    device: String,
    pid: u16,
    target: Target,
    profile: Option<String>,
    slot: Option<Slot>,
    local: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::ui) struct Saved {
    key: Key,
    edits: Vec<Value>,
}
pub(in crate::ui) type Book = Vec<Saved>;

impl Saved {
    pub(in crate::ui) fn references(&self, target: Target, name: &str) -> bool {
        self.key.target == target && self.key.profile.as_deref() == Some(name)
    }
    pub(in crate::ui) fn follow(&mut self, target: Target, old: &str, new: Option<&str>) -> bool {
        if !self.references(target, old) {
            return true;
        }
        self.key.profile = new.map(str::to_owned);
        new.is_some()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Owner {
    unit: Unit,
    pid: u16,
    target: Target,
    name: Option<String>,
    slot: Option<Slot>,
    local: bool,
}
impl Owner {
    fn key(&self) -> Key {
        // Arrival epochs expire pending work, while the physical identity
        // and underlying bank determine the durable preference.
        Key {
            device: self.unit.folder(),
            pid: self.pid,
            target: self.target,
            profile: self.name.clone(),
            // Only an active local overlay is independent of the stored
            // bank across arrivals. Each queued edit pins its current bank.
            slot: if self.local { None } else { self.slot.clone() },
            local: self.local,
        }
    }
    // A named hardware bank with an erased identifier can be replaced by
    // another bank with the same label and number between connections.
    fn can_replay(&self) -> bool {
        self.local
            || self.target != Target::Mouse
            || self.slot.as_ref().is_some_and(Slot::identifies_bank)
    }
    fn read<'a>(&self, book: &'a Book) -> Option<&'a [Value]> {
        if !self.can_replay() {
            return None;
        }
        let key = self.key();
        book.iter()
            .find(|s| s.key == key)
            .map(|s| s.edits.as_slice())
    }
    fn record(&self, book: &mut Book, changes: Vec<Value>) {
        if changes.is_empty() || !self.can_replay() {
            return;
        }
        let key = self.key();
        if let Some(saved) = book.iter_mut().find(|s| s.key == key) {
            for change in changes {
                saved.edits.retain(|e| !change.same_property(e));
                saved.edits.push(change);
            }
        } else {
            book.push(Saved {
                key,
                edits: changes,
            });
        }
    }
}

// The library is saved before dispatch and may already contain other
// queued or rejected edits. Keep only the verified inputs for this live
// activation. A button digest includes its resolved local macro events.
#[derive(PartialEq, Eq)]
struct LocalInputs {
    dpi: [u16; 2],
    buttons: BTreeMap<u16, [u8; 32]>,
}

impl LocalInputs {
    fn from_ticket(ticket: &Local) -> Option<Self> {
        let p = &ticket.profile;
        let mut buttons = BTreeMap::new();
        for (&key, binding) in &p.maps {
            let name = p.macro_names.get(&key);
            let sequence = if binding.kind.is_macro() && binding.value == 0 {
                let name = name?;
                Some(ticket.macros.iter().find(|m| m.name == *name)?)
            } else {
                None
            };
            buttons.insert(key, resume::stamp(&(binding, name, sequence))?);
        }
        Some(Self {
            dpi: *p.stages.get(p.active)?,
            buttons,
        })
    }
}

enum LocalEdit {
    Dpi([u16; 2]),
    Button(u16, [u8; 32]),
}

pub(in crate::ui) struct ReplyCheck {
    owner: Owner,
    edits: Vec<Value>,
    local: Option<LocalEdit>,
    restoring: bool,
}

impl ReplyCheck {
    /// Compare the exact edited fields, not all the unrelated live settings in
    /// the command. Sleep is saved in a profile but never replayed on startup.
    pub(in crate::ui) fn saved_in(&self, saved: &Profile, sleep: Option<u16>) -> bool {
        !self.restoring
            && saved.target == self.owner.target
            && self.owner.name.as_ref() == Some(&saved.name)
            && (sleep.is_some() || !self.edits.is_empty())
            && sleep.is_none_or(|s| s == saved.sleep)
            && self
                .edits
                .iter()
                .all(|e| e.unchanged(saved, self.owner.pid))
    }
}

#[derive(Default)]
pub(in crate::ui) struct State {
    pub(in crate::ui) pending: Option<ReplyCheck>,
    due: VecDeque<(Owner, Section)>,
    local: Option<(Owner, LocalInputs)>,
}

impl State {
    pub(in crate::ui) fn cancel_replay(&mut self) {
        self.due.clear();
    }

    pub(in crate::ui) fn rename_local_mouse(&mut self, old: &str, new: &str) {
        if let Some((owner, _)) = &mut self.local
            && owner.name.as_deref() == Some(old)
        {
            owner.name = Some(new.to_owned());
        }
    }
}

impl App {
    pub(in crate::ui) fn verified_local_inputs(&mut self, ticket: &Local) {
        self.remembered.local = self
            .hardware
            .arrival(ticket.pid)
            .zip(LocalInputs::from_ticket(ticket))
            .map(|(unit, inputs)| {
                (
                    Owner {
                        unit,
                        pid: ticket.pid,
                        target: Target::Mouse,
                        name: Some(ticket.profile.name.clone()),
                        slot: Some(ticket.from.clone()),
                        local: true,
                    },
                    inputs,
                )
            });
    }

    fn button_sequence(macros: &[Sequence], profile: &Profile, key: u16) -> Option<Sequence> {
        let name = profile.macro_names.get(&key)?;
        macros
            .iter()
            .find(|s| s.name == *name)?
            .playable(macros)
            .ok()
            .map(|s| s.into_owned())
    }

    pub(in crate::ui) fn remember_slot_settings(
        &mut self,
        p: &Profile,
        macros: &[Sequence],
        slot: Slot,
    ) {
        use Value::*;
        let Some(unit) = self.hardware.arrival(self.pid) else {
            return;
        };
        if !self.online
            || p.target != Target::Mouse
            || self.library.mouse_slot(slot.id) != Some(slot.clone())
            || self.library.onboard.get(&slot.id) != Some(&p.name)
        {
            return;
        }
        let owner = Owner {
            unit,
            pid: self.pid,
            target: p.target,
            name: Some(p.name.clone()),
            slot: Some(slot),
            local: false,
        };
        let free = p.enabled & 2 != 0;
        let mut edits = vec![
            Stages(p.stages.clone(), p.active),
            Rate(p.rates(self.pid)[0]),
            Wheel(p.mode),
            Modes(p.enabled),
            Reel(free && p.reel),
            Sensitivity(p.sensitivity),
            Acceleration(free && p.accel),
            Speed(p.speed),
        ];
        edits.extend(reviewed_lighting(p, true));
        // Use the prepared assignments and macro bodies approved for this
        // transfer, including the two optional profile cycle buttons.
        for (&key, binding) in &p.maps {
            if let Some(button) =
                Value::button(key, binding, Self::button_sequence(macros, p, key).as_ref())
            {
                edits.push(button);
            }
        }
        self.save_mouse_settings(|book| owner.record(book, edits));
    }
    pub(in crate::ui) fn remember_dock_settings(&mut self, p: &Profile) {
        if let Some(owner) = self.owner_of(Target::Dock)
            && p.target == Target::Dock
            && owner.name.as_ref() == Some(&p.name)
        {
            self.save_mouse_settings(|book| owner.record(book, reviewed_lighting(p, false)));
        }
    }
    pub(in crate::ui) fn clear_saved_buttons(&mut self, target: Target, name: &str) {
        self.save_mouse_settings(|book| {
            for saved in book {
                if saved.key.target == target && saved.key.profile.as_deref() == Some(name) {
                    saved.edits.retain(|e| !matches!(e, Value::Button(..)));
                }
            }
        });
    }
    pub(in crate::ui) fn follow_mouse_settings(
        &mut self,
        target: Target,
        old: &str,
        new: Option<&str>,
    ) {
        self.save_mouse_settings(|book| {
            book.retain_mut(|saved| saved.follow(target, old, new));
        });
    }
    fn owner_of(&self, target: Target) -> Option<Owner> {
        if !self.online
            || (target == Target::Mouse && self.mouse_preview() && !self.live_mouse())
            || (target == Target::Dock && route(self.pid).paired().is_none())
        {
            return None;
        }
        Some(Owner {
            unit: self.hardware.arrival(self.pid)?,
            pid: self.pid,
            target,
            name: self.editing_profile(target).map(str::to_owned),
            slot: if target == Target::Mouse {
                Some(self.current_mouse_slot()?)
            } else {
                None
            },
            local: target == Target::Mouse && self.live_mouse(),
        })
    }
    pub(in crate::ui) fn mouse_edit(&mut self, job: &Job) -> Option<ReplyCheck> {
        let (owner, edits, local) = match job {
            Job::Edit(pid, _, area, p, fields) if *pid == self.pid => {
                let owner = self.owner_of(p.target)?;
                let edits = difference(*pid, *area, *fields, &self.snap.editor(p.target), p);
                let local = if fields.dpi && owner.local {
                    Some(LocalEdit::Dpi(*p.stages.get(p.active)?))
                } else {
                    None
                };
                (owner, edits, local)
            }
            Job::Assign(a, _) if matches!(a.target, EditTarget::Overlay(_)) => {
                let button = resume::stamp(&(&a.binding, &a.name, &a.local))?;
                (
                    self.owner_of(Target::Mouse)?,
                    Vec::new(),
                    Some(LocalEdit::Button(a.key, button)),
                )
            }
            Job::Assign(a, _) if matches!(a.target, EditTarget::Stored(_)) => {
                let owner = self.owner_of(Target::Mouse)?;
                let name = owner.name.as_ref()?;
                if owner.local || self.library.onboard.get(&owner.slot.as_ref()?.id) != Some(name) {
                    return None;
                }
                let button = Value::button(a.key, &a.binding, a.local.as_ref())?;
                (owner, vec![button], None)
            }
            Job::Apply(Section::Lights, p, _)
                if p.target == Target::Mouse && !self.live_mouse() =>
            {
                (
                    self.owner_of(Target::Mouse)?,
                    reviewed_lighting(p, false),
                    None,
                )
            }
            _ => return None,
        };
        let restoring = matches!(job, Job::Edit(_, _, _, _, fields) if fields.restoring);
        if !restoring {
            // Only the area the user touched supersedes queued work. Sending
            // the first restore must leave the remaining sections armed.
            self.remembered.due.retain(|(o, area)| {
                o.target != owner.target || !edits.iter().any(|e| e.area() == *area)
            });
        }
        Some(ReplyCheck {
            owner,
            edits,
            local,
            restoring,
        })
    }

    pub(in crate::ui) fn confirm_mouse_edit(&mut self, reply: &Reply) {
        let Some(check) = self.remembered.pending.take() else {
            return;
        };
        let Reply::Updated(s, _, _, keys) = reply else {
            if check.restoring {
                self.remembered.due.retain(|(o, _)| *o != check.owner);
            }
            return;
        };
        let owner = check.owner;
        if check.restoring
            || self.owner_of(owner.target).as_ref() != Some(&owner)
            || owner
                .slot
                .as_ref()
                .is_some_and(|k| s.active_key().as_ref() != Some(k))
        {
            return;
        }
        if let Some(edit) = check.local
            && let Some((active, inputs)) = &mut self.remembered.local
            && *active == owner
        {
            match (edit, keys) {
                (LocalEdit::Dpi(dpi), KeyRead::Unchanged) if dpi == s.dpi => inputs.dpi = dpi,
                (LocalEdit::Button(key, digest), KeyRead::Assigned { key: actual, .. })
                    if key == *actual =>
                {
                    inputs.buttons.insert(key, digest);
                }
                _ => return,
            }
            if let Some(name) = owner.name.as_deref()
                && let Ok(ticket) = self.local_mouse_request(name)
                && let Some((_, verified)) = &self.remembered.local
                && verified.dpi == s.dpi
                && LocalInputs::from_ticket(&ticket).as_ref() == Some(verified)
            {
                self.remember_local_mouse(&ticket);
            }
        }
        if check.edits.is_empty() {
            return;
        }
        self.save_mouse_settings(|book| owner.record(book, check.edits));
    }

    pub(in crate::ui) fn queue_settings(&mut self, target: Target) {
        self.remembered.due.retain(|(o, _)| o.target != target);
        let Some(o) = self.owner_of(target) else {
            return;
        };
        let Some(changes) = o.read(self.mouse_settings()) else {
            return;
        };
        let areas = [
            Section::Sensor,
            Section::Power,
            Section::Wheel,
            Section::Lights,
            Section::Keys,
        ]
        .into_iter()
        .filter(|a| changes.iter().any(|e| e.area() == *a))
        .collect::<Vec<_>>();
        self.remembered
            .due
            .extend(areas.into_iter().map(|area| (o.clone(), area)));
    }

    fn restored_edit(&self, o: &Owner, area: Section, book: &Book) -> Option<Edit> {
        self.inspect_restored_edit(o, area, book, |_| {})
    }

    /// A matching value can already be on the device. Keep the approval
    /// visible in that case even though no write is currently needed.
    fn inspect_restored_edit(
        &self,
        o: &Owner,
        area: Section,
        book: &Book,
        mut approved: impl FnMut(&Value),
    ) -> Option<Edit> {
        if self.owner_of(o.target).as_ref() != Some(o)
            || area == Section::Lights && self.hardware.lighting_paused(route(self.pid).pid)
        {
            return None;
        }
        let saved = o.read(book)?;
        let named = if let Some(name) = &o.name {
            Some(
                self.library
                    .profiles
                    .iter()
                    .find(|p| p.target == o.target && p.name == *name)?,
            )
        } else {
            None
        };
        let mut before = self.snap.editor(o.target);
        if o.local {
            // Activation has already selected the live DPI. The underlying
            // slot's table and its original polling bank must stay intact.
            before.active = self.p.active;
            before.stages.clone_from(&self.p.stages);
        }
        let mut after = before.clone();
        for change in saved.iter().filter(|e| e.area() == area) {
            if o.local && matches!(change, Value::Stages(..)) {
                continue;
            }
            if change.readable(&self.snap, &before, o.local)
                && named.is_none_or(|profile| change.unchanged(profile, o.pid))
            {
                // The editor can already show this PC's desktop rate while
                // the other computer's value is still in the physical bank.
                // Conversely a matching bank can have a lower temporary rate.
                if let Value::Rate(wanted) = *change
                    && matches!(self.edit_target(o.target), Some(EditTarget::Stored(_)))
                    && route(o.pid)
                        .via(self.hardware.radios.get(&o.pid).copied())
                        .receiver_polling()
                {
                    let Some((live, bank)) = self.snap.hz.zip(self.snap.stored_hz) else {
                        continue;
                    };
                    *before.edit_rate(o.pid, false) =
                        if bank != wanted || before.smart || before.eco {
                            bank
                        } else {
                            live
                        };
                }
                approved(change);
                change.apply(&mut after, o.pid);
            }
        }
        if area == Section::Lights {
            for (id, wanted) in &mut after.lights {
                if let Some(old) = before.lights.get(id)
                    && wanted.matches_device(old)
                {
                    *wanted = *old;
                }
            }
        }
        let edit = Edit {
            rate_due: None,
            pid: o.pid,
            target: self.edit_target(o.target),
            area,
            before,
            after,
        };
        edit.changed().then_some(edit)
    }

    fn restored_buttons(&self, owner: &Owner, book: &Book) -> Option<Job> {
        if owner.local
            || owner.target != Target::Mouse
            || self.owner_of(owner.target).as_ref() != Some(owner)
        {
            return None;
        }
        let slot = owner.slot.as_ref()?;
        let name = owner.name.as_ref()?;
        if self.library.onboard.get(&slot.id) != Some(name)
            || self.library.mouse_slot(slot.id).as_ref() != Some(slot)
            || self.edit_target(owner.target) != Some(EditTarget::Stored(slot.clone()))
        {
            return None;
        }
        let source = self
            .library
            .profiles
            .iter()
            .find(|p| p.target == Target::Mouse && p.name == *name)?;
        let mut profile = Box::<Profile>::default();
        let mut macros = std::collections::BTreeMap::new();
        for saved in owner.read(book)? {
            let Value::Button(key, _) = saved else {
                continue;
            };
            let Some(binding) = source.maps.get(key) else {
                continue;
            };
            let sequence = Self::button_sequence(&self.library.macros, source, *key);
            if Value::button(*key, binding, sequence.as_ref()).as_ref() != Some(saved) {
                continue;
            }
            profile.maps.insert(*key, binding.clone());
            if let Some(sequence) = sequence {
                profile.macro_names.insert(*key, sequence.name.clone());
                macros.insert(sequence.name.clone(), sequence);
            }
        }
        (!profile.maps.is_empty()).then(|| {
            Job::RestoreKeys(
                owner.pid,
                slot.clone(),
                profile,
                macros.into_values().collect(),
            )
        })
    }

    pub(in crate::ui) fn mouse_restore_review(&self, target: Target) -> (Vec<Value>, usize) {
        let Some(owner) = self.owner_of(target).filter(|_| {
            !self.stopped
                && self.load_error.is_none()
                && !(target == Target::Mouse && self.game_owns_profile(self.pid))
        }) else {
            return (Vec::new(), 0);
        };
        let book = self.mouse_settings();
        let mut values = Vec::new();
        for area in [
            Section::Sensor,
            Section::Power,
            Section::Wheel,
            Section::Lights,
        ] {
            self.inspect_restored_edit(&owner, area, book, |v| values.push(v.clone()));
        }
        let buttons = match self.restored_buttons(&owner, book) {
            Some(Job::RestoreKeys(_, _, p, _)) => p.maps.len(),
            _ => 0,
        };
        (values, buttons)
    }

    pub(in crate::ui) fn poll_mouse_settings(&mut self, ctx: &Context) {
        if self.remembered.due.is_empty()
            || !self.ready()
            || self.stopped
            || self.closing
            || self.load_error.is_some()
            || self.welcome.is_some()
            || self.confirmation.is_some()
            || self.switching_busy()
            || self.resume.waiting(self.pid)
            || self.import_modal()
            || self.pair.busy()
            || self.recorder.is_some()
            || self.onboard.is_some()
            || self.assignment_pending()
            || self.writes.in_progress()
            || self.writes.gesture_open(ctx)
        {
            return;
        }
        while let Some((owner, area)) = self.remembered.due.pop_front() {
            if self.game_owns_profile(owner.pid) && owner.target == Target::Mouse {
                continue;
            }
            if area == Section::Keys {
                if let Some(job) = self.restored_buttons(&owner, self.mouse_settings()) {
                    self.send(job);
                    return;
                }
                continue;
            }
            let Some(edit) = self.restored_edit(&owner, area, self.mouse_settings()) else {
                continue;
            };
            match edit.job(&self.snap) {
                Ok(Job::Edit(pid, target, a, p, mut fields)) => {
                    fields.restoring = true;
                    self.send(Job::Edit(pid, target, a, p, fields));
                    return;
                }
                Ok(_) => unreachable!(),
                Err(e) => self.msg = format!("Could not restore settings. {e:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests;

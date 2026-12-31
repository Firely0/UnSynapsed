//! Only controls the user edited can schedule device writes. A saved profile,
//! initial read or late device reply is never itself a request to write.
use super::*;
use crate::{
    device::{EditTarget, Fields},
    worker::Assignment,
};
use std::collections::VecDeque;
#[cfg(test)]
mod reconnect_workflows;
pub(super) mod remember;

#[derive(Default)]
pub(super) struct Writes {
    waiting: VecDeque<Pending>,
}

// Named profiles are saved independently of the HID queue. A busy worker,
// disconnect or failed hardware command must not discard the user's edits.
#[derive(Default)]
pub(super) struct ProfileEdits(Vec<Edit>);

enum Pending {
    Controls(Box<Edit>),
    Button(Box<Assignment>),
}

#[derive(Clone)]
struct Edit {
    pid: u16,
    target: Option<EditTarget>,
    area: Section,
    before: Profile,
    after: Profile,
    rate_due: Option<std::time::Instant>,
}

pub(super) struct Frame {
    area: Section,
    mouse: Profile,
    dock: Option<Profile>,
}

impl Frame {
    pub(super) fn begin(app: &App, ctx: &Context) -> Option<Self> {
        if app.confirmation.is_some()
            || app.import_modal()
            || app.updates.modal()
            || !ctx.input(|i| {
                i.pointer.primary_down()
                    || i.pointer.primary_released()
                    || i.events.iter().any(|e| {
                        matches!(
                            e,
                            Event::Key { .. }
                                | Event::Text(_)
                                | Event::Paste(_)
                                | Event::Cut
                                | Event::Ime(_)
                        )
                    })
            })
        {
            return None;
        }
        let area = match app.page {
            Screen::Performance | Screen::LinkedDevices | Screen::Games => Section::Sensor,
            Screen::Lighting | Screen::DockLighting => Section::Lights,
            Screen::Power => Section::Power,
            Screen::Customize | Screen::Scrolling => Section::Wheel,
            _ => return None,
        };
        Some(Self {
            area,
            mouse: app.p.clone(),
            dock: (area == Section::Lights).then(|| app.desk.dock.clone()),
        })
    }

    pub(super) fn finish(self, app: &mut App) {
        app.queue_edit(self.area, self.mouse);
        if let Some(dock) = self.dock {
            app.queue_edit(Section::Lights, dock);
        }
    }
}

impl Edit {
    fn rate_changed(&self) -> bool {
        self.area == Section::Sensor
            && (self.before.rates(self.pid) != self.after.rates(self.pid)
                || self.before.smart != self.after.smart)
    }
    fn changed(&self) -> bool {
        let (a, b) = (&self.before, &self.after);
        match self.area {
            Section::Sensor => {
                a.stages != b.stages
                    || a.active != b.active
                    || a.rates(self.pid) != b.rates(self.pid)
                    || a.smart != b.smart
                    || a.games != b.games
            }
            Section::Power => {
                (a.sleep, a.low, a.eco, a.eco_hz) != (b.sleep, b.low, b.eco, b.eco_hz)
            }
            Section::Wheel => {
                (a.enabled, a.mode, a.reel, a.sensitivity, a.accel, a.speed)
                    != (b.enabled, b.mode, b.reel, b.sensitivity, b.accel, b.speed)
            }
            Section::Lights => a.lights != b.lights || a.options != b.options,
            _ => false,
        }
    }

    // Rebase the user's changes on the latest verified state. Other values
    // displayed by a loaded profile may never have been applied to this slot.
    fn job(self, snap: &Snapshot) -> anyhow::Result<Job> {
        let target = self.target.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Refresh the mouse to identify the active onboard profile.")
        })?;
        anyhow::ensure!(
            target.slot() != 0
                && target.slot() == snap.slot
                && !matches!(target, EditTarget::Stored(key) | EditTarget::Overlay(key) if snap.active_key().as_ref() != Some(key)),
            "Refresh the device before changing this setting."
        );
        let mut p = snap.editor(self.after.target);
        if matches!(target, EditTarget::Overlay(_)) && self.area == Section::Sensor {
            p.stages.clone_from(&self.before.stages);
            p.active = self.before.active;
        }
        let fields = self.merge(&mut p, Some(snap))?;
        anyhow::ensure!(
            matches!(target, EditTarget::Overlay(_)) && fields.dpi || snap.can_edit(fields, &p),
            "Refresh the device before changing this setting."
        );
        Ok(Job::Edit(
            self.pid,
            target.clone(),
            self.area,
            Box::new(p),
            fields,
        ))
    }

    // The same gesture can be based on live data or a saved preview. Patch
    // just the edited fields into each destination, preserving its other values.
    fn merge(&self, p: &mut Profile, live: Option<&Snapshot>) -> anyhow::Result<Fields> {
        let (a, b, pid) = (&self.before, &self.after, self.pid);
        let mut fields = Fields::default();
        match self.area {
            Section::Sensor => {
                fields.dpi = a.stages != b.stages || a.active != b.active;
                if live.is_none() {
                    if a.disabled_stages != b.disabled_stages
                        || a.disabled_active != b.disabled_active
                    {
                        p.disabled_stages.clone_from(&b.disabled_stages);
                        p.disabled_active = b.disabled_active;
                    }
                    if a.split_xy != b.split_xy {
                        p.split_xy.clone_from(&b.split_xy);
                    }
                }
                if fields.dpi {
                    let mismatch = "The saved DPI stages differ from the mouse. Edit On mouse or choose Write all settings to replace the whole table.";
                    if a.stages.len() != b.stages.len()
                        || (live.is_none() && p.stages.len() != b.stages.len())
                    {
                        anyhow::ensure!(
                            live.is_none() || (p.stages == a.stages && p.active == a.active),
                            "{mismatch}"
                        );
                        p.stages.clone_from(&b.stages);
                        p.active = b.active;
                        if live.is_none() {
                            p.split_xy.clone_from(&b.split_xy);
                            p.disabled_stages.clone_from(&b.disabled_stages);
                            p.disabled_active = b.disabled_active;
                        }
                    } else {
                        for (i, (old, new)) in a.stages.iter().zip(&b.stages).enumerate() {
                            if old == new {
                                continue;
                            }
                            let live = p
                                .stages
                                .get_mut(i)
                                .ok_or_else(|| anyhow::anyhow!(mismatch))?;
                            for axis in 0..2 {
                                if old[axis] != new[axis] {
                                    live[axis] = new[axis];
                                }
                            }
                        }
                        if a.active != b.active {
                            anyhow::ensure!(b.active < p.stages.len(), "{mismatch}");
                            p.active = b.active;
                        }
                    }
                }
                let [base, game] = b.rates(pid);
                let old = a.rates(pid);
                fields.rate = old[0] != base;
                fields.policy = old[1] != game || a.smart != b.smart || a.games != b.games;
                if fields.rate {
                    fields.stored_hz = live.and_then(|snapshot| snapshot.stored_hz);
                    *p.edit_rate(pid, false) = base;
                }
                if old[1] != game || (live.is_some() && a.smart != b.smart) {
                    *p.edit_rate(pid, true) = game;
                }
                if a.smart != b.smart {
                    p.smart = b.smart;
                }
                if a.games != b.games || (live.is_some() && a.smart != b.smart) {
                    p.games.clone_from(&b.games);
                }
            }
            Section::Power => {
                fields.sleep = a.sleep != b.sleep;
                fields.low = a.low != b.low;
                fields.cap = a.eco != b.eco || a.eco_hz != b.eco_hz || (fields.low && p.eco);
                if fields.sleep {
                    p.sleep = b.sleep;
                }
                if fields.low {
                    p.low = b.low;
                }
                if a.eco != b.eco {
                    p.eco = b.eco;
                }
                if a.eco_hz != b.eco_hz || (live.is_some() && a.eco != b.eco) {
                    p.eco_hz = b.eco_hz;
                }
            }
            Section::Wheel => {
                fields.modes = a.enabled != b.enabled;
                fields.mode = a.mode != b.mode || fields.modes && b.enabled & (1 << p.mode) == 0;
                fields.reel = a.reel != b.reel || (a.enabled ^ b.enabled) & 2 != 0;
                fields.accel = a.accel != b.accel || (a.enabled ^ b.enabled) & 2 != 0;
                fields.sensitivity = a.sensitivity != b.sensitivity;
                fields.speed = a.speed != b.speed;
                if fields.mode {
                    p.mode = b.mode;
                    if live.is_none() {
                        p.enabled |= 1 << b.mode;
                    }
                }
                if fields.modes {
                    p.enabled = b.enabled;
                }
                if a.reel != b.reel || (live.is_some() && fields.reel) {
                    p.reel = b.reel;
                }
                if fields.sensitivity {
                    p.sensitivity = b.sensitivity;
                }
                if a.accel != b.accel || (live.is_some() && fields.accel) {
                    p.accel = b.accel;
                }
                if fields.speed {
                    p.speed = b.speed;
                }
            }
            Section::Lights => {
                if let Some(snap) = live {
                    let mut baseline = [(0, Light::default()); 4];
                    let source = if matches!(self.target, Some(EditTarget::Overlay(_))) {
                        &snap.profile.lights
                    } else {
                        &snap.stored_lights
                    };
                    for (entry, (&id, &light)) in baseline.iter_mut().zip(source) {
                        *entry = (id, light);
                    }
                    fields.baseline = Some(baseline);
                    fields.native_dim = snap.native_dim;
                }
                fields.dim =
                    a.options.dim != b.options.dim || a.options.percent != b.options.percent;
                for (&id, light) in &b.lights {
                    if a.lights.get(&id) == Some(light) {
                        continue;
                    }
                    fields.zones |= 1u32
                        .checked_shl(id.into())
                        .ok_or_else(|| anyhow::anyhow!("Invalid lighting zone"))?;
                    let current = if live.is_some() {
                        p.lights.get_mut(&id).ok_or_else(||
                            anyhow::anyhow!("Lighting zone {id} could not be read. The edit stays local. Refresh the device or confirm a lighting replacement in the device menu."))?
                    } else {
                        p.lights.entry(id).or_insert(*light)
                    };
                    if let Some(old) = a.lights.get(&id) {
                        if old.level != light.level {
                            current.level = light.level;
                        }
                        if old.disabled != light.disabled {
                            current.disabled = light.disabled;
                        }
                        let next = Light {
                            level: current.level,
                            disabled: current.disabled,
                            ..*light
                        };
                        if next
                            != (Light {
                                level: current.level,
                                disabled: current.disabled,
                                ..*old
                            })
                        {
                            *current = next;
                        }
                    } else {
                        *current = *light;
                    }
                }
                fields.display = a.options.display != b.options.display;
                fields.sleep_off = a.options.sleep_off != b.options.sleep_off;
                if fields.sleep_off {
                    p.options.sleep_off = b.options.sleep_off;
                }
                fields.idle =
                    a.options.idle != b.options.idle || a.options.minutes != b.options.minutes;
                if fields.display {
                    p.options.display = b.options.display;
                }
                if a.options.idle != b.options.idle {
                    p.options.idle = b.options.idle;
                }
                if a.options.minutes != b.options.minutes
                    || (live.is_some() && a.options.idle != b.options.idle)
                {
                    p.options.minutes = b.options.minutes;
                }
                if a.options.dim != b.options.dim {
                    p.options.dim = b.options.dim;
                }
                if a.options.percent != b.options.percent
                    || (live.is_some() && a.options.dim != b.options.dim)
                {
                    p.options.percent = b.options.percent;
                }
            }
            _ => anyhow::bail!("Use explicit confirmation to write a full profile."),
        }
        Ok(fields)
    }
}

impl ProfileEdits {
    /// Show only the fields that the queued save would merge. The editor
    /// may display other device values over an older named profile.
    pub(super) fn pending_copy(&self, saved: &Profile) -> Option<Profile> {
        let mut preview = None;
        for edit in self
            .0
            .iter()
            .filter(|e| e.after.target == saved.target && e.after.name == saved.name)
        {
            edit.merge(preview.get_or_insert_with(|| saved.clone()), None)
                .ok()?;
        }
        preview
    }

    fn stage(&mut self, edit: &Edit, name: &str) {
        let (a, b) = (&edit.before, &edit.after);
        let local_dpi = edit.area == Section::Sensor
            && (a.disabled_stages != b.disabled_stages
                || a.disabled_active != b.disabled_active
                || a.split_xy != b.split_xy);
        if !edit.changed() && !local_dpi {
            return;
        }
        let mut named = edit.clone();
        name.clone_into(&mut named.before.name);
        name.clone_into(&mut named.after.name);
        if let Some(last) = self.0.iter_mut().rev().find(|e| e.after.target == b.target)
            && last.pid == named.pid
            && last.area == named.area
            && last.after == named.before
        {
            last.after = named.after;
        } else {
            self.0.push(named);
        }
    }

    fn apply(self, library: &mut Library) -> anyhow::Result<()> {
        for edit in self.0 {
            let p = library.named_editor_mut(edit.after.target, &edit.after.name)?;
            edit.merge(p, None)?;
        }
        Ok(())
    }
}

impl Writes {
    pub(super) fn cancel_lighting(&mut self) {
        self.waiting.retain(
            |item| !matches!(item, Pending::Controls(edit) if edit.area == Section::Lights),
        );
    }
    pub(super) fn in_progress(&self) -> bool {
        !self.waiting.is_empty()
    }
    pub(super) fn cancel_target(&mut self, target: Target) {
        self.waiting.retain(|item| match item {
            Pending::Controls(edit) => edit.after.target != target,
            Pending::Button(_) => target != Target::Mouse,
        });
    }

    fn gesture_open(&self, ctx: &Context) -> bool {
        ctx.input(|i| i.pointer.primary_down()) || ctx.dragged_id().is_some()
            || (ctx.egui_wants_keyboard_input() && self.waiting.iter().any(|pending|
                matches!(pending,Pending::Controls(e) if e.after.games != e.before.games)))
    }

    fn push(&mut self, mut edit: Edit) {
        if !edit.changed() {
            return;
        }
        if edit.rate_changed() {
            edit.rate_due = Some(std::time::Instant::now() + super::polling_edit::DELAY);
        }
        if let Some(Pending::Controls(last)) = self.waiting.back_mut()
            && last.pid == edit.pid
            && last.target == edit.target
            && last.area == edit.area
            && last.after == edit.before
        {
            last.after = edit.after;
            last.rate_due = if last.rate_changed() {
                edit.rate_due.or(last.rate_due)
            } else {
                None
            };
            if !last.changed() {
                self.waiting.pop_back();
            }
            return;
        }
        self.waiting.push_back(Pending::Controls(Box::new(edit)));
    }
}

impl App {
    // Clicking the selected desktop rate is intentional. The live selector
    // and the profile can differ, even if the highlighted option is right.
    pub(super) fn reselect_rate(&mut self) {
        if !self.ready()
            || self.writes.in_progress()
            || self.confirmation.is_some()
            || self.mouse_preview()
            || self.switching_busy()
            || self.snap.hz.is_none()
        {
            return;
        }
        let Some(EditTarget::Stored(key)) = self.edit_target(Target::Mouse) else {
            return;
        };
        let hz = self.p.rates(self.pid)[0];
        if !self.mouse_rates().contains(&hz)
            || self.snap.stored_hz.is_none()
            || (self.snap.hz == Some(hz)
                && self.snap.stored_hz == Some(hz)
                && !(self.pid == DOCK && hz == 8000))
        {
            return;
        }
        let mut p = self.snap.editor(Target::Mouse);
        *p.edit_rate(self.pid, false) = hz;
        self.send(Job::Edit(
            self.pid,
            EditTarget::Stored(key),
            Section::Sensor,
            Box::new(p),
            Fields {
                rate: true,
                reselect: true,
                stored_hz: self.snap.stored_hz,
                ..Fields::default()
            },
        ));
    }

    // On mouse edits belong to the active hardware profile, including slots
    // created on another computer. A separate local draft has no such link.
    fn edit_target(&self, target: Target) -> Option<EditTarget> {
        if target == Target::Mouse && self.live_mouse() {
            return self.snap.active_key().map(EditTarget::Overlay);
        }
        if target == Target::Mouse
            && (self.editing_profile(target).is_none() || self.linked_mouse())
        {
            self.snap.active_key().map(EditTarget::Stored)
        } else {
            Some(EditTarget::Live(self.snap.slot))
        }
    }

    pub(super) fn current_assignment(&self, request: &Assignment) -> bool {
        self.online
            && (!self.mouse_preview() || self.live_mouse())
            && self.edit_target(Target::Mouse).as_ref() == Some(&request.target)
            && request.pid == self.pid
            && request.target.slot() != 0
            && self.p.maps.get(&request.key) == Some(&request.binding)
            && self.p.macro_names.get(&request.key) == request.name.as_ref()
            && request.local.as_ref().is_none_or(|local| {
                self.library
                    .macros
                    .iter()
                    .find(|m| m.name == local.name)
                    .is_some_and(|m| {
                        m.playable(&self.library.macros)
                            .is_ok_and(|current| current.as_ref() == local)
                    })
            })
    }

    pub(super) fn queue_edit(&mut self, area: Section, before: Profile) {
        if area == Section::Lights && self.hardware.lighting_paused(route(self.pid).pid) {
            return;
        }
        let after = if before.target == Target::Dock {
            &self.desk.dock
        } else {
            &self.p
        };
        if before.target != after.target || before.name != after.name || before == *after {
            return;
        }
        let mut edit = Edit {
            pid: self.pid,
            target: self.edit_target(before.target),
            area,
            before,
            after: after.clone(),
            rate_due: None,
        };
        if let Some(name) = self.editing_profile(edit.after.target).map(str::to_owned) {
            self.profile_edits.stage(&edit, &name);
        }
        // A brightness gesture on a zone missing from the draft can be
        // based on the verified device read instead. Capture that baseline
        // now, not when the queued write eventually runs. This keeps later
        // readback of unrelated colors/effects from being overwritten.
        // Leave local profile saving and explicit effect replacements intact.
        if area == Section::Lights
            && self.online
            && edit.after.target == Target::Mouse
            && !self.mouse_preview()
        {
            for (&id, light) in &edit.after.lights {
                if let Some(old) = self.snap.profile.lights.get(&id)
                    && !edit.before.lights.contains_key(&id)
                    && (light.level != old.level || light.disabled != old.disabled)
                    && (Light {
                        level: old.level,
                        disabled: old.disabled,
                        ..*light
                    }) == *old
                {
                    edit.before.lights.insert(id, *old);
                }
            }
        }
        if self.online && edit.after.target == Target::Mouse && self.live_mouse() {
            let receiver = route(self.pid)
                .via(self.hardware.radios.get(&self.pid).copied())
                .receiver_polling();
            let can_overlay = match area {
                Section::Sensor => {
                    (edit.before.rates(self.pid) == edit.after.rates(self.pid)
                        && edit.before.smart == edit.after.smart
                        && edit.before.games == edit.after.games)
                        || receiver
                }
                Section::Wheel => true,
                Section::Power => !edit.after.eco || receiver,
                Section::Lights => {
                    self.snap.native_dim.is_none()
                        || (edit.before.options.dim, edit.before.options.percent)
                            == (edit.after.options.dim, edit.after.options.percent)
                }
                _ => false,
            };
            if can_overlay {
                self.writes.push(edit);
            }
        } else if self.online && edit.after.target == Target::Mouse && self.mouse_preview() {
            self.msg = "Editing locally. Use Onboard profiles to update the stored copy.".into();
        } else if self.online {
            self.writes.push(edit);
        }
    }

    pub(super) fn save_profile_edits(&mut self) -> bool {
        if self.profile_edits.0.is_empty() {
            return true;
        }
        let mut next = self.library.clone();
        let changes = std::mem::take(&mut self.profile_edits);
        let visible = changes
            .0
            .last()
            .filter(|edit| {
                edit.pid == self.pid
                    && self.editing_profile(edit.after.target) == Some(&edit.after.name)
            })
            .map(|edit| edit.after.target);
        let result = changes.apply(&mut next).and_then(|()| {
            if next == self.library {
                Ok(())
            } else {
                self.commit_library(next)
            }
        });
        if let Err(error) = result {
            self.writes = Writes::default();
            self.info(format!("Could not save profile changes. {error:#}"));
            return false;
        }
        if let Some(target) = visible {
            self.saved_mouse_draft(target);
            if !self.writes.in_progress() {
                self.msg = if target == Target::Mouse {
                    "Saved locally. The current onboard slot is unchanged."
                } else {
                    "Saved on this computer"
                }
                .into();
            }
        }
        true
    }

    pub(super) fn queue_button(&mut self, key: u16) -> anyhow::Result<()> {
        if self.mouse_preview() && !self.live_mouse() {
            self.msg = "Saved locally. Use Onboard profiles to update the stored copy.".into();
            return Ok(());
        }
        let Some(binding) = self.p.maps.get(&key) else {
            return Ok(());
        };
        let name = self.p.macro_names.get(&key).cloned();
        let local = if binding.kind.is_macro() && binding.value == 0 {
            let m = self
                .library
                .macros
                .iter()
                .find(|m| Some(&m.name) == name.as_ref())
                .ok_or_else(|| anyhow::anyhow!("Local macro unavailable."))?;
            Some(m.playable(&self.library.macros)?.into_owned())
        } else {
            None
        };
        let target = self.edit_target(Target::Mouse).ok_or_else(|| {
            anyhow::anyhow!("Refresh the mouse to identify the active onboard profile.")
        })?;
        self.writes
            .waiting
            .retain(|p| !matches!(p,Pending::Button(a) if a.key==key));
        self.writes
            .waiting
            .push_back(Pending::Button(Box::new(Assignment {
                target,
                pid: self.pid,
                key,
                binding: binding.clone(),
                name,
                local,
            })));
        Ok(())
    }

    pub(super) fn flush_edits(&mut self, ctx: &Context) {
        if self.writes.gesture_open(ctx)
            || !self.save_profile_edits()
            || self.writes.waiting.is_empty()
        {
            return;
        }
        if !self.online || self.closing {
            self.writes = Writes::default();
            return;
        }
        if self.hardware.inventory_failed() && (self.close_after_edits || self.exit_after_io) {
            // Local changes were saved above. An outage must not strand an
            // exit request behind a write we cannot safely dispatch.
            self.writes = Writes::default();
            self.close_after_edits = false;
            self.exit_after_io = false;
            self.info(trf!(
                "Device update cancelled. {0}",
                tr("Device unavailable. Reconnect it and refresh.")
            ));
            return;
        }
        if !self.ready() || self.confirmation.is_some() || self.desk.message.is_some() {
            return;
        }
        if let Some(Pending::Controls(edit)) = self.writes.waiting.front()
            && let Some(due) = edit.rate_due
        {
            let delay = due.saturating_duration_since(std::time::Instant::now());
            if !delay.is_zero() {
                ctx.request_repaint_after(delay);
                return;
            }
        }
        let Some(item) = self.writes.waiting.pop_front() else {
            return;
        };
        let job = match item {
            Pending::Controls(edit)
                if edit.pid == self.pid && edit.target == self.edit_target(edit.after.target) =>
            {
                edit.job(&self.snap)
            }
            Pending::Button(req) if self.current_assignment(&req) => Ok(Job::Assign(req, false)),
            _ => Err(anyhow::anyhow!(
                "The profile or connection changed. Check the assignment again."
            )),
        };
        match job {
            Ok(job) => self.send(job),
            Err(e) => {
                self.writes = Writes::default();
                self.info(format!("Device update cancelled. {e:#}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_of_existing_unlinked_slots_pin_the_profile_seen_before_the_gesture() {
        let mut app = connected(&Context::default());
        for slot in [1, 3] {
            app.snap.slot = slot;
            app.snap.named_slot = (slot > 1).then(|| Slot {
                id: slot,
                label: "Imported".into(),
                identity: Some([4; 16]),
            });
            app.show_device_settings();
            assert!(app.editing_profile(Target::Mouse).is_none());
            let key = app.snap.active_key().unwrap();
            app.p.maps.insert(65, Binding::default());
            app.queue_button(65).unwrap();
            let Some(Pending::Button(request)) = app.writes.waiting.pop_front() else {
                panic!()
            };
            assert_eq!(request.target, EditTarget::Stored(key.clone()));
            assert!(app.current_assignment(&request));
            let before = app.p.clone();
            app.p.mode = 1;
            app.queue_edit(Section::Wheel, before);
            let Some(Pending::Controls(edit)) = app.writes.waiting.pop_front() else {
                panic!()
            };
            assert_eq!(edit.target, Some(EditTarget::Stored(key)));
            if slot > 1 {
                app.snap.named_slot.as_mut().unwrap().identity = Some([5; 16]);
                assert!(!app.current_assignment(&request));
                assert!(edit.job(&app.snap).is_err());
                app.snap.named_slot = None;
                assert!(app.queue_button(65).is_err());
            }
        }
        assert!(app.writes.waiting.is_empty());
        assert!(app.profile_edits.0.is_empty());
    }

    #[test]
    fn legacy_live_labels_cannot_escape_a_local_preview() {
        for name in ["On mouse", "On dock"] {
            let mut app = connected(&Context::default());
            let mut profile = Profile {
                name: name.into(),
                ..Default::default()
            };
            profile.maps.insert(65, Binding::default());
            app.library.profiles = vec![profile];
            app.library.selected.insert(Target::Mouse, name.into());
            app.choose_profile_item(Target::Mouse, Some(0), true);
            assert!(app.preview_mouse && app.mouse_preview());
            assert_eq!(app.editing_profile(Target::Mouse), Some(name));
            let old = app.p.clone();
            app.p.mode = 1;
            app.queue_edit(Section::Wheel, old);
            app.queue_button(65).unwrap();
            assert!(app.writes.waiting.is_empty());
            assert_eq!(app.profile_edits.0.len(), 1);
        }
    }

    #[test]
    fn previewing_an_inactive_slot_cannot_send_button_or_setting_edits() {
        let mut app = connected(&Context::default());
        app.library.onboard.insert(1, "A".into());
        app.library.onboard.insert(2, "B".into());
        let mut profile = Profile {
            name: "B".into(),
            ..Default::default()
        };
        profile.maps.insert(65, Binding::default());
        app.library.profiles.push(profile.clone());
        app.set_editor(profile);
        let old = app.p.clone();
        app.p.stages[0] = [1750, 1750];
        app.queue_edit(Section::Sensor, old);
        app.queue_button(65).unwrap();
        assert!(app.writes.waiting.is_empty());
        assert_eq!(app.profile_edits.0.len(), 1);
        app.snap.slot = 2;
        app.snap.named_slot = Some(Slot::named(app.snap.slot, "B"));
        app.queue_button(65).unwrap();
        assert!(
            matches!(app.writes.waiting.front(),Some(Pending::Button(req)) if req.target == EditTarget::Stored(Slot::named(2, "B")))
        );
    }

    fn connected(ctx: &Context) -> App {
        let mut app = App::workspace(ctx);
        app.pid = DOCK;
        app.online = true;
        app.snap.slot = 1;
        app.show_device_settings();
        app
    }

    fn take_edit(app: &mut App) -> (Section, Box<Profile>, Fields) {
        let Some(Pending::Controls(edit)) = app.writes.waiting.pop_front() else {
            panic!("Missing edit")
        };
        let Job::Edit(_, _, scope, p, fields) = edit.job(&app.snap).unwrap() else {
            panic!("Unexpected job")
        };
        (scope, p, fields)
    }

    #[test]
    fn failed_inventory_holds_unsent_edits_until_recovery_or_close() {
        let ctx = Context::default();
        for exit in [true, false] {
            let mut app = connected(&ctx);
            let before = app.p.clone();
            app.p.mode = 2;
            app.queue_edit(Section::Wheel, before);
            app.hardware.refresh(Err("Scan failed".into()), false);
            app.flush_edits(&ctx);
            assert!(app.edits_pending() && app.pending.is_none());
            app.close_after_edits = !exit;
            app.exit_after_io = exit;
            app.flush_edits(&ctx);
            assert!(!app.edits_pending() && app.pending.is_none());
            assert!(app.desk.message.is_some());
            assert!(!app.close_after_edits && !app.exit_after_io);
        }
    }

    #[test]
    fn one_unavailable_field_never_authorizes_a_fallback_or_blocks_an_independent_edit() {
        let mut a = connected(&Context::default());
        a.snap.unavailable.push(crate::device::Unavailable::Polling);
        let p = a.p.clone();
        a.p.stages[a.p.active] = [800, 900];
        a.queue_edit(Section::Sensor, p);
        assert!(take_edit(&mut a).2.dpi);
        let p = a.p.clone();
        a.p.hz = if p.hz == 500 { 1000 } else { 500 };
        a.queue_edit(Section::Sensor, p);
        let Some(Pending::Controls(edit)) = a.writes.waiting.pop_front() else {
            panic!()
        };
        assert!(edit.job(&a.snap).is_err());
        assert!(!a.snap.complete(Section::All));
    }

    #[test]
    fn lighting_gesture_saves_to_the_displayed_profile_even_if_the_device_fails() {
        let mut app = connected(&Context::default());
        let saved = Light {
            level: 1,
            rgb: [0, 255, 0],
            ..Default::default()
        };
        let live = Light {
            level: 25,
            rgb: [255, 0, 0],
            ..saved
        };
        app.snap.profile.lights = [(1, live), (4, live), (5, live), (DOCK_ZONE, live)].into();
        app.snap.native_dim = Some((true, 2));
        let mut first = Profile {
            name: "First".into(),
            lights: [(1, saved), (4, saved), (5, saved)].into(),
            low: 35,
            ..Default::default()
        };
        first.maps.insert(64, Binding::default());
        let second = Profile {
            name: "Other".into(),
            ..first.clone()
        };
        let dock = Profile {
            name: "First".into(),
            target: Target::Dock,
            lights: [(DOCK_ZONE, saved)].into(),
            ..Default::default()
        };
        app.library.profiles = vec![first.clone(), second.clone(), dock.clone()];
        for target in [Target::Mouse, Target::Dock] {
            app.library.selected.insert(target, first.name.clone());
        }
        app.show_device_settings();
        assert_eq!(app.p.name, "On mouse");
        assert_eq!(app.profile_label(Target::Mouse), "First");
        for value in [24, 20, 15, 10] {
            let before = app.p.clone();
            for zone in app.p.lights.values_mut() {
                zone.level = value;
            }
            app.queue_edit(Section::Lights, before);
        }
        let before = app.p.clone();
        app.p.options.dim = false;
        app.queue_edit(Section::Lights, before);
        assert_eq!(app.profile_edits.0.len(), 1);
        assert_eq!(app.library.profiles[0], first);
        app.writes = Writes::default();
        std::mem::take(&mut app.profile_edits)
            .apply(&mut app.library)
            .unwrap();
        for zone in first.lights.values_mut() {
            zone.level = 10;
        }
        first.options.dim = false;
        assert_eq!(app.library.profiles, [first.clone(), second, dock]);
        app.set_editor(app.library.profiles[1].clone());
        app.set_editor(app.library.profiles[0].clone());
        assert_eq!(app.p, first);
    }

    #[test]
    fn offline_edits_stay_with_their_device_and_live_views_have_no_save_target() {
        let mut app = connected(&Context::default());
        app.online = false;
        let before = app.p.clone();
        app.p.low = 25;
        app.queue_edit(Section::Power, before);
        assert!(app.profile_edits.0.is_empty());
        let mut mouse = Profile::default();
        let mut dock = Profile {
            target: Target::Dock,
            ..Default::default()
        };
        app.library.profiles = vec![mouse.clone(), dock.clone()];
        app.set_editor(mouse.clone());
        app.set_editor(dock.clone());
        let before = app.p.clone();
        mouse.split_xy = vec![true];
        app.p.split_xy.clone_from(&mouse.split_xy);
        app.queue_edit(Section::Sensor, before);
        let before = app.p.clone();
        mouse.mode = 2;
        app.p.mode = 2;
        app.queue_edit(Section::Wheel, before);
        let before = app.p.clone();
        mouse.sleep = 420;
        app.p.sleep = 420;
        app.queue_edit(Section::Power, before);
        let before = app.desk.dock.clone();
        dock.lights.insert(
            DOCK_ZONE,
            Light {
                level: 17,
                ..Default::default()
            },
        );
        app.desk.dock.lights.clone_from(&dock.lights);
        app.queue_edit(Section::Lights, before);
        assert!(app.writes.waiting.is_empty());
        app.profile_edits.apply(&mut app.library).unwrap();
        assert_eq!(app.library.profiles, [mouse, dock]);
    }

    #[test]
    fn no_write_on_profile_load_or_reconnect_and_drag_releases_one_edit() {
        let ctx = Context::default();
        let mut a = connected(&ctx);
        a.library.profiles.push(Profile {
            name: "Offline".into(),
            low: 30,
            ..Default::default()
        });
        a.library.selected.insert(Target::Mouse, "Offline".into());
        a.show_device_settings();
        a.set_editor(a.library.profiles[0].clone());
        assert!(a.writes.waiting.is_empty());
        a.page = Screen::Power;
        let drag = |a: &mut App, events| {
            let mut open = false;
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let before = Frame::begin(a, ui.ctx());
                    let mut minutes = (a.p.sleep / 60) as u8;
                    slider(ui, pos2(0., 10.), 520., "sleep", &mut minutes, 1..=15, true);
                    a.p.sleep = u16::from(minutes) * 60;
                    if let Some(frame) = before {
                        frame.finish(a);
                    }
                    open = a.writes.gesture_open(&ctx);
                },
            );
            open
        };
        let point = |x| pos2(x, 46.);
        let button = |x, pressed| Event::PointerButton {
            pos: point(x),
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        drag(&mut a, vec![]);
        assert!(a.writes.waiting.is_empty());
        assert!(drag(
            &mut a,
            vec![Event::PointerMoved(point(42.)), button(42., true)]
        ));
        for x in [150., 320., 490.] {
            assert!(drag(&mut a, vec![Event::PointerMoved(point(x))]));
        }
        assert!(!drag(&mut a, vec![button(490., false)]));
        assert_eq!(a.writes.waiting.len(), 1);
        let (section, p, fields) = take_edit(&mut a);
        assert_eq!(section, Section::Power);
        assert!(fields.sleep && !fields.low && !fields.cap);
        assert!(p.sleep > 600);
        assert_eq!(p.low, a.snap.profile.low);
    }

    #[test]
    fn performance_edits_do_not_apply_unrelated_stages_axes_or_polling() {
        let mut a = connected(&Context::default());
        a.snap.profile.stages = vec![[800, 900], [1600, 1600]];
        a.snap.profile.active = 1;
        a.p.stages = vec![[1000, 1100], [2100, 2200], [3300, 3300]];
        a.p.active = 0;
        a.p.hz = 4000;
        let old = a.p.clone();
        a.p.stages[0][0] = 1234;
        a.queue_edit(Section::Sensor, old);
        let (_, p, fields) = take_edit(&mut a);
        assert_eq!(p.stages, [[1234, 900], [1600, 1600]]);
        assert_eq!(p.active, 1);
        assert_eq!(p.hz, a.snap.profile.hz);
        assert!(fields.dpi && !fields.rate);
        let old = a.p.clone();
        a.p.hz = 8000;
        a.queue_edit(Section::Sensor, old);
        let (_, p, fields) = take_edit(&mut a);
        assert!(fields.rate && !fields.dpi);
        assert_eq!(p.stages, a.snap.profile.stages);
        let old = a.p.clone();
        a.p.stages.push([4444; 2]);
        a.queue_edit(Section::Sensor, old);
        let Some(Pending::Controls(edit)) = a.writes.waiting.pop_front() else {
            panic!()
        };
        assert!(edit.job(&a.snap).is_err());
    }

    fn draw_lighting(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
        offscreen_frame(
            ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 720.))),
                events,
                ..Default::default()
            },
            |ui| {
                let before = Frame::begin(app, ui.ctx());
                let dock = app.page == Screen::DockLighting;
                if dock {
                    std::mem::swap(&mut app.p, &mut app.desk.dock);
                }
                app.lights(ui);
                if dock {
                    std::mem::swap(&mut app.p, &mut app.desk.dock);
                }
                if let Some(frame) = before {
                    frame.finish(app);
                }
            },
        )
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn sleep_lighting_click_only_arms_the_selected_target_on_release() {
        for (page, target) in [
            (Screen::Lighting, Target::Mouse),
            (Screen::DockLighting, Target::Dock),
        ] {
            let ctx = Context::default();
            let mut app = connected(&ctx);
            app.snap.profile.lights = [
                (4, Light::for_zone(4)),
                (DOCK_ZONE, Light::for_zone(DOCK_ZONE)),
            ]
            .into();
            app.snap.stored_lights = app.snap.profile.lights.clone();
            app.show_device_settings();
            app.zone = 4;
            app.page = page;
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            {
                app.hardware.desktop_power_capabilities =
                    unsynapsed_base::power_events::Capabilities {
                        sleep: true,
                        shutdown: cfg!(windows),
                    };
            }
            let label = tr(app.session_power_label().unwrap());
            let pos = draw_lighting(&ctx, &mut app, vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("Sleep switch");
            let click = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            draw_lighting(&ctx, &mut app, vec![Event::PointerMoved(pos), click(true)]);
            assert!(app.writes.waiting.is_empty());
            draw_lighting(&ctx, &mut app, vec![click(false)]);
            let (area, p, fields) = take_edit(&mut app);
            assert_eq!(area, Section::Lights);
            assert_eq!(p.target, target);
            assert!(app.writes.waiting.is_empty());
            assert!(p.options.sleep_off && fields.sleep_off);
            assert!(!fields.sleep && !fields.display && !fields.dim && !fields.idle);
            assert_eq!(fields.zones, 0);
        }
    }

    #[test]
    fn static_swatch_changes_only_target_mouse_zones_on_release() {
        // Keep the direct shortcut from Spectrum as well as Static to Static.
        for (advanced, effect, already_blue, expected) in [
            (true, 3, false, 1 << 4),
            (false, 3, false, (1 << 4) | (1 << 1)),
            (true, 1, false, 1 << 4),
            (false, 1, false, (1 << 4) | (1 << 1)),
            (false, 1, true, 1 << 1),
        ] {
            let ctx = Context::default();
            let mut app = connected(&ctx);
            let spectrum = Light {
                effect: 3,
                level: 55,
                ..Default::default()
            };
            let dim = Light {
                level: 8,
                effect,
                rgb: if already_blue || effect == 3 {
                    [0, 0, 255]
                } else {
                    [0, 255, 0]
                },
                ..spectrum
            };
            app.snap.profile.lights = [(1, spectrum), (4, dim), (DOCK_ZONE, spectrum)].into();
            app.snap.stored_lights = app.snap.profile.lights.clone();
            app.show_device_settings();
            app.zone = 4;
            app.page = Screen::Lighting;
            app.desk.advanced = advanced;
            let draw = |app: &mut App, events| draw_lighting(&ctx, app, events);
            let blue = draw(&mut app, vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Rect(r) if r.fill == Color32::BLUE => Some(r.rect.center()),
                    _ => None,
                })
                .unwrap();
            let click = |pressed| Event::PointerButton {
                pos: blue,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            draw(&mut app, vec![Event::PointerMoved(blue), click(true)]);
            assert!(app.writes.waiting.is_empty());
            draw(&mut app, vec![click(false)]);
            let (section, p, fields) = take_edit(&mut app);
            assert!(app.writes.waiting.is_empty());
            assert_eq!(section, Section::Lights);
            assert_eq!(fields.zones, expected);
            assert_eq!(p.lights[&4].effect, 1);
            assert_eq!(p.lights[&4].rgb, [0, 0, 255]);
            assert_eq!(p.lights[&4].level, 8);
            assert_eq!(p.lights[&1].level, 55);
            assert_eq!(p.lights[&1].effect, if advanced { 3 } else { 1 });
            assert!(!p.lights.contains_key(&DOCK_ZONE));
        }
    }

    #[test]
    fn changing_brightness_carries_only_the_touched_zone_and_keeps_live_color() {
        let mut a = connected(&Context::default());
        let live = Light {
            effect: 1,
            rgb: [0, 255, 0],
            level: 12,
            ..Default::default()
        };
        a.snap.profile.lights = [(1, live), (4, live), (DOCK_ZONE, live)].into();
        a.snap.stored_lights = a.snap.profile.lights.clone();
        a.show_device_settings();
        a.p.lights.get_mut(&4).unwrap().rgb = [255, 0, 0];
        a.p.lights.get_mut(&1).unwrap().level = 99;
        let old = a.p.clone();
        a.p.lights.get_mut(&4).unwrap().level = 35;
        a.queue_edit(Section::Lights, old);
        let (_, p, fields) = take_edit(&mut a);
        assert_eq!(fields.zones, 1 << 4);
        assert!(!fields.dim && !fields.display && !fields.idle);
        assert_eq!(p.lights[&4], Light { level: 35, ..live });
        assert_eq!(p.lights[&1], live);
        assert!(!p.lights.contains_key(&DOCK_ZONE));

        let old = a.p.clone();
        a.p.options.display = true;
        a.queue_edit(Section::Lights, old);
        let (_, _, fields) = take_edit(&mut a);
        assert!(fields.display && !fields.sleep_off && !fields.idle);

        let old = a.p.clone();
        a.p.options.idle = true;
        a.p.lights.get_mut(&4).unwrap().level = 22;
        a.queue_edit(Section::Lights, old);
        let (_, _, fields) = take_edit(&mut a);
        assert_eq!(fields.zones, 1 << 4);
        assert!(fields.idle && !fields.display);
    }

    #[test]
    fn missing_dedicated_zone_brightness_keeps_later_verified_effect() {
        let mut a = connected(&Context::default());
        let shown = Light {
            level: 12,
            effect: 1,
            rgb: [0, 255, 0],
            ..Default::default()
        };
        a.snap.profile.lights = [(1, shown), (4, shown)].into();
        a.snap.stored_lights = a.snap.profile.lights.clone();
        a.show_device_settings();
        a.p.lights.remove(&4);
        let before = a.p.clone();
        a.p.lights.insert(4, Light { level: 35, ..shown });
        a.queue_edit(Section::Lights, before);

        let refreshed = Light {
            rgb: [255, 0, 0],
            ..shown
        };
        a.snap.profile.lights.insert(4, refreshed);
        a.snap.stored_lights.insert(4, refreshed);
        let (_, p, fields) = take_edit(&mut a);
        assert_eq!(fields.zones, 1 << 4);
        assert_eq!(
            p.lights[&4],
            Light {
                level: 35,
                ..refreshed
            }
        );
        assert_eq!(p.lights[&1], shown);
    }

    #[test]
    fn a_profile_switch_discards_queued_edits_and_macro_changes_invalidate_uploads() {
        let mut a = connected(&Context::default());
        let before = a.p.clone();
        a.p.mode = 2;
        a.queue_edit(Section::Wheel, before);
        assert_eq!(a.writes.waiting.len(), 1);
        a.set_editor(a.live_profile(Target::Mouse));
        assert!(a.writes.waiting.is_empty());
        a.library.macros.push(Sequence {
            name: "Test".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
        a.p.macro_names.insert(65, "Test".into());
        a.p.maps.insert(
            65,
            Binding {
                kind: ActionKind::MacroRepeat,
                value: 0,
                ..Default::default()
            },
        );
        a.queue_button(65).unwrap();
        let Some(Pending::Button(req)) = a.writes.waiting.pop_front() else {
            panic!()
        };
        assert!(a.current_assignment(&req));
        a.library.macros[0].steps.insert(1, Step::Delay(30));
        assert!(!a.current_assignment(&req));
        assert!(a.pending.is_none() && a.confirmation.is_none());
    }
}

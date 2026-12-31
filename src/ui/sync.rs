//! Keep the device read-back, the editable draft and named local profiles separate.
use super::*;
use crate::worker::KeyRead;
use std::collections::BTreeMap;

// These two actions cannot be compared by encoding the editor value. Saved
// setting is a request to copy a slot, and a local macro has no ID until Apply.
#[derive(Default)]
pub(super) struct VerifiedKeys {
    saved: BTreeMap<u16, [u8; 7]>,
    local: BTreeMap<u16, Sequence>,
}

impl VerifiedKeys {
    fn record(&mut self, read: KeyRead, snapshot: &Snapshot, library: &[Sequence]) {
        if let KeyRead::Scanned(onboard) = read {
            self.local.clear();
            for (id, slot) in onboard {
                if let Some(draft) = library.iter().find(|m| m.name == slot.name)
                    && let Ok(seq) = draft.resolved(library)
                    && seq.matches_onboard(&slot)
                {
                    self.local.insert(id, seq.into_owned());
                }
            }
            return;
        }
        let (resolved, local) = match read {
            KeyRead::Assigned {
                key,
                binding,
                local,
            } => {
                self.saved.remove(&key);
                self.local
                    .retain(|id, seq| snapshot.names.get(id) == Some(&seq.name));
                (
                    BTreeMap::from([(key, binding)]),
                    local.into_iter().collect(),
                )
            }
            KeyRead::Applied { resolved, local } => {
                *self = Self::default();
                (resolved, local)
            }
            _ => return,
        };
        if snapshot.save.is_some_and(|r| !r.verified()) {
            return;
        }
        for (key, binding) in resolved {
            if binding.kind == ActionKind::SavedSetting {
                if let Some(data) = snapshot.bindings.get(&key) {
                    self.saved.insert(key, *data);
                }
            } else if binding.kind.is_macro()
                && let Some(name) = snapshot.names.get(&binding.value)
                && let Some(seq) = local.iter().find(|s| &s.name == name)
            {
                self.local.insert(binding.value, seq.clone());
            }
        }
    }
}

fn wheel(p: &Profile) -> (u8, u8, u8, u8, bool, bool) {
    let free = p.enabled & 2 != 0;
    (
        p.mode,
        p.enabled,
        p.speed,
        p.sensitivity,
        free && p.reel,
        free && p.accel,
    )
}

fn options(p: &LightOptions) -> (bool, Option<u8>, Option<usize>) {
    (
        p.display,
        p.idle.then_some(p.minutes),
        p.dim.then_some(p.percent),
    )
}

impl App {
    /// Copy only the evidence still associated with the connected mouse. The
    /// export worker rechecks it against the exact library snapshot it exports.
    pub(super) fn verified_macro_snapshot(&self) -> BTreeMap<u16, Sequence> {
        if !self.online {
            return BTreeMap::new();
        }
        self.verified_keys
            .local
            .iter()
            .filter(|(id, seq)| {
                self.snap.ids.contains(id) && self.snap.names.get(id) == Some(&seq.name)
            })
            .map(|(&id, seq)| (id, seq.clone()))
            .collect()
    }

    /// Keep local labels only for actions still present on the mouse. Never
    /// hide a new or unassigned action behind a previously saved overlay.
    pub(super) fn reconcile_slot_bindings(&mut self) {
        if !self.following_slot || self.desk.assignment {
            return;
        }
        let p = &mut self.p;
        let snap = &self.snap;
        p.maps.retain(|key, binding| {
            let Some(actual) = snap.bindings.get(key) else {
                return false;
            };
            let mut expected = binding.clone();
            if expected.kind.is_macro() {
                let id = u16::from_be_bytes([actual[2], actual[3]]);
                if snap.names.get(&id) != p.macro_names.get(key) || !snap.ids.contains(&id) {
                    return false;
                }
                if expected.value == 0 {
                    expected.value = id;
                }
            }
            expected
                .encode()
                .is_ok_and(|data| key_action(data) == key_action(*actual))
        });
        p.macro_names.retain(|key, _| p.maps.contains_key(key));
    }

    pub(super) fn auto_read_assignments(&mut self) {
        // A failed tick can arrive on its own or alongside an inventory
        // that omitted the mouse. Wait for both readings to recover.
        if !self.desk.mouse_unavailable && self.hardware.deferred_mouse != Some(self.pid) {
            self.read_assignments();
        }
    }
    pub(super) fn read_assignments(&mut self) {
        // Mark this request when submitted. If the user switches profiles
        // while it runs, its reply must not cancel the next profile's scan.
        self.desk.scanned = true;
        let local = self
            .p
            .local_assignments()
            .map(|(key, name)| (key, name.clone()))
            .collect();
        self.send(Job::ReadKeys(self.pid, local));
    }

    pub(super) fn show_device_settings(&mut self) {
        self.preview_mouse = false;
        self.following_slot =
            self.online && self.snap.slot != 0 && !self.library.onboard.is_empty();
        self.save_as.clear();
        self.verified_keys = VerifiedKeys::default();
        self.desk.scanned = false;
        self.desk.assignment = self.pinned_drawer();
        self.p = self.live_profile(Target::Mouse);
        self.desk.dock = self.live_profile(Target::Dock);
        self.restore_profiles();
    }

    pub(super) fn refresh_settings(&mut self, mut next: Snapshot, keys: KeyRead) {
        self.recheck_profile_readings();
        if self.following_slot
            && (self.snap.slot != next.slot || self.snap.named_slot != next.named_slot)
        {
            next.save = None;
            self.slot_changed(next);
            return;
        }
        let scanned = matches!(keys, KeyRead::Scanned(_));
        let partial = matches!(keys, KeyRead::Unchanged | KeyRead::Assigned { .. });
        if self.snap.slot != next.slot || self.snap.named_slot != next.named_slot {
            self.verified_keys = VerifiedKeys::default();
            if partial {
                self.desk.scanned = false;
            }
        } else if partial {
            // A one-button refresh contains just that key on that layer.
            // Merge it only when it belongs to the same onboard profile.
            let mut bindings = std::mem::take(&mut self.snap.bindings);
            bindings.append(&mut next.bindings);
            next.bindings = bindings;
        }
        self.verified_keys.record(keys, &next, &self.library.macros);
        next.save = None;
        let local = self.live_mouse();
        let dock_active = self.switching.local.get(&DOCK) == Some(&self.desk.dock.name);
        follow_device(&mut self.p, self.pid, &self.snap, &next, local);
        follow_device(
            &mut self.desk.dock,
            self.pid,
            &self.snap,
            &next,
            dock_active,
        );
        self.snap = next;
        self.remember_mouse_read();
        if scanned {
            self.reconcile_slot_bindings();
        }
    }

    pub(super) fn matches_assignment(&self, profile: &Profile, key: u16) -> bool {
        let (Some(binding), Some(actual)) = (profile.maps.get(&key), self.snap.bindings.get(&key))
        else {
            return false;
        };
        if binding.kind == ActionKind::SavedSetting {
            return self
                .verified_keys
                .saved
                .get(&key)
                .is_some_and(|b| key_action(*b) == key_action(*actual));
        }
        let mut expected = binding.clone();
        if binding.kind.is_macro() {
            let id = u16::from_be_bytes([actual[2], actual[3]]);
            if !self.snap.ids.contains(&id) {
                return false;
            }
            let name = profile.macro_names.get(&key);
            if name.is_some() && self.snap.names.get(&id) != name {
                return false;
            }
            if binding.value == 0 {
                let Some(verified) = self.verified_keys.local.get(&id) else {
                    return false;
                };
                if name != Some(&verified.name)
                    || !self.library.macros.iter().any(|m| {
                        m.name == verified.name
                            && m.resolved(&self.library.macros)
                                .is_ok_and(|s| s.as_ref() == verified)
                    })
                {
                    return false;
                }
                expected.value = id;
            }
        }
        expected
            .encode()
            .is_ok_and(|b| key_action(b) == key_action(*actual))
    }

    pub(super) fn needs_apply(&self, section: Section) -> bool {
        if !self.online {
            return false;
        }
        let p = &self.p;
        let q = &self.snap.profile;
        match section {
            Section::Keys => {
                // Don't advertise a difference before the initial scan returns.
                if p.maps.is_empty()
                    || (self.snap.bindings.is_empty()
                        && (!self.desk.scanned || self.pending.is_some())
                        && self.matches_restored_mouse())
                {
                    return false;
                }
                p.maps.keys().any(|&k| !self.matches_assignment(p, k))
            }
            Section::Wheel => wheel(p) != wheel(q),
            Section::Sensor => {
                (p.active, &p.stages, p.rates(self.pid)[0], p.smart)
                    != (q.active, &q.stages, q.hz, q.smart)
                    || (p.smart && (p.rates(self.pid)[1] != q.game_hz || p.games != q.games))
            }
            Section::Lights => {
                p.lights
                    .iter()
                    .any(|(id, l)| q.lights.get(id).is_none_or(|a| !l.matches_device(a)))
                    || options(&p.options) != options(&self.snap.light_options(p.target))
            }
            Section::Power => {
                p.sleep != q.sleep
                    || p.low != q.low
                    || p.eco.then_some(p.low) != self.snap.cap_threshold
                    || (p.eco && p.eco_hz != q.eco_hz)
            }
            Section::All => {
                (p.has_tracking && self.snap.tracking.as_ref() != Some(&p.tracking.canonical()))
                    || [
                        Section::Keys,
                        Section::Sensor,
                        Section::Wheel,
                        Section::Lights,
                        Section::Power,
                    ]
                    .into_iter()
                    .any(|area| self.needs_apply(area))
            }
        }
    }
}

// Incidental reads (e.g. checking assignments or applying power settings)
// must not reset an edit on another tab. Only advance untouched live values.
fn follow_device(draft: &mut Profile, pid: u16, old: &Snapshot, next: &Snapshot, local: bool) {
    use crate::device::Fields;
    if !local && !matches!(draft.name.as_str(), "On mouse" | "On dock") {
        return;
    }
    let before = old.editor(draft.target);
    let after = next.editor(draft.target);
    draft
        .lights
        .retain(|id, light| after.lights.contains_key(id) || before.lights.get(id) != Some(light));
    for (id, light) in after.lights {
        if draft.lights.get(&id) == before.lights.get(&id) {
            draft.lights.insert(id, light);
        }
    }
    if draft.options == before.options {
        draft.options = after.options;
    }
    if draft.target == Target::Dock {
        return;
    }
    if !local
        && next.can_edit(
            Fields {
                dpi: true,
                ..Default::default()
            },
            draft,
        )
        && draft.stages == before.stages
        && draft.active == before.active
    {
        draft.stages = after.stages;
        draft.active = after.active;
    }
    if next.hz.is_some() {
        if draft.rates(pid)[0] == before.hz && before.hz != after.hz {
            *draft.edit_rate(pid, false) = after.hz;
        }
        if draft.smart == before.smart
            && draft.rates(pid)[1] == before.game_hz
            && draft.games == before.games
        {
            draft.smart = after.smart;
            if before.game_hz != after.game_hz {
                *draft.edit_rate(pid, true) = after.game_hz;
            }
            draft.games.clone_from(&after.games);
        }
        if (draft.eco, draft.eco_hz) == (before.eco, before.eco_hz) {
            draft.eco = after.eco;
            draft.eco_hz = after.eco_hz;
        }
    }
    // A missing sleep timer must not hide a confirmed battery threshold,
    // and a failed wheel read must not reset independent working controls.
    macro_rules! follow {
        ($($field:ident),+) => {$(
            if draft.$field == before.$field && next.can_edit(Fields{$field:true,..Default::default()},draft) {
                draft.$field=after.$field;
            }
        )+};
    }
    follow!(speed, sensitivity, reel, accel, low, sleep);
    if (draft.mode, draft.enabled) == (before.mode, before.enabled)
        && next.can_edit(
            Fields {
                mode: true,
                modes: true,
                ..Default::default()
            },
            draft,
        )
    {
        draft.mode = after.mode;
        draft.enabled = after.enabled;
    }
    if next.tracking.is_some() && draft.tracking == before.tracking {
        draft.tracking = after.tracking;
        draft.has_tracking = true;
    }
}

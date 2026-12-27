use super::*;
use crate::catalog::PRODUCTS;
use std::collections::BTreeSet;
pub(super) mod menu;
pub(super) mod names;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Dedicated(Target),
    Catalog(u16),
}

impl Group {
    fn remove(self, library: &mut Library, name: &str) -> bool {
        match self {
            Self::Catalog(model) => library.remove_product_profile(model, name),
            Self::Dedicated(target) => {
                let Some(index) = library
                    .profiles
                    .iter()
                    .position(|p| p.target == target && p.name == name)
                else {
                    return false;
                };
                library.profiles.remove(index);
                if target == Target::Mouse {
                    library.onboard.retain(|_, n| n != name);
                    library
                        .stored_slots
                        .retain(|k, _| library.onboard.contains_key(k));
                }
                if library.selected.get(&target).is_some_and(|v| v == name) {
                    library.selected.remove(&target);
                }
                true
            }
        }
    }
}

// Presentation only: profile identity and connection routing remain unchanged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfileCategory {
    Mouse,
    Keyboard,
    Dock,
    Receiver,
    Accessory,
    Other,
}

impl ProfileCategory {
    const ALL: [Self; 6] = [
        Self::Mouse,
        Self::Keyboard,
        Self::Dock,
        Self::Receiver,
        Self::Accessory,
        Self::Other,
    ];

    fn of(model: u16) -> Self {
        if model == DOCK || model == crate::pairing::DOCK_PRO {
            return Self::Dock;
        }
        match PRODUCTS.get(&model).map(|p| p.family) {
            Some("Mouse") => Self::Mouse,
            Some("Keyboard" | "Keypad") => Self::Keyboard,
            Some("Receiver") => Self::Receiver,
            Some("Accessory" | "Mouse mat" | "Argb controller") => Self::Accessory,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mouse => tr("Mouse"),
            Self::Keyboard => tr("Keyboard"),
            Self::Dock => tr("Dock"),
            Self::Receiver => tr("Receiver"),
            Self::Accessory => tr("Accessory"),
            Self::Other => tr("Other"),
        }
    }
}

fn profile_row(ui: &mut Ui, inside: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(BG)
        .corner_radius(5)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            inside(ui);
        });
}

impl App {
    pub(super) fn profile_device_name(&self, target: Target) -> &'static str {
        match target {
            Target::Mouse => route(self.pid).model.name,
            Target::Dock => route(DOCK).name,
            // Older libraries can still hold device previews outside the catalog.
            Target::V2 => PRODUCTS[&NAGA_V2].name,
        }
    }

    fn stored_active(&self) -> bool {
        self.library
            .mouse_slot(self.snap.slot)
            .zip(self.snap.active_key())
            .is_some_and(|(expected, actual)| expected.matches(&actual))
    }
    pub(super) fn linked_mouse(&self) -> bool {
        self.library
            .onboard
            .get(&self.snap.slot)
            .is_some_and(|name| {
                self.editing_profile(Target::Mouse) == Some(name.as_str()) && self.stored_active()
            })
    }

    /// A local preview must never edit another profile in onboard memory.
    pub(super) fn mouse_preview(&self) -> bool {
        if self.preview_mouse {
            return true;
        }
        let Some(name) = self.editing_profile(Target::Mouse) else {
            return false;
        };
        // A library written by an older build can already contain a live
        // label. Keep it local until the user renames the profile.
        Profile::reserved_name(name)
            || !self.linked_mouse()
                && (self.library.onboard.contains_key(&self.snap.slot)
                    || self.library.onboard.values().any(|n| n == name))
    }

    pub(super) fn remember_onboard(&mut self, review: crate::device::OnboardReview) {
        self.clear_onboard();
        let request = review.request;
        let slot = request.slot;
        let name = &request.profile.name;
        let mut next = self.library.clone();
        if !next.profiles.contains(&request.profile) {
            self.info(format!("Slot {slot} saved. The local profile changed during the transfer and was left intact."));
            return;
        }
        if let Err(e) = next.remember_slot(slot, request.prepared()).and_then(|()| {
            if let Some(k) = review.key.clone() {
                next.stored_slots.insert(slot, k);
            }
            self.commit_library(next)
        }) {
            self.info(format!(
                "Slot {slot} saved on the mouse. Could not save its local link. {e:#}"
            ));
            return;
        }
        if let Some(key) = review.key {
            self.remember_slot_settings(&request.profile, key);
        }
        self.msg = format!("Saved “{name}” to onboard slot {slot}.");
        self.desk.last_status.clear();
    }

    pub(super) fn slot_changed(&mut self, mut snapshot: Snapshot) {
        self.switching.local.remove(&WIRED);
        self.pin_mouse_draft();
        let changed = snapshot.slot != self.snap.slot;
        self.clear_onboard();
        self.confirmation = None;
        self.writes.cancel_target(Target::Mouse);
        self.save_profile_edits();
        snapshot.previous_names = self.snap.previous_names.clone();
        self.snap = snapshot;
        self.online = true;
        self.following_slot = true;
        self.preview_mouse = false;
        self.verified_keys = Default::default();
        self.desk.scanned = false;
        self.set_editor(self.live_profile(Target::Mouse));
        self.restore_profile(Target::Mouse);
        self.queue_settings(Target::Mouse);
        if !self.p.maps.is_empty() {
            self.reconcile_slot_bindings();
            self.select_after_read();
        }
        self.desk.scanned = !self.snap.bindings.is_empty() && self.p.local_names().next().is_none();
        if changed {
            self.msg = match self.editing_profile(Target::Mouse) {
                Some(name) => format!("Onboard slot {} · {name}", self.snap.slot),
                None => format!("Slot {} is active.", self.snap.slot),
            };
        }
    }

    pub(super) fn set_editor(&mut self, p: Profile) {
        self.writes.cancel_target(p.target);
        if p.target == Target::Mouse && p.name == "On mouse" {
            self.preview_mouse = false;
        }
        self.save_as.remove(&p.target);
        match p.target {
            Target::Mouse => {
                if p.local_names().next().is_some()
                    && (p.maps != self.p.maps || p.macro_names != self.p.macro_names)
                {
                    // The previous scan only checked the old profile's slots.
                    self.desk.scanned = false;
                }
                self.desk.assignment = self.pinned_drawer();
                self.p = p;
                self.select_after_read();
            }
            Target::V2 => {} // Legacy previews are managed in the catalog list.
            Target::Dock => self.desk.dock = p,
        }
    }
    pub(super) fn selected_profile(&self, target: Target) -> Option<&Profile> {
        // A physical switch is a read. Leave the saved local selection and
        // the dock editor alone. Unlinked slots must not inherit old maps.
        let name = if target == Target::Mouse && self.following_slot {
            let name = self.library.onboard.get(&self.snap.slot)?;
            if !self.stored_active() {
                return None;
            }
            name
        } else {
            self.library.selected.get(&target)?
        };
        self.library
            .profiles
            .iter()
            .find(|p| p.target == target && &p.name == name)
    }
    // Live settings keep following the mouse until a full profile is loaded.
    // Customize restores the selected profile's assignments independently.
    pub(super) fn profile_label(&self, target: Target) -> &str {
        let draft = if target == Target::Dock {
            &self.desk.dock.name
        } else {
            &self.p.name
        }
        .as_str();
        if matches!(draft, "On mouse" | "On dock")
            && let Some(selected) = self.selected_profile(target)
        {
            return &selected.name;
        }
        draft
    }
    pub(super) fn editing_profile(&self, target: Target) -> Option<&str> {
        // A fresh device read can provide live settings while Customize
        // still edits the remembered profile's button assignments.
        let name = self.profile_label(target);
        (!matches!(name, "On mouse" | "On dock")
            || self
                .selected_profile(target)
                .is_some_and(|p| p.name == name))
        .then_some(name)
    }

    // Older libraries can contain a profile literally named "On mouse".
    // Only the live hardware choice changes language.
    pub(super) fn profile_caption(&self, target: Target) -> &str {
        self.editing_profile(target)
            .unwrap_or_else(|| tr(self.profile_label(target)))
    }

    pub(super) fn assignment_profile(&self) -> Option<&str> {
        self.editing_profile(Target::Mouse)
    }

    pub(super) fn save_profile_tracking(&mut self) -> bool {
        let Some(name) = self.editing_profile(Target::Mouse) else {
            return true;
        };
        let mut next = self.library.clone();
        let saved = match next.named_editor_mut(Target::Mouse, name) {
            Ok(saved) => saved,
            Err(e) => {
                self.info(format!("Could not save calibration. {e:#}"));
                return false;
            }
        };
        saved.has_tracking = true;
        saved.tracking = self.p.tracking.canonical();
        saved.tracking_standard = self.p.tracking_standard;
        saved.tracking_asym = self.p.tracking_asym;
        next == self.library || self.update_library(next)
    }

    fn edited_assignment(
        &self,
        key: u16,
        binding: Option<Binding>,
    ) -> anyhow::Result<(Profile, Option<Library>)> {
        anyhow::ensure!(
            key != 1 && key <= 511 && route(self.pid).model.has_key(key as u8),
            "This button cannot be reassigned."
        );
        let mut name = None;
        if let Some(b) = &binding {
            if b.kind.is_macro() && b.value == 0 {
                let local = self
                    .local_macro
                    .as_ref()
                    .and_then(|n| self.library.macros.iter().find(|m| &m.name == n))
                    .ok_or_else(|| anyhow::anyhow!("Choose an available local macro."))?;
                local.encode_in(&self.library.macros)?;
                name = Some(&local.name);
            } else {
                b.encode()?;
                if b.kind.is_macro() {
                    name =
                        Some(self.snap.names.get(&b.value).ok_or_else(|| {
                            anyhow::anyhow!("Choose an available onboard macro.")
                        })?);
                }
            }
        }
        let edit = |p: &mut Profile| {
            p.maps.remove(&key);
            p.macro_names.remove(&key);
            if let Some(b) = &binding {
                p.maps.insert(key, b.clone());
            }
            if let Some(n) = name {
                p.macro_names.insert(key, n.clone());
            }
        };
        let mut draft = self.p.clone();
        edit(&mut draft);
        let destination = match self.button_target(key) {
            assignment::MouseTarget::Current => self.assignment_profile(),
            assignment::MouseTarget::Local(name) => Some(name),
            assignment::MouseTarget::Stale => anyhow::bail!(
                "The original button or slot changed. Return to the original slot or reopen this button before saving."
            ),
        };
        let Some(profile) = destination else {
            return Ok((draft, None));
        };
        // Only this button belongs to Save. Other edits and live sensor or
        // lighting values must never overwrite the rest of the saved profile.
        let mut next = self.library.clone();
        let saved = next.named_editor_mut(Target::Mouse, profile)?;
        edit(saved);
        if self.button_target(key) == assignment::MouseTarget::Current {
            next.selected.insert(Target::Mouse, profile.to_owned());
        }
        Ok((draft, Some(next)))
    }

    pub(super) fn save_assignment(&mut self, key: u16, binding: Option<Binding>) {
        let local = match self.button_target(key) {
            assignment::MouseTarget::Local(name) => Some(name.to_owned()),
            _ => None,
        };
        let write = binding.is_some() && self.online && local.is_none();
        let (draft, next) = match self.edited_assignment(key, binding) {
            Ok(edit) => edit,
            Err(e) => {
                self.info(format!("Could not save this button. {e:#}"));
                return;
            }
        };
        let saved = next.is_some();
        if !self.commit_button_link(draft.maps.get(&key), next) {
            return;
        }
        if let Some(name) = local {
            self.msg =
                format!("Button saved locally to “{name}”. The active slot was left unchanged.");
            self.desk.changes.saved = true;
            self.desk.assignment = false;
            self.select_button(self.selected);
            return;
        }
        if saved {
            self.saved_mouse_draft(Target::Mouse);
            self.msg = format!("Button saved to “{}”.", self.profile_label(Target::Mouse));
        } else {
            self.msg = "Save a named profile to keep this assignment locally.".into();
        }
        self.p = draft;
        if write && let Err(e) = self.queue_button(key) {
            self.info(format!("The mouse assignment was not sent. {e:#}"));
            return;
        }
        self.desk.changes.saved = true;
        self.desk.assignment = false;
        self.select_button(self.selected);
    }

    pub(super) fn restore_profiles(&mut self) {
        for target in [Target::Dock, Target::Mouse] {
            self.restore_profile(target);
        }
    }
    pub(super) fn restore_imported_profiles(&mut self, before: &Library) {
        for target in [Target::Dock, Target::Mouse] {
            if !before.selected.contains_key(&target) {
                self.restore_profile(target);
            }
        }
    }
    fn restore_profile(&mut self, target: Target) {
        let Some(saved) = self.selected_profile(target) else {
            return;
        };
        if !self.online || (target == Target::Dock && route(self.pid).paired().is_none()) {
            self.set_editor(saved.clone());
        } else if target == Target::Mouse
            && self.p.name == "On mouse"
            && self.p.maps.is_empty()
            && (!self.desk.assignment || self.pinned_drawer())
        {
            // The HID scan fills snap.bindings, including defaults. Keep those
            // separate from editable overrides on both layers. A late import
            // must not replace an assignment the user is already editing.
            let mut draft = self.p.clone();
            draft.maps.clone_from(&saved.maps);
            draft.macro_names.clone_from(&saved.macro_names);
            self.set_editor(draft);
        }
    }
    pub(super) fn matches_restored_mouse(&self) -> bool {
        let mut initial = self.live_profile(Target::Mouse);
        if let Some(saved) = self.selected_profile(Target::Mouse) {
            initial.maps.clone_from(&saved.maps);
            initial.macro_names.clone_from(&saved.macro_names);
        }
        self.p == initial
    }
    pub(super) fn update_library(&mut self, next: Library) -> bool {
        if let Err(e) = self.commit_library(next) {
            self.info(format!("Could not save profiles. {e:#}"));
            return false;
        }
        true
    }
    fn load_local_profile(&mut self, target: Target, selection: Option<usize>, preview: bool) {
        if !self.save_profile_edits() {
            return;
        }
        let mut next = self.library.clone();
        let p = if let Some(i) = selection {
            let p = next.profiles[i].clone();
            next.selected.insert(target, p.name.clone());
            p
        } else {
            next.selected.remove(&target);
            self.live_profile(target)
        };
        if next == self.library || self.update_library(next) {
            if target == Target::Mouse {
                self.following_slot = false;
                if selection.is_none() && !preview {
                    self.clear_resume(self.pid);
                }
            }
            self.set_editor(p);
            if target == Target::Mouse {
                self.preview_mouse = preview && selection.is_some();
            }
            self.msg = match target {
                Target::V2 => return,
                Target::Dock => {
                    "Loaded in editor. Use … > Device options > Write dock lighting to update the dock."
                }
                Target::Mouse if self.mouse_preview() => {
                    "Preview · Edits stay on this computer. Select the profile in the device menu to activate it."
                }
                Target::Mouse => {
                    "Loaded in editor. Use … > Device options > Write all settings to review the full write."
                }
            }
            .into();
        }
    }
    pub(super) fn live_profile(&self, target: Target) -> Profile {
        self.snap.editor(target)
    }
}

impl App {
    pub(super) fn selector(&mut self, ui: &mut Ui, o: Pos2, target: Target) {
        let mut sub = child(ui, rect(o, 44., 87., 230., 30.), "profile");
        if self.rename_in_selector(
            &mut sub,
            Group::Dedicated(target),
            if target == Target::Dock { DOCK } else { WIRED },
        ) {
            return;
        }
        let mut load = None;
        let mut manage = false;
        let mut import = false;
        let selected = self.editing_profile(target);
        let live = selected.is_none();
        let label = self.profile_caption(target);
        let mut preview = false;
        ComboBox::from_id_salt(("profiles", target as u8))
            .width(230.)
            .truncate()
            .selected_text(if target == Target::Mouse && self.live_mouse() {
                trf!("{0} · Local", label)
            } else if target == Target::Mouse && self.online && self.mouse_preview() {
                trf!("{0} · Preview", label)
            } else {
                label.to_owned()
            })
            .show_ui(&mut sub, |ui| {
                ui.set_min_width(218.);
                if ui
                    .selectable_label(
                        live,
                        if target == Target::Dock {
                            tr("On dock")
                        } else {
                            tr("On mouse")
                        },
                    )
                    .clicked()
                {
                    load = Some(None);
                }
                for (i, p) in self
                    .library
                    .profiles
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.target == target)
                {
                    let id = (target == Target::Mouse)
                        .then(|| {
                            self.library
                                .onboard
                                .iter()
                                .find_map(|(&id, n)| (n == &p.name).then_some(id))
                        })
                        .flatten();
                    let text = match id {
                        Some(slot)
                            if self.online
                                && !self.switching.local.contains_key(&WIRED)
                                && slot == self.snap.slot
                                && self.stored_active() =>
                        {
                            trf!("{0}   • Active", p.name)
                        }
                        Some(slot) => trf!("{0}   · Slot {1}", p.name, slot),
                        None if self.switching.local.get(&if target == Target::Dock {
                            DOCK
                        } else {
                            WIRED
                        }) == Some(&p.name) =>
                        {
                            trf!("{0}   • Active", p.name)
                        }
                        None => p.name.clone(),
                    };
                    if ui
                        .selectable_label(selected == Some(p.name.as_str()), text)
                        .clicked()
                    {
                        load = Some(Some(i));
                    }
                }
                ui.separator();
                if target == Target::Mouse
                    && self.online
                    && self.library.profiles.iter().any(|p| p.target == target)
                {
                    ui.menu_button(tr("Preview without switching"), |ui| {
                        for (i, p) in self
                            .library
                            .profiles
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.target == target)
                        {
                            if ui.button(&p.name).clicked() {
                                preview = true;
                                load = Some(Some(i));
                                ui.close();
                            }
                        }
                    });
                }
                manage = ui.button(tr("Manage profiles…")).clicked();
                import = ui.button(tr("Import Razer profiles…")).clicked();
            });
        if let Some(choice) = load {
            if target == Target::Mouse
                && self.defer_assignment(assignment::Leave::MouseProfile(
                    choice.map(|i| self.library.profiles[i].name.clone()),
                    preview,
                ))
            {
                return;
            }
            self.choose_profile_item(target, choice, preview);
        }
        if manage {
            self.go(Screen::Profiles);
        }
        if import {
            self.import_profiles();
        }
    }
    pub(super) fn choose_profile_item(
        &mut self,
        target: Target,
        choice: Option<usize>,
        preview: bool,
    ) {
        if !preview
            && target == Target::Mouse
            && self.online
            && let Some(i) = choice
            && self
                .library
                .onboard
                .values()
                .any(|s| s == &self.library.profiles[i].name)
        {
            self.choose_mouse(i);
        } else if !preview
            && target == Target::Mouse
            && self.online
            && let Some(i) = choice
        {
            if self.pending.is_some() || self.writes.in_progress() || self.confirmation.is_some() {
                self.info(
                    "Wait for the current device change to finish before selecting a profile.",
                );
                return;
            }
            self.activate_mouse(&self.library.profiles[i].name.clone());
        } else if target == Target::Dock
            && let Some(index) = choice
            && !preview
            && self.complete(Section::Lights)
            && route(self.pid).paired().is_some()
            && !self.hardware.lighting_paused(route(self.pid).pid)
            && !self.library.profiles[index].lights.is_empty()
        {
            // Defer replacing the editor and local selection until the dock
            // confirms the write. Cancel must leave the previous profile intact.
            if self.save_profile_edits() {
                self.confirmation = Some(Job::Apply(
                    Section::Lights,
                    Box::new(self.library.profiles[index].clone()),
                    vec![],
                ));
            }
        } else {
            self.load_local_profile(target, choice, preview);
        }
    }

    pub(super) fn dock_activated(&mut self, profile: Profile) {
        self.switching.local.remove(&DOCK);
        if !self.online
            || route(self.pid).paired().is_none()
            || !self.library.profiles.contains(&profile)
            || !profile.lights.iter().all(|(id, l)| {
                self.snap
                    .profile
                    .lights
                    .get(id)
                    .is_some_and(|actual| l.matches_device(actual))
            })
        {
            self.info(
                "Dock lighting changed during selection. Refresh the dock before continuing.",
            );
            return;
        }
        let mut next = self.library.clone();
        next.selected.insert(Target::Dock, profile.name.clone());
        if next == self.library || self.update_library(next) {
            self.switching.local.insert(DOCK, profile.name.clone());
            self.remember_dock_settings(&profile);
            self.set_editor(profile);
        }
    }
    fn import_profiles(&mut self) {
        self.import_source(imports::Source::Profiles);
    }
    pub(super) fn save_profile(&mut self) {
        let target = if matches!(self.page, Screen::DockLighting | Screen::Pairing) {
            Target::Dock
        } else {
            Target::Mouse
        };
        self.save_profile_for(target, None);
    }
    fn save_profile_for(&mut self, target: Target, name: Option<String>) {
        let mut p = if target == Target::Dock {
            self.desk.dock.clone()
        } else {
            self.p.clone()
        };
        if let Some(name) = name {
            p.name = name;
        }
        if p.name.trim().is_empty() || Profile::reserved_name(&p.name) {
            self.go(Screen::Profiles);
            self.info("Enter a profile name, then save a local copy.");
            return;
        }
        if let Err(e) = p.validate(route(DOCK)) {
            self.info(e.to_string());
            return;
        }
        let mut next = self.library.clone();
        next.selected.insert(p.target, p.name.clone());
        if let Some(old) = next
            .profiles
            .iter_mut()
            .find(|q| q.name == p.name && q.target == p.target)
        {
            *old = p.clone();
        } else {
            next.profiles.push(p.clone());
        }
        if self.update_library(next) {
            if target == Target::Mouse {
                self.following_slot = false;
            }
            self.set_editor(p);
            self.msg = "Saved on this computer".into();
        }
    }
    // Dedicated editors and catalog editors share the same visibility rule.
    // An unplugged device with saved work stays manageable in Settings.
    pub(super) fn has_profile_target(&self, target: Target) -> bool {
        if self.library.profiles.iter().any(|p| p.target == target) {
            return true;
        }
        let active = route(self.pid);
        match target {
            Target::Dock => {
                self.hardware.connected.contains(&DOCK)
                    || (self.online && active.paired().is_some())
            }
            Target::Mouse => {
                self.online
                    || active.model.direct_connection(&self.hardware.connected)
                    || self.hardware.paired_routes.iter().any(|id| {
                        let r = route(*id);
                        r.model.key == active.model.key && self.hardware.connected.contains(&r.pid)
                    })
            }
            Target::V2 => {
                self.library.products.contains_key(&NAGA_V2)
                    || self
                        .hardware
                        .connected
                        .iter()
                        .any(|pid| PRODUCTS.get(pid).is_some_and(|p| p.model == NAGA_V2))
            }
        }
    }

    pub(super) fn profile_models(&self) -> BTreeSet<u16> {
        let mut models: BTreeSet<_> = self.library.products.keys().copied().collect();
        // Older releases also stored a V2 preview outside the catalog.
        if self.library.profiles.iter().any(|p| p.target == Target::V2) {
            models.insert(NAGA_V2);
        }
        for pid in &self.hardware.connected {
            if let Some(p) = PRODUCTS.get(pid)
                && !p.dedicated()
                && p.variant != "Shared"
                && p.tabs().len() > 1
            {
                models.insert(p.model);
            }
        }
        models
    }

    fn catalog_profiles(&mut self, ui: &mut Ui, category: ProfileCategory) {
        for model in self
            .profile_models()
            .into_iter()
            .filter(|&model| ProfileCategory::of(model) == category)
        {
            let connection = self.hardware.profile_connection(model);
            let catalog = self.library.products.get(&model);
            let mut names = BTreeSet::new();
            if let Some(set) = catalog {
                names.extend(set.entries.keys());
            }
            if model == NAGA_V2 {
                names.extend(
                    self.library
                        .profiles
                        .iter()
                        .filter(|p| p.target == Target::V2)
                        .map(|p| &p.name),
                );
            }
            let mut load = None;
            let mut open = false;
            let linked_profiles: BTreeSet<_> = names
                .iter()
                .filter_map(|n| {
                    let p = PRODUCTS.get(&connection?)?;
                    self.catalog_selection(p, n).map(|_| n.as_str())
                })
                .collect();
            ui.push_id(("catalog-profiles", model), |ui| {
                profile_row(ui, |ui| {
                    if let Some(p) = PRODUCTS.get(&model) {
                        ui.horizontal(|ui| {
                            let (bounds, _) =
                                ui.allocate_exact_size(vec2(38., 38.), Sense::hover());
                            if !self.photos.draw(ui, p.model, bounds) {
                                self.artwork
                                    .device_symbol(ui, p.family, bounds.center(), 26.);
                            }
                            product_heading(ui, p.name);
                        });
                    } else {
                        heading(ui, &trf!("Device {0}", format_args!("{model:04X}")));
                    }
                    if names.is_empty() {
                        caption(ui, tr("No saved profiles yet."));
                        open = command(ui, tr("Open device")).clicked();
                    }
                    for name in names {
                        ui.push_id(name, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if let Some(set) =
                                    catalog.filter(|set| set.entries.contains_key(name))
                                {
                                    ui.colored_label(
                                        if name == &set.selected { GREEN } else { INK },
                                        name,
                                    );
                                    if connection.is_some() {
                                        let linked = linked_profiles.contains(name.as_str());
                                        if small(ui, if linked { tr("Switch") } else { tr("Load") })
                                            .clicked()
                                        {
                                            load = Some(name.clone());
                                        }
                                    }
                                    names::Dialog::actions(
                                        ui,
                                        Group::Catalog(model),
                                        name,
                                        &self.library,
                                        &mut self.profile_name,
                                    );
                                } else {
                                    ui.label(name);
                                    caption(ui, tr("Older preview"));
                                }
                                if small(ui, tr("Remove")).clicked() {
                                    self.profile_removal =
                                        Some((Group::Catalog(model), name.clone()));
                                }
                            })
                        });
                    }
                })
            });
            if let Some(name) = load
                && let Some(p) = connection.and_then(|pid| PRODUCTS.get(&pid))
            {
                self.select_catalog_profile(p, &name);
                open = true;
            }
            if open && let Some(pid) = connection {
                self.open_product(pid);
            }
        }
    }

    // The visible label can be a remembered selection while the editor is
    // showing a fresh device read. Only reset a genuinely loaded copy.
    fn removal_draft(&self, group: Group, name: &str) -> Option<&Profile> {
        let draft = match group {
            Group::Dedicated(Target::Mouse) => &self.p,
            Group::Dedicated(Target::Dock) => &self.desk.dock,
            _ => return None,
        };
        (draft.name == name).then_some(draft)
    }

    fn removal_discards_edits(&self, group: Group, name: &str) -> bool {
        if group == Group::Dedicated(Target::Mouse) && self.p.name == "On mouse" {
            return self.selected_profile(Target::Mouse).is_some_and(|saved| {
                saved.name == name
                    && (saved.maps != self.p.maps || saved.macro_names != self.p.macro_names)
            });
        }
        let Some(draft) = self.removal_draft(group, name) else {
            return false;
        };
        self.library
            .profiles
            .iter()
            .find(|p| p.target == draft.target && p.name == name)
            .is_some_and(|saved| {
                // Visiting Performance on a cable materializes the fallback rates.
                if saved.wired_rates.is_none() && draft.wired_rates == Some(saved.rates(WIRED)) {
                    let mut original = saved.clone();
                    original.wired_rates = draft.wired_rates;
                    &original != draft
                } else {
                    saved != draft
                }
            })
    }

    // A replacement with the same name has never been activated. Keep
    // other devices' active selections, including same-named profiles.
    fn forget_local_activation(&mut self, model: u16, name: &str) {
        self.switching.local.retain(|pid, selected| {
            selected != name || PRODUCTS.get(pid).is_none_or(|p| p.model != model)
        });
    }

    fn profile_removed(&mut self, group: Group, name: &str, active: bool) {
        self.forget_local_activation(group.model(), name);
        if let Group::Dedicated(target) = group {
            self.follow_mouse_settings(target, name, None);
        }
        if group == Group::Dedicated(Target::Mouse) {
            self.follow_key_link(WIRED, name, None);
        } else if group == Group::Dedicated(Target::Dock) {
            self.follow_key_link(DOCK, name, None);
        }
        if let Group::Dedicated(target) = group
            && active
        {
            self.writes.cancel_target(target);
        }
        if let Group::Catalog(model) = group {
            self.product.forget_profile(model, name, active);
            self.follow_key_link(model, name, None);
            self.hardware.forget_profile(model, name);
        } else if let Some(draft) = self.removal_draft(group, name) {
            self.set_editor(self.live_profile(draft.target));
        } else if active && group == Group::Dedicated(Target::Mouse) && self.p.name == "On mouse" {
            // Only the assignments came from this profile. Keep any edits to
            // lighting, sensitivity and the other live settings.
            self.p.maps.clear();
            self.p.macro_names.clear();
            self.desk.assignment = false;
            self.select_button(self.selected);
        }
        self.msg = format!("Removed local profile “{name}”.");
    }

    pub(super) fn confirm_profile_removal(&mut self, ctx: &Context) {
        let Some((group, name)) = &self.profile_removal else {
            return;
        };
        let device = match group {
            Group::Dedicated(target) => self.profile_device_name(*target),
            Group::Catalog(model) => PRODUCTS.get(model).map_or(tr("this device"), |p| p.name),
        };
        let legacy = *group == Group::Catalog(NAGA_V2)
            && self
                .library
                .products
                .get(&NAGA_V2)
                .is_some_and(|set| set.entries.contains_key(name))
            && self
                .library
                .profiles
                .iter()
                .any(|p| p.target == Target::V2 && p.name == *name);
        let discard = self.removal_discards_edits(*group, name);
        let used = if let Group::Catalog(model) = group {
            self.library
                .products
                .get(model)
                .and_then(|p| crate::product::keymaps::in_use(p, name))
        } else {
            None
        };
        let modal = Modal::new(Id::new("remove-local-profile")).show(ctx, |ui| {
            ui.set_width(420.);
            heading(ui, tr("Remove local profile?"));
            ui.label(format!("{device}  ·  {name}"));
            if let Some(reason)=used{ ui.label(notice(reason));return (command(ui,tr("Close")).clicked(),false); }
            caption(ui, tr("This removes the profile and its assignments from this computer. Your macros, other devices and onboard settings stay unchanged."));
            if legacy {
                caption(ui, tr("This also removes the older preview copy of this profile."));
            }
            if discard {
                ui.label(tr("This profile has unsaved edits. Cancel and save a copy under another name to keep them."));
            }
            let remove = if discard { tr("Remove and discard edits") } else { tr("Remove") };
            ui.horizontal(|ui| (command(ui, tr("Cancel")).clicked(), command(ui, remove).clicked())).inner
        });
        let (cancel, confirm) = modal.inner;
        if cancel || modal.should_close() {
            self.profile_removal = None;
        } else if confirm && let Some((group, name)) = self.profile_removal.take() {
            let mut next = self.library.clone();
            let active = match group {
                Group::Catalog(model) => next
                    .products
                    .get(&model)
                    .is_some_and(|set| set.selected == name),
                Group::Dedicated(target) => self
                    .selected_profile(target)
                    .is_some_and(|p| p.name == name),
            };
            if group.remove(&mut next, &name) && self.update_library(next) {
                self.profile_removed(group, &name, active);
            }
        }
    }

    pub(super) fn profiles(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            heading(ui, tr("Local profiles"));
            ui.horizontal_wrapped(|ui| {
                if command(ui, tr("Import Razer profiles")).clicked() {
                    self.import_profiles();
                }
                self.profile_file_buttons(ui, None);
            });
            if let Some(e) = &self.load_error {
                ui.colored_label(GREEN, notice(e));
                if command(ui, tr("Review recovery")).clicked() {
                    self.review_recovery();
                }
            } else if self.library.profiles.is_empty() && self.library.products.is_empty() {
                caption(
                    ui,
                    tr("Open a device to create a profile or import your existing profiles."),
                );
            }
        });
        let mut load = None;
        compact_card(ui, |ui| {
            heading(ui, tr("Devices"));
            for category in ProfileCategory::ALL {
                let dedicated = (category == ProfileCategory::Mouse
                    && self.has_profile_target(Target::Mouse))
                    || (category == ProfileCategory::Dock && self.has_profile_target(Target::Dock));
                if !dedicated
                    && !self
                        .profile_models()
                        .into_iter()
                        .any(|model| ProfileCategory::of(model) == category)
                {
                    continue;
                }
                ui.add_space(3.);
                ui.label(RichText::new(category.label()).strong());
                for target in [Target::Mouse, Target::Dock] {
                    if !self.has_profile_target(target)
                        || category
                            != if target == Target::Mouse {
                                ProfileCategory::Mouse
                            } else {
                                ProfileCategory::Dock
                            }
                    {
                        continue;
                    }
                    ui.push_id(("dedicated-profile", target as u8), |ui| profile_row(ui, |ui| {
                        ui.horizontal(|ui| {
                            let pid = if target == Target::Dock {
                                DOCK
                            } else {
                                route(self.pid).model.cable().map_or(self.pid, |r| r.pid)
                            };
                            if let Some(p) = PRODUCTS.get(&pid) {
                                let (bounds, _) = ui.allocate_exact_size(vec2(38., 38.), Sense::hover());
                                if !self.photos.draw(ui, p.model, bounds) {
                                    self.artwork
                                        .device_symbol(ui, p.family, bounds.center(), 26.);
                                }
                            }
                            product_heading(ui, self.profile_device_name(target));
                        });
                        ui.horizontal_wrapped(|ui| {
                            // Typing a prospective name must not redirect Customize
                            // edits to a different profile before a successful save.
                            let mut name = self.save_as.get(&target).cloned().unwrap_or_else(|| {
                                self.editing_profile(target).unwrap_or_default().to_owned()
                            });
                            if ui
                                .add(
                                    TextEdit::singleline(&mut name)
                                        .id_salt(("save-profile", target as u8))
                                        .hint_text(tr("Profile name"))
                                        .desired_width(212.),
                                )
                                .changed()
                            {
                                self.save_as.insert(target, name.clone());
                            }
                            let update = self
                                .library
                                .profiles
                                .iter()
                                .any(|p| p.target == target && p.name == name);
                            if command(
                                ui,
                                if update {
                                    tr("Update profile")
                                } else {
                                    tr("Save as new")
                                },
                            )
                            .clicked()
                            {
                                self.save_profile_for(target, Some(name));
                            }
                            if target == Target::Mouse
                                && !self.mouse_preview()
                                && self.needs_apply(Section::All)
                                && primary(ui, tr("Write all settings…"), self.complete(Section::All))
                            {
                                self.apply(Section::All);
                            }
                        });
                        if target == Target::Mouse {
                            caption(
                                ui,
                                tr(
                                    "Save in Customize updates one button in the selected profile and on the connected mouse. Update profile saves all editor settings locally.",
                                ),
                            );
                        }
                        let selected = self.profile_label(target).to_owned();
                        let mut empty = true;
                        for (i, p) in self
                            .library
                            .profiles
                            .iter()
                            .enumerate()
                            .filter(|(_, p)| p.target == target)
                        {
                            empty = false;
                            let can_switch = self.mouse_selection(i).is_some();
                            ui.push_id(i, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&p.name).color(if selected == p.name {
                                        GREEN
                                    } else {
                                        INK
                                    }));
                                    if small(ui, if can_switch { tr("Switch") } else { tr("Load") })
                                        .clicked()
                                    {
                                        load = Some((target, i, can_switch));
                                    }
                                    if can_switch && small(ui, tr("Preview")).clicked() {
                                        load = Some((target, i, false));
                                    }
                                    if target != Target::Dock {
                                        caption(
                                            ui,
                                            trf!(
                                                "{0} DPI  ·  {1} Hz  ·  {2} macros",
                                                p.stages[p.active][0],
                                                p.hz,
                                                p.macro_names.len()
                                            ),
                                        );
                                    }
                                    names::Dialog::actions(
                                        ui,
                                        Group::Dedicated(target),
                                        &p.name,
                                        &self.library,
                                        &mut self.profile_name,
                                    );
                                    if small(ui, tr("Remove")).clicked() {
                                        self.profile_removal =
                                            Some((Group::Dedicated(target), p.name.clone()));
                                    }
                                });
                            });
                        }
                        if empty {
                            caption(ui, tr("No saved profiles yet."));
                        }
                    }));
                }
                self.catalog_profiles(ui, category);
            }
        });
        if let Some((target, i, switch)) = load {
            if switch {
                self.choose_mouse(i);
            } else {
                self.load_local_profile(target, Some(i), self.mouse_selection(i).is_some());
            }
            self.go(match target {
                Target::Mouse => Screen::Customize,
                Target::V2 => Screen::Product,
                Target::Dock => Screen::DockLighting,
            });
        }
    }
}

#[cfg(test)]
mod tests;

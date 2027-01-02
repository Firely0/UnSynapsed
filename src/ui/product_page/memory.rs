//! Persistent writes have a separate, device-backed preview. The local
//! profile picker never authorizes an overwrite or an upload.
use super::*;
use crate::catalog::onboard::{self as storage, Inventory, Request, Response, Review, Source};
use std::collections::BTreeMap;

#[derive(Default)]
pub(in crate::ui) struct Dialog {
    pub open: bool,
    inventory: Option<Inventory>,
    owner: Option<InventoryOwner>,
    maps: Option<storage::keymap::Maps>,
    review: Option<Box<Review>>,
    allow_target: bool,
    message: String,
    pub(in crate::ui) active: Option<u8>,
}

// The status menu can still use a verified capacity after this window
// closes. A matching active slot alone cannot identify the old directory.
#[derive(Clone, Copy, PartialEq, Eq)]
struct InventoryOwner {
    source: games::Source,
    plate: Option<u8>,
}

impl InventoryOwner {
    fn capture(app: &App, pid: u16) -> Self {
        Self {
            source: games::Source::capture(app, PRODUCTS[&pid].model, pid),
            plate: app.hardware.plates.get(&pid).copied(),
        }
    }
}

pub(super) fn available(p: &Product) -> bool {
    storage::spec(p.pid).is_some() || storage::bluetooth(p.pid)
}

impl App {
    fn current_inventory(&self, pid: u16) -> bool {
        self.inventory_available()
            && self.hardware.connected.contains(&pid)
            && self.product.memory.owner == Some(InventoryOwner::capture(self, pid))
    }

    pub(in crate::ui) fn recheck_catalog_inventory(&mut self) {
        if let Some(inv) = &self.product.memory.inventory
            && !self.current_inventory(inv.pid)
        {
            self.product.memory.invalidate();
        }
    }

    pub(in crate::ui) fn reviewed_capacity(&self, pid: u16, slot: &Slot) -> Option<String> {
        let inv = self.product.memory.inventory.as_ref()?;
        (inv.pid == pid
            && self.current_inventory(pid)
            && inv.key(inv.active).as_ref().ok() == Some(slot))
        .then(|| crate::ui::onboard::capacity(pid, inv.capacity, &inv.slots))
    }
}

// Controller slots are factory presets. A gap in the reported IDs is not
// an invitation to create a profile there, even below the highest ID.
fn slot_rows(
    pid: u16,
    capacity: u8,
    slots: &BTreeMap<u8, String>,
) -> impl Iterator<Item = (u8, Option<&str>)> {
    let presets = storage::spec(pid).is_some_and(|s| s.controller());
    (1..=capacity).filter_map(move |id| {
        let name = slots.get(&id).map(String::as_str);
        (!presets || name.is_some()).then_some((id, name))
    })
}

fn source(lib: &Library, p: &Product) -> Option<Source> {
    let set = lib.products.get(&p.model)?;
    source_from(lib, p, set)
}
pub(in crate::ui) fn named_source(lib: &Library, p: &Product, name: &str) -> Option<Source> {
    let mut set = lib.products.get(&p.model)?.clone();
    name.clone_into(&mut set.selected);
    source_from(lib, p, &set)
}
fn source_from(lib: &Library, p: &Product, set: &Profiles) -> Option<Source> {
    Some(Source {
        pid: p.pid,
        name: set.selected.clone(),
        dial: storage::inputs::preset(p, set),
        tuning: storage::analog::project(p, set),
        layers: set.entries.get(&set.selected)?.clone(),
        settings: storage::project(p, set, hardware::editor_settings(set, p)),
        macros: lib.macros.clone(),
    })
}

impl App {
    pub(in crate::ui) fn inactive_catalog_edit(&self, job: &Job) -> bool {
        let pid = match job {
            Job::Boss(_) => crate::product::boss::MODEL,
            Job::StoreButton(plan) => plan.target().pid,
            // Regular button edits use bank zero. Perfect 180 transitions
            // also touch a stored assignment and need the linked slot.
            Job::Button(target, Some(edit), ..) => {
                if self.live_catalog_profile(target.pid) && !edit.touches_turn() {
                    return false;
                }
                target.pid
            }
            Job::Emote(Some(_)) => crate::catalog::emote::PID,
            Job::Switchblade(unit, _) => unit.pid,
            Job::Freyja(request) => request.pid,
            Job::Oled(r) if r.edit.is_some() => r.pid,
            Job::Controller(pid, _) => *pid,
            Job::ReturnXbox(r) => r.unit().pid,
            Job::ControllerLed(r) => r.unit().pid,
            Job::ControllerPulse(r) => r.unit().pid,
            Job::SampleSurface(r) => r.pid,
            Job::PlayFire(review, _) => review.unit().pid,
            Job::QuickLighting(plan) => plan.pid,
            Job::TestHeadsetColors(review) => review.unit().pid,
            Job::PlayHeadset { sample, .. } => sample.unit().pid,
            Job::CalibrateKeys(r) if !r.reads_only() => r.pid,
            Job::Actuation(r) if r.edit.is_some() => r.pid,
            Job::Change(change) => change.pid,
            Job::ManualRate(change, _) => return self.polling_preview(change.pid),
            Job::SystemAudio(r) if r.edit.is_some() => r.pid,
            Job::SampleRate(r, _) if r.edit.is_some() => r.pid,
            Job::Polling(rule, _) | Job::ReviseRate(_, rule) => {
                return self.polling_preview(rule.pid);
            }
            Job::LightingRule(rule) if rule.target.is_some() => rule.pid,
            Job::PowerLight(r) if r.action != crate::catalog::system::follow::Action::Stop => r.pid,
            _ => return false,
        };
        self.catalog_preview(pid)
    }
    pub(in crate::ui) fn linked_catalog_slot(&self, pid: u16) -> Option<u8> {
        let id = self.active_catalog_slot(pid)?;
        let key = self.switching.identities.get(&pid).filter(|s| s.id == id)?;
        self.catalog_slot_profile(pid, key).map(|_| id)
    }
    // A Studio panel has its own verified slot, even if this device's
    // control editor hasn't been opened since the app started.
    pub(in crate::ui) fn catalog_slot_profile(&self, pid: u16, key: &Slot) -> Option<&str> {
        let id = key.id;
        let set = self.library.products.get(&PRODUCTS.get(&pid)?.model)?;
        let name = set.onboard.get(&id)?;
        let expected = if storage::bluetooth(pid) {
            Slot::named(id, &format!("Profile {id}"))
        } else {
            set.stored_slots
                .get(&id)
                .cloned()
                .unwrap_or_else(|| Slot::named(id, if id == 1 { "Default" } else { name }))
        };
        expected.matches(key).then_some(name.as_str())
    }
    pub(in crate::ui) fn live_catalog_profile(&self, pid: u16) -> bool {
        self.hardware.connected.contains(&pid)
            && !(self.product.opened(pid) && self.product.preview && self.product.edit_locally)
            && self.switching.local.get(&pid).is_some_and(|active| {
                PRODUCTS
                    .get(&pid)
                    .and_then(|p| self.library.products.get(&p.model))
                    .is_some_and(|set| {
                        set.selected == *active
                            && set.entries.contains_key(active)
                            && !set.onboard.values().any(|n| n == active)
                    })
            })
    }
    pub(in crate::ui) fn catalog_preview(&self, pid: u16) -> bool {
        (self.product.edit_locally && self.product.preview && self.product.opened(pid))
            || self.catalog_inactive(pid, true)
    }
    // Background sessions follow the actual slot and its identity even
    // while a different product's editor is open.
    pub(in crate::ui) fn catalog_inactive(&self, pid: u16, editing: bool) -> bool {
        self.inactive_profile(pid, editing, None)
    }
    pub(in crate::ui) fn local_playback_inactive(&self, pid: u16) -> bool {
        let target = self.local_approvals().get(&pid).and_then(|a| a.selection());
        self.inactive_profile(pid, false, target)
    }
    fn inactive_profile(&self, pid: u16, editing: bool, target: Option<&str>) -> bool {
        // Approved local playback follows a deliberate selection even
        // when a different profile owns the underlying hardware slot.
        if !editing
            && target.map_or_else(
                || self.live_catalog_profile(pid),
                |name| {
                    self.switching.local.get(&pid).is_some_and(|n| n == name)
                        && PRODUCTS
                            .get(&pid)
                            .and_then(|p| self.library.products.get(&p.model))
                            .is_some_and(|set| {
                                set.entries.contains_key(name)
                                    && !set.onboard.values().any(|n| n == name)
                            })
                },
            )
        {
            return false;
        }
        let Some(p) = PRODUCTS.get(&pid).filter(|p| {
            storage::spec(p.pid).is_some_and(|s| s.slots > 1) || storage::bluetooth(p.pid)
        }) else {
            return false;
        };
        if !self.hardware.connected.contains(&pid) {
            return false;
        }
        self.library.products.get(&p.model).is_some_and(|set| {
            let active = self.active_catalog_slot(pid);
            let target = target.unwrap_or(&set.selected);
            let tracked = set.onboard.values().any(|name| name == target)
                || set
                    .keymaps
                    .values()
                    .any(|m| m.values().any(|n| n == target))
                || active.is_some_and(|id| set.onboard.contains_key(&id));
            tracked
                && ((editing && (self.product.preview || !self.product.opened(pid)))
                    || self
                        .linked_catalog_slot(pid)
                        .and_then(|id| set.onboard.get(&id))
                        .map(String::as_str)
                        != Some(target))
        })
    }
    pub(in crate::ui) fn active_catalog_slot(&self, pid: u16) -> Option<u8> {
        if self.hardware.inventory_failed() {
            return None;
        }
        self.switching.observed.get(&pid).copied().or_else(|| {
            self.product
                .opened(pid)
                .then_some(self.product.memory.active)
                .flatten()
        })
    }
    pub(super) fn open_catalog_memory(&mut self, p: &Product) {
        self.product.memory = Dialog {
            open: true,
            ..Default::default()
        };
        if self.hardware.connected.contains(&p.pid) && self.pending.is_none() {
            self.send(Job::Memory(Request::Inspect(p.pid)));
        }
    }
    pub(in crate::ui) fn catalog_memory_open(&self, pid: u16) -> bool {
        self.product.opened(pid) && self.product.memory.open
    }

    pub(in crate::ui) fn discard_catalog_review(&mut self, pid: u16, pending: bool) {
        if self.catalog_memory_open(pid) && (pending || self.product.memory.review.is_some()) {
            self.product.memory.invalidate();
        }
    }

    pub(in crate::ui) fn catalog_slot(&mut self, pid: u16, slot: u8, key: Option<Slot>) {
        let was_local = self.live_catalog_profile(pid);
        let changed = self.switching.observe(pid, slot, key);
        if changed {
            self.studio
                .check_panel_slot(pid, self.switching.identities.get(&pid));
        }
        let linked = self.linked_catalog_slot(pid) == Some(slot);
        if !self.product.opened(pid) {
            return;
        }
        // Reopening the dashboard card ends explicit preview. The slot
        // may have stayed the same while a different draft was selected.
        if changed && was_local && !self.switching.local.contains_key(&pid) {
            self.product.preview = false;
        }
        let follow = linked
            && !self.live_catalog_profile(pid)
            && !self.product.preview
            && self.product.editing.is_none()
            && !self.product.manage
            && self
                .library
                .products
                .get(&PRODUCTS[&pid].model)
                .is_some_and(|set| {
                    set.onboard
                        .get(&slot)
                        .is_some_and(|name| name != &set.selected && set.entries.contains_key(name))
                });
        let dialog = &mut self.product.memory;
        if dialog.active.replace(slot) == Some(slot) && !changed && !follow {
            return;
        }
        if dialog
            .inventory
            .as_ref()
            .is_some_and(|inv| inv.active != slot || changed)
        {
            dialog.inventory = None;
            dialog.owner = None;
            dialog.maps = None;
            dialog.review = None;
            dialog.message = "The active slot changed. Refresh the list before continuing.".into();
        }
        self.product.live = None;
        self.product.switches.invalidate();
        self.hardware.forget_reading(pid);
        if self.hardware.selected == Some(pid) {
            self.hardware.readings.clear();
            self.hardware.message = format!("Slot {slot} is active.");
            self.hardware.queue_read(pid);
        }
        let p = &PRODUCTS[&pid];
        if follow
            && let Some(set) = self.library.products.get(&p.model)
            && let Some(local) = set.onboard.get(&slot)
        {
            let mut next = self.library.clone();
            next.products.entry(p.model).or_default().selected = local.clone();
            if self.update_library(next) {
                self.product.profile_selected();
            }
        }
    }

    pub(in crate::ui) fn catalog_memory_received(
        &mut self,
        pid: u16,
        result: Result<Response, String>,
    ) {
        let visible = self.product.opened(pid);
        self.hardware.forget_reading(pid);
        if self.hardware.selected == Some(pid) {
            self.hardware.message.clear();
            self.hardware.readings.clear();
        }
        if visible {
            self.product.live = None;
        }
        let mut maps = None;
        let (inventory, message) = match result {
            Err(e) => {
                if visible && self.product.memory.open {
                    self.product.memory = Dialog {
                        open: true,
                        message: e,
                        ..Default::default()
                    };
                } else {
                    self.info(e);
                }
                return;
            }
            Ok(Response::Exported(inv, snapshot, warnings)) => {
                if visible && self.product.memory.open && inv.pid == pid {
                    self.product.memory.open = false;
                    let editor = crate::profile_file::backup::catalog_pid(PRODUCTS[&pid].model);
                    self.export_snapshot(*snapshot, editor, warnings);
                }
                return;
            }
            Ok(Response::Preview(plan)) => {
                if visible && self.product.memory.open {
                    self.product.memory.owner = Some(InventoryOwner::capture(self, pid));
                    self.product.memory.inventory = Some(plan.inventory.clone());
                    self.product.memory.review = Some(plan);
                    self.product.memory.message.clear();
                }
                return;
            }
            Ok(Response::Thumbstick(state)) => {
                if visible {
                    self.product.joystick = Some(state);
                    self.product.joystick_mode = state.mode();
                }
                return;
            }
            Ok(Response::Inventory(inv)) => (inv, String::new()),
            Ok(Response::Keymaps(inv, current, switched)) => {
                let mut message = String::new();
                if switched {
                    let id = current.active;
                    message = format!("Switched to keymap {id} in slot {}.", current.slot);
                    let mut next = self.library.clone();
                    let mut linked = false;
                    if let Some(set) = next.products.get_mut(&PRODUCTS[&pid].model) {
                        linked = set.follow_keymap(current.slot, id);
                        if next != self.library {
                            if self.update_library(next) {
                                if linked && visible {
                                    self.product.profile_selected();
                                }
                            } else {
                                message.push_str("\nCould not save the local selection.");
                            }
                        }
                    }
                    if !linked {
                        message.push_str(
                            "\nNo linked local profile. The editor still shows your last selection.",
                        );
                    }
                }
                maps = Some(current);
                (inv, message)
            }
            Ok(Response::Stored {
                inventory: inv,
                name,
                slot,
                keymap: map,
                partial,
            }) => {
                if slot == inv.active {
                    self.switching.clear_local(pid);
                }
                let mut next = self.library.clone();
                let model = PRODUCTS[&pid].model;
                let recorded = if let Some(set) = next.products.get_mut(&model)
                    && set.entries.contains_key(&name)
                {
                    set.link_slot(slot, map, name.clone());
                    if let Ok(key) = inv.key(slot) {
                        set.stored_slots.insert(slot, key);
                    }
                    self.update_library(next)
                } else {
                    false
                };
                let note = if !recorded {
                    "\nCould not save the local slot link."
                } else if slot != inv.active {
                    "\nChoose Activate to use it."
                } else {
                    if visible && self.library.products[&model].selected == name {
                        self.product.preview = false;
                        self.product.edit_locally = false;
                    }
                    ""
                };
                let message = if partial {
                    format!(
                        "Saved and verified the reviewed changes for “{name}” in slot {slot}. Excluded items stayed local.{note}"
                    )
                } else {
                    format!("Saved and verified “{name}” in slot {slot}.{note}")
                };
                (inv, message)
            }
            Ok(Response::Switched(inv)) => {
                let p = &PRODUCTS[&pid];
                // Activate in this dialog bypasses the normal switch queue.
                // Supersede the old restart choice even for an unlinked slot.
                self.supersede_switch(pid, p.model, true);
                self.switching.clear_local(pid);
                let key = inv.key(inv.active).ok();
                if !crate::catalog::restore::firmware_profiles(p.model) {
                    if let Some(actual) = &key
                        && let Some(selection) = self.catalog_slot_selection(p, inv.active)
                        && selection.slot.matches(actual)
                        && self.library.products[&p.model]
                            .entries
                            .contains_key(&selection.name)
                    {
                        // Older links only carried a label. Pin the identity
                        // the user just selected, as the header selector does.
                        if selection.slot != *actual && !storage::bluetooth(pid) {
                            let mut next = self.library.clone();
                            next.products
                                .entry(p.model)
                                .or_default()
                                .stored_slots
                                .insert(inv.active, actual.clone());
                            self.update_library(next);
                        }
                        self.remember_stored(&selection, actual.clone());
                    } else {
                        self.clear_resume(pid);
                    }
                }
                if visible {
                    self.product.memory.active = None;
                    self.product.preview = false;
                    self.product.edit_locally = false;
                }
                self.catalog_slot(pid, inv.active, key);
                let id = inv.active;
                (inv, format!("Switched to slot {id}."))
            }
        };
        self.switching
            .observe(pid, inventory.active, inventory.key(inventory.active).ok());
        self.hardware.queue_read(pid);
        if visible && self.product.memory.open {
            self.product.memory = Dialog {
                open: true,
                active: Some(inventory.active),
                inventory: Some(inventory),
                owner: Some(InventoryOwner::capture(self, pid)),
                maps,
                message,
                review: None,
                allow_target: false,
            };
        } else if maps.is_some() {
            self.msg = message;
        } else if !message.is_empty() {
            self.info(message);
        }
    }

    pub(super) fn show_catalog_memory(&mut self, ctx: &Context, p: &Product) {
        self.recheck_profile_review();
        self.recheck_catalog_inventory();
        if self.report.showing() {
            return;
        }
        let connected = self.hardware.connected.contains(&p.pid);
        let busy = self.pending.is_some();
        let mut request = None;
        let modal = Modal::new(Id::new(("catalog-memory", p.pid))).show(ctx, |ui| {
            ui.set_width(530.);
            heading(ui, tr("Onboard profiles"));
            ui.label(p.name);
            ui.separator();
            if !connected {
                ui.label(tr(
                    "Connect this device and refresh Devices & Modules to read onboard memory.",
                ));
            } else if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Waiting for the device…"));
                });
            } else {
                request = ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 210.).max(120.))
                    .id_salt(("slots", self.product.memory.review.is_some()))
                    .show(ui, |ui| {
                        let warning = self.hardware.lighting_save_warning(
                            p.pid,
                            tr("This profile includes lighting. Enable Manage device lighting in Settings to save it to the device."),
                        );
                        self.product.memory.contents(ui, p, &self.library, warning)
                    })
                    .inner;
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!busy && connected, Button::new(tr("Refresh")))
                    .clicked()
                {
                    request = Some(Request::Inspect(p.pid));
                }
                if !busy && !self.product.memory.message.is_empty() && self.product.memory.inventory.is_none() {
                    self.device_report_button(ui, Some(p.pid));
                }
                ui.add_enabled(!busy, Button::new(tr("Close"))).clicked()
            })
            .inner
        });
        if !busy && (modal.inner || modal.should_close()) {
            self.product.memory.open = false;
            self.product.memory.review = None;
        }
        if let Some(req) = request {
            self.send(Job::Memory(req));
        }
    }
}

impl Dialog {
    fn invalidate(&mut self) {
        *self = Self {
            open: self.open,
            message: "The device or profile changed. Review it again.".into(),
            ..Default::default()
        };
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        lib: &Library,
        lighting_warning: Option<&'static str>,
    ) -> Option<Request> {
        if !self.message.is_empty() {
            ui.label(notice(&self.message));
            ui.add_space(8.);
        }
        if let Some(review) = &self.review {
            let mut back = false;
            let upload = summary(ui, p, review);
            let unchanged = source(lib, p).as_ref() == Some(&review.source);
            if !unchanged {
                ui.label(tr(
                    "The local profile changed. Go back and review it again.",
                ));
            }
            let warning = lighting_warning.filter(|_| review.settings.has_lighting());
            if let Some(warning) = warning {
                ui.label(warning);
            }
            let store = ui
                .horizontal_wrapped(|ui| {
                    back = ui.button(tr("Back")).clicked();
                    let label = if upload {
                        tr("Upload macros and save to device")
                    } else {
                        tr("Save to device")
                    };
                    ui.add_enabled(unchanged && warning.is_none(), Button::new(label))
                        .clicked()
                })
                .inner;
            if back {
                self.review = None;
            }
            return store
                .then(|| self.review.take().map(Request::Store))
                .flatten();
        }
        let inv = self.inventory.as_ref()?;
        let set = lib.products.get(&p.model);
        caption(
            ui,
            crate::ui::onboard::capacity(inv.pid, inv.capacity, &inv.slots),
        );
        let local = set.map_or(tr("Default"), |s| s.selected.as_str());
        let wireless = storage::bluetooth(p.pid);
        if wireless {
            ui.label(tr("Use USB or the receiver to save or export profiles."));
        } else {
            ui.label(trf!("Selected local profile · {0}", local));
            ui.label(tr("Review reads the assignments and settings for this connection. You confirm each save before the profile changes."));
            caption(
                ui,
                tr(
                    "Export copies supported slot settings, assignments and referenced macros without switching profiles.",
                ),
            );
            if p.pid == storage::joystick::PID {
                check_option(
                    ui,
                    &mut self.allow_target,
                    tr("Allow temporary keymap selection"),
                );
                caption(
                    ui,
                    tr(
                        "If needed, address the slot’s active keymap during review and save, then restore the previous address. Your active keymap stays the same.",
                    ),
                );
            }
        }
        if inv.driver {
            ui.label(tr("Saving or activating a profile switches this device to standalone mode. Close other device software first."));
        }
        if inv.capacity > 1 && !wireless && inputs::volume_wheel(p).is_some() {
            if inv.driver {
                caption(
                    ui,
                    tr(
                        "Keyboard in driver mode. If the wheel scrolls, close Synapse and choose Activate standalone on the active slot. This keeps the same profile.",
                    ),
                );
            } else {
                caption(ui, tr("Keyboard in standalone mode."));
            }
        }
        if storage::spec(p.pid).is_some_and(|s| s.controller()) {
            caption(
                ui,
                tr("Only slots reported by the controller are shown. Saving keeps the slot name."),
            );
        } else if inv.capacity == 1 {
            ui.label(tr("This device stores one profile."));
        }
        let mut request = None;
        for (slot, stored) in slot_rows(p.pid, inv.capacity, &inv.slots) {
            let link = set.and_then(|s| {
                let name = s.onboard.get(&slot)?;
                if !wireless
                    && let Some(expected) = s.stored_slots.get(&slot)
                    && !expected.matches(&inv.key(slot).ok()?)
                {
                    return None;
                }
                Some(name)
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let label = match stored {
                    None => tr("Empty"),
                    Some("") => tr("Unnamed"),
                    Some(name) => name,
                };
                ui.strong(format!("{slot}   {label}"));
                if let Some(name) = link.filter(|n| stored.is_some() && **n != label) {
                    ui.label(format!("· {name}"));
                }
                if inv.active == slot {
                    ui.colored_label(GREEN, tr("Active"));
                }
                if stored.is_some()
                    && inv.capacity > 1
                    && (inv.active != slot || inv.driver)
                    && ui
                        .button(if inv.driver {
                            tr("Activate standalone")
                        } else {
                            tr("Activate")
                        })
                        .clicked()
                {
                    request = Some(Request::Activate(inv.clone(), slot));
                }
                if !wireless && stored.is_some() && ui.button(tr("Export…")).clicked() {
                    request = Some(Request::Export(inv.clone(), slot));
                }
                if !wireless && ui.button(tr("Review save")).clicked() {
                    if let Some(profile) = source(lib, p) {
                        request = Some(Request::Review(Box::new(profile), slot, self.allow_target));
                    } else {
                        self.message =
                            tr("Save an assignment or setting to a local profile first.").into();
                    }
                }
                if p.pid == storage::joystick::PID
                    && inv.active == slot
                    && ui.button(tr("Read keymaps")).clicked()
                {
                    request = Some(Request::Keymaps(inv.clone(), None));
                }
            });
            if let Some(maps) = self
                .maps
                .as_ref()
                .filter(|m| m.slot == slot && inv.active == slot)
            {
                ui.indent(("stored-keymaps", slot), |ui| {
                    caption(
                        ui,
                        if inv.driver {
                            tr("Activate standalone before switching keymaps.")
                        } else {
                            tr("Switching selects an existing keymap on the device. Review save targets the active keymap.")
                        },
                    );
                    for entry in &maps.entries {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{}   {}", entry.id, entry.name));
                            if let Some(name) = set.and_then(|s| s.keymaps.get(&slot)?.get(&entry.id)) {
                                caption(ui, format!("· {name}"));
                            }
                            if entry.id == maps.active {
                                ui.colored_label(GREEN, tr("Active"));
                            } else if !inv.driver && ui.button(tr("Switch keymap")).clicked() {
                                request = Some(Request::Keymaps(inv.clone(), Some((maps.clone(), entry.id))));
                            }
                        });
                    }
                });
            }
        }
        request
    }
}

pub(in crate::ui) fn summary(ui: &mut Ui, p: &Product, review: &Review) -> bool {
    ui.strong(trf!(
        "Save “{0}” to slot {1}?",
        review.source.name,
        review.slot
    ));
    let inv = &review.inventory;
    caption(
        ui,
        crate::ui::onboard::capacity(inv.pid, inv.capacity, &inv.slots),
    );
    if let Some(label) = review.inventory.slots.get(&review.slot) {
        if label.is_empty() {
            ui.label(tr(
                "Replace the listed settings and assignments. Keep all other inputs.",
            ));
        } else {
            ui.label(trf!("Replace the listed settings and assignments in “{0}”. Keep the slot name and all other inputs.", label));
        }
    } else {
        ui.label(tr(
            "Create a profile in this empty slot. Unspecified controls keep their initial values.",
        ));
    }
    crate::ui::onboard::standalone_heading(ui);
    ui.label(trf!(
        "Assignments {0} · Settings {1}",
        review.key_count(),
        review.settings.len() + usize::from(review.dial.is_some()) + review.tuning.included().len()
    ));
    if let Some(id) = review.keymap() {
        ui.label(trf!("Target keymap · {0}", id));
    }
    for item in review.tuning.included() {
        ui.label(notice(item));
    }
    if let Some(plan) = &review.dial {
        ui.label(trf!(
            "Command dial · {0} (both directions)",
            tr(plan.label())
        ));
    }
    for item in &review.settings.included {
        ui.label(notice(item));
    }
    if review.restores_cycle() {
        ui.strong(tr("Cycle up will replace both the Standard and HyperShift assignments on the profile button."));
    }
    if review.key_count() > 0 {
        ui.collapsing(tr("Button assignments"), |ui| {
            for (layer, map) in review.source.layers.iter().enumerate() {
                for (id, assignment) in map {
                    if let Some(input) = p.layout().buttons.iter().find(|b| b.id == *id)
                        && review.includes_key(input, layer == 1)
                    {
                        let mode = if layer == 1 {
                            "HyperShift"
                        } else {
                            tr("Standard")
                        };
                        ui.label(format!(
                            "{mode} · {} · {} → {}",
                            notice(&input.view),
                            input_caption(&input.label),
                            assignment_text(assignment, p)
                        ));
                    }
                }
            }
        });
    }
    if !review.skipped.is_empty() {
        ui.strong(tr("Kept locally · excluded from this save"));
        for item in &review.skipped {
            ui.label(notice(item));
        }
    }
    if !review.settings.skipped.is_empty() {
        ui.label(trf!(
            "Excluded from storage · {0}",
            review
                .settings
                .skipped
                .iter()
                .map(notice)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let missing = review.missing().cloned().collect::<Vec<_>>();
    if !missing.is_empty() {
        ui.colored_label(GREEN, trf!("Upload {0} new macros", missing.len()));
        for name in &missing {
            ui.label(name);
            let keep = review.earlier_copies(name);
            if !keep.is_empty() {
                caption(
                    ui,
                    trf!(
                        "Save as a new version. Keep earlier macro IDs {0} for other assignments.",
                        keep.iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                );
            }
        }
    }
    if review.inventory.driver {
        ui.label(tr("Switch this device to standalone mode so it can use its stored profiles with both apps closed."));
    }
    ui.add_space(8.);
    !missing.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_slot_capacity_expires_after_a_receiver_child_changes() {
        use crate::catalog::units::Unit;
        use unsynapsed_engine::simulation::{dock, mock_with_inventory};
        for open in [true, false] {
            let (mut app, script) = App::scripted(&Context::default());
            let pid = 0x00a8;
            let unit = Unit::new(DOCK, b"receiver", 1);
            let directory = |first| {
                let id = pid as u8;
                let data = if first {
                    [2, 1, 0, id, 0, 255, 255]
                } else {
                    [2, 0, 255, 255, 1, 0, id]
                };
                crate::pairing::Inventory::read(&mut dock(data)).unwrap()
            };
            app.hardware.refresh(
                Ok(crate::worker::Inventory {
                    usb: vec![DOCK],
                    arrivals: [(DOCK, unit)].into(),
                    radios: [(pid, DOCK)].into(),
                    receiver_slots: [(DOCK, directory(true))].into(),
                    ..Default::default()
                }),
                false,
            );
            app.open_product(pid);
            app.open_catalog_memory(&PRODUCTS[&pid]);
            let Some((id, Job::Memory(Request::Inspect(_)), _)) = script.next_request() else {
                panic!("expected a scripted slot read")
            };
            let mut link = mock_with_inventory();
            link.pid = pid;
            let inv = storage::inspect(&mut link).unwrap();
            let slot = inv.key(inv.active).unwrap();
            script.deliver(Some(id), Reply::Memory(pid, Ok(Response::Inventory(inv))));
            app.replies();
            app.product.memory.open = open;
            app.recheck_device_context();
            assert!(app.reviewed_capacity(pid, &slot).is_some());
            app.hardware.receiver_slots.insert(DOCK, directory(false));
            app.recheck_device_context();
            app.hardware.receiver_slots.insert(DOCK, directory(true));
            assert!(app.reviewed_capacity(pid, &slot).is_none());
            assert!(app.product.memory.inventory.is_none());
            assert_eq!(app.product.memory.open, open);
            assert!(app.pending.is_none() && script.next_request().is_none());
        }
    }

    #[test]
    fn only_the_original_keypad_can_follow_a_selected_keymap() {
        use crate::bindings::keymaps::Action;
        use crate::catalog::units::Unit;
        use unsynapsed_engine::simulation::{mock_with_inventory, with_library_root};
        for replaced in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            with_library_root(dir.path(), || {
                let (mut app, script) = App::scripted(&Context::default());
                app.test_desktop(&dir);
                let pid = storage::joystick::PID;
                let model = PRODUCTS[&pid].model;
                app.hardware.connected.push(pid);
                app.hardware.arrivals.insert(pid, Unit::new(pid, b"pad", 1));
                app.hardware.inventory_current = true;
                let set = app.library.products.entry(model).or_default();
                let first = set.selected.clone();
                set.entries.entry("Work".into()).or_default();
                set.link_slot(1, Some(2), "Work".into());
                set.link_slot(1, Some(1), first.clone());
                app.library
                    .save(route(app.pid).model, &Library::default())
                    .unwrap();
                // Reuse the synthetic directory's single factory slot. Its
                // five-bank wire response isn't a keypad protocol fixture.
                let mut mock = mock_with_inventory();
                mock.pid = NAGA_V2;
                let mut inv = storage::inspect(&mut mock).unwrap();
                inv.pid = pid;
                inv.capacity = storage::spec(pid).unwrap().slots;
                app.send(Job::SelectMap(
                    pid,
                    inv.key(1).unwrap(),
                    Action::Select(2),
                    104.into(),
                    crate::worker::ShortcutPress {
                        at: crate::hotkeys::DevicePress::Key(crate::hotkeys::PressTime::now()),
                        generation: 0,
                    },
                ));
                let Some((id, Job::SelectMap(..), _)) = script.next_request() else {
                    panic!("expected a scripted keymap selection")
                };
                if replaced {
                    app.hardware.arrivals.insert(pid, Unit::new(pid, b"pad", 2));
                }
                // The global shortcut only follows the returned slot and map.
                let maps = storage::keymap::Maps {
                    slot: 1,
                    active: 2,
                    entries: vec![],
                };
                script.deliver(
                    Some(id),
                    Reply::Memory(pid, Ok(Response::Keymaps(inv, maps, true))),
                );
                app.replies();
                let set = &app.library.products[&model];
                let expected = if replaced { first.as_str() } else { "Work" };
                assert_eq!(set.selected, expected);
                assert_eq!(set.onboard[&1], expected);
                assert!(app.pending.is_none() && script.next_request().is_none());
            });
        }
    }

    #[test]
    fn a_late_inventory_or_slot_change_cannot_restore_a_replacement_panel() {
        use crate::catalog::units::Unit;
        for activate in [false, true] {
            let (mut app, script) = App::scripted(&Context::default());
            let pid = NAGA_V2;
            let unit = Unit::new(pid, b"catalog", 1);
            app.hardware.connected.push(pid);
            app.hardware.arrivals.insert(pid, unit);
            app.hardware.inventory_current = true;
            app.open_product(pid);
            let mut mock = unsynapsed_engine::simulation::mock_with_inventory();
            mock.pid = pid;
            let mut inv = storage::inspect(&mut mock).unwrap();
            inv.slots.insert(2, "Work".into());
            let response = if activate {
                app.product.memory.open = true;
                app.send(Job::Memory(Request::Activate(inv.clone(), 2)));
                inv.active = 2;
                Response::Switched(inv)
            } else {
                app.open_catalog_memory(&PRODUCTS[&pid]);
                Response::Inventory(inv)
            };
            let Some((id, Job::Memory(_), _)) = script.next_request() else {
                panic!("expected a scripted profile operation")
            };
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"catalog", 2));
            app.recheck_device_context();
            app.hardware.arrivals.insert(pid, unit);
            app.hardware.message = "Replacement panel".into();
            script.deliver(Some(id), Reply::Memory(pid, Ok(response)));
            app.replies();
            assert!(app.product.memory.inventory.is_none());
            assert!(!app.switching.observed.contains_key(&pid));
            assert_eq!(app.hardware.message, "Replacement panel");
            assert!(app.pending.is_none() && script.next_request().is_none());
        }
    }

    #[test]
    fn a_catalog_profile_preview_expires_when_the_plate_changes() {
        use crate::catalog::units::Unit;
        use unsynapsed_engine::simulation::{
            mock_with_inventory, with_control_links, with_library_root,
        };
        for while_reading in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            with_library_root(dir.path(), || {
                let (mut app, script) = App::scripted(&Context::default());
                app.test_desktop(&dir);
                let pid = NAGA_V2;
                app.hardware.connected.push(pid);
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"catalog", 1));
                app.hardware.plates.insert(pid, 1);
                app.hardware.inventory_current = true;
                app.open_product(pid);
                let profiles = app.library.products.entry(pid).or_default();
                profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
                    "ScrollButton".into(),
                    Assignment {
                        binding: Binding::default(),
                        name: None,
                    },
                );
                let p = &PRODUCTS[&pid];
                app.product.memory.open = true;
                let source = source(&app.library, p).unwrap();
                app.send(Job::Memory(Request::Review(Box::new(source), 1, false)));
                let Some((id, Job::Memory(request), _)) = script.next_request() else {
                    panic!("expected a scripted profile review")
                };
                let mut mock = mock_with_inventory();
                mock.pid = pid;
                let response = with_control_links(vec![mock], || {
                    crate::catalog::Session::default().memory(&Default::default(), request)
                })
                .unwrap();
                let replace = |app: &mut App| {
                    app.hardware.plates.insert(pid, 2);
                    app.recheck_device_context();
                    app.hardware.plates.insert(pid, 1);
                };
                if while_reading {
                    replace(&mut app);
                }
                script.deliver(Some(id), Reply::Memory(pid, Ok(response)));
                app.replies();
                if !while_reading {
                    assert!(app.product.memory.review.is_some());
                    replace(&mut app);
                }
                assert!(app.product.memory.review.is_none());
                assert!(app.product.memory.inventory.is_none());
                assert!(app.pending.is_none() && script.next_request().is_none());
            });
        }
    }

    #[test]
    fn controller_presets_keep_gaps_and_unnamed_slots_distinct() {
        let slots = BTreeMap::from([(1, "Default".into()), (4, String::new())]);
        let listed = |pid| slot_rows(pid, 4, &slots).collect::<Vec<_>>();
        for pid in [0x0a74, 0x0a79, 0x1025] {
            assert_eq!(listed(pid), [(1, Some("Default")), (4, Some(""))]);
            assert_eq!(
                crate::ui::onboard::capacity(pid, 4, &slots),
                "Controller presets · 2"
            );
        }
        assert_eq!(
            crate::ui::onboard::capacity(0x00a7, 4, &slots),
            "Free profile slots · 2 of 4"
        );
        assert_eq!(
            listed(0x00a7),
            [(1, Some("Default")), (2, None), (3, None), (4, Some(""))]
        );
    }
}

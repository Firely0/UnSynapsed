//! Shared selector for the device header, tray, shortcuts and linked games.
//! Selecting a stored slot never applies a local draft.
use super::*;
use crate::{
    catalog::{PRODUCTS, Product, onboard},
    studio::Output,
    worker::profiles::{Active, Local, Switch, Switched},
};
use std::collections::VecDeque;

mod menu;

pub(super) const NAGA_BLE: u16 = 0x00e9;

// Legacy links may have just a label. Never synthesize a new label for
// links that already carry the firmware identity.
pub(super) fn saved_slot(lib: &Library, group: profiles::Group, id: u8) -> Option<(&str, Slot)> {
    // A dedicated mouse and its catalog BLE page can share a model ID.
    // Their local links belong to different editors.
    let model = match group {
        profiles::Group::Dedicated(Target::Mouse) => {
            return Some((lib.onboard.get(&id)?, lib.mouse_slot(id)?));
        }
        profiles::Group::Dedicated(_) => return None,
        profiles::Group::Catalog(model) => model,
    };
    let set = lib.products.get(&model)?;
    let name = set.onboard.get(&id)?;
    let slot = set
        .stored_slots
        .get(&id)
        .filter(|s| s.id == id)
        .cloned()
        .unwrap_or_else(|| Slot::named(id, if id == 1 { "Default" } else { name }));
    Some((name, slot))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Origin {
    Manual,
    Shortcut(crate::studio::Output, String),
    Physical,
    Reopen(crate::catalog::units::Unit),
    Game(String),
    Restore,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub model: u16,
    pub pid: u16,
    pub name: String,
    pub slot: Slot,
    pub from: Option<Slot>,
    pub origin: Origin,
}
impl Selection {
    pub(super) fn stored_label(&self) -> String {
        trf!("Slot {0} · {1}", self.slot.id, self.name)
    }

    /// Bluetooth can confirm only a number. Pin a macro to the saved bank
    /// as well, and repeat this lookup before sending the numbered choice.
    pub(super) fn macro_slot<'a>(&'a self, lib: &'a Library) -> Option<(&'a Slot, Option<u16>)> {
        if !onboard::bluetooth(self.pid) {
            return Some((&self.slot, None));
        }
        let set = lib.products.get(&self.model)?;
        let key = set.stored_slots.get(&self.slot.id)?;
        // The dedicated mouse's USB banks belong to a separate editor.
        // Older Bluetooth confirmations may have saved only "Profile N".
        (self.model != WIRED
            && set.onboard.get(&self.slot.id) == Some(&self.name)
            && key.id == self.slot.id
            && key.identifies_bank()
            && (key.identity.is_some() || key.label == "Default"))
            .then_some((key, Some(self.pid)))
    }

    // Keep saved names and USB identities in game rules. Bluetooth replies
    // can confirm only a slot number, never the name or contents of a slot.
    pub(super) fn device_slot(&self) -> Slot {
        if self.model == WIRED && self.pid == NAGA_BLE {
            let id = self.slot.id;
            Slot::named(id, &format!("Profile {id}"))
        } else {
            self.slot.clone()
        }
    }
}
struct Cycle {
    request: RequestId,
    pid: u16,
    backward: bool,
    // Keep the request ID after disconnect so a late inventory cannot
    // fall through to the ordinary memory editor on the new arrival.
    arrival: Option<crate::catalog::units::Unit>,
}

struct PendingSwitch {
    selection: Selection,
    // A late hardware reply still updates the observed slot. It cannot
    // replace a newer profile choice saved for editing.
    keep_editor: bool,
}

#[derive(Default)]
pub(super) struct State {
    queue: VecDeque<Selection>,
    active: Option<PendingSwitch>,
    cycle: Option<Cycle>,
    scene: Option<(Selection, std::time::Instant)>,
    pub(super) observed: std::collections::BTreeMap<u16, u8>,
    pub(super) identities: std::collections::BTreeMap<u16, Slot>,
    // A selection becomes live only after the worker verifies the operation
    // on this arrival. Local startup choices are tracked separately in resume.
    pub(super) local: std::collections::BTreeMap<u16, String>,
    // The worker keeps the original name and the input values it replaced.
    // A local rename, reset or deletion does not change the live device.
    applied: std::collections::BTreeMap<u16, String>,
    pub(super) dock_write: Option<Box<Profile>>,
    pub(super) tray_request: Option<crate::worker::RequestId>,
    pub(super) last_menu: Option<std::time::Instant>,
}

impl State {
    pub(super) fn cancel_game_switch(&mut self, applies: impl Fn(&Selection) -> bool) -> bool {
        let automatic =
            |s: &Selection| matches!(s.origin, Origin::Game(_) | Origin::Restore) && applies(s);
        let queued = self.queue.len();
        self.queue.retain(|s| !automatic(s));
        if let Some(active) = &mut self.active
            && automatic(&active.selection)
        {
            active.keep_editor = true;
            return true;
        }
        self.queue.len() != queued
    }

    // Only the local alias follows a rename. The worker's original name
    // identifies the live bank until the next confirmed activation.
    pub(super) fn rename_local(&mut self, group: profiles::Group, old: &str, name: &str) {
        for (&pid, local) in &mut self.local {
            if local == old && group.owns_connection(pid) {
                name.clone_into(local);
            }
        }
    }

    pub(super) fn clear_local(&mut self, pid: u16) {
        self.local.remove(&pid);
        self.applied.remove(&pid);
    }
    pub(super) fn cancel_replay(&mut self, pid: u16) {
        self.queue
            .retain(|s| s.pid != pid || !matches!(s.origin, Origin::Reopen(_) | Origin::Physical));
    }
    pub(super) fn observe(&mut self, pid: u16, id: u8, key: Option<Slot>) -> bool {
        let known = self.observed.contains_key(&pid);
        let changed =
            self.observed.insert(pid, id) != Some(id) || self.identities.get(&pid) != key.as_ref();
        if known && changed {
            self.cancel_replay(pid);
            self.clear_local(pid);
        }
        if let Some(key) = key.filter(|k| k.id == id) {
            self.identities.insert(pid, key);
        } else {
            self.identities.remove(&pid);
        }
        changed
    }
    pub(super) fn disconnect(&mut self, pid: u16) {
        if let Some(cycle) = &mut self.cycle
            && cycle.pid == pid
        {
            cycle.arrival = None;
        }
        self.clear_local(pid);
        self.observed.remove(&pid);
        self.identities.remove(&pid);
        self.queue.retain(|item| item.pid != pid);
        if self.active.as_ref().is_some_and(|s| s.selection.pid == pid) {
            self.active = None;
        }
        if self.scene.as_ref().is_some_and(|(s, _)| s.pid == pid) {
            self.scene = None;
        }
    }
}
pub(super) fn relative(choices: &[Selection], active: Slot, backward: bool) -> Option<Selection> {
    let first = choices.first()?;
    if choices.len() < 2
        || choices.windows(2).any(|w| {
            w[0].slot.id >= w[1].slot.id || w[0].pid != w[1].pid || w[0].model != w[1].model
        })
    {
        return None;
    }
    let i = choices.iter().position(|s| s.slot.matches(&active))?;
    let mut next = if backward {
        choices.get(i.wrapping_sub(1)).or_else(|| choices.last())?
    } else {
        choices.get(i + 1).unwrap_or(first)
    }
    .clone();
    next.from = Some(active);
    Some(next)
}
impl App {
    pub(super) fn cycle_profiles(&mut self, model: u16, backward: bool) {
        if self.pending.is_some() || self.switching_busy() {
            return;
        }
        let choices = self
            .stored_choices()
            .into_iter()
            .filter(|s| s.model == model)
            .collect::<Vec<_>>();
        if model == WIRED {
            if let Some(s) = self
                .current_mouse_slot()
                .and_then(|slot| relative(&choices, slot, backward))
            {
                self.request_switch(s);
            } else {
                self.info("Choose a stored profile before cycling.");
            }
        } else if let Some(first) = choices.first() {
            if choices.iter().any(|s| s.pid != first.pid) {
                self.info("The onboard profile is ambiguous.");
                return;
            }
            // A catalog page can be closed or monitoring another product.
            // Inspect the actual slot first. The switch will recheck it.
            let Some(unit) = self
                .hardware
                .arrival(first.pid)
                .filter(|_| self.inventory_available())
            else {
                self.info("The device reconnected. Read the settings again.");
                return;
            };
            self.send(Job::Memory(onboard::Request::Inspect(first.pid)));
            if let Some(request) = self.pending {
                self.switching.cycle = Some(Cycle {
                    request,
                    pid: first.pid,
                    backward,
                    arrival: Some(unit),
                });
            }
        } else {
            self.info("Connect the device and store two profiles before cycling.");
        }
    }
    // A discarded read still completes the initiating shortcut. Do not let
    // the cycle remain busy or select a slot using a replacement's links.
    pub(super) fn discard_profile_cycle(&mut self, request: Option<RequestId>) {
        if self
            .switching
            .cycle
            .take_if(|c| Some(c.request) == request)
            .is_some()
        {
            self.info("The device or profile changed. Read controls again.");
        }
    }

    pub(super) fn finish_cycle(
        &mut self,
        pid: u16,
        request: Option<RequestId>,
        result: &Result<onboard::Response, String>,
    ) -> bool {
        let Some(cycle) = self.switching.cycle.take_if(|c| Some(c.request) == request) else {
            return false;
        };
        if cycle.pid != pid
            || !self.inventory_available()
            || cycle.arrival.is_none()
            || self.hardware.arrival(pid) != cycle.arrival
        {
            self.info("The device reconnected. Read the settings again.");
            return true;
        }
        let backward = cycle.backward;
        self.hardware.forget_reading(pid);
        if self.hardware.selected == Some(pid) {
            self.hardware.readings.clear();
            self.product.invalidate_live();
        }
        match result {
            Ok(onboard::Response::Inventory(inv)) if inv.pid == pid && !inv.driver => {
                self.switching
                    .observe(pid, inv.active, inv.key(inv.active).ok());
                // A second route may have appeared during inspection. Let
                // relative reject the full model's ambiguous list before
                // checking that the result is still on the inspected route.
                let choices = self
                    .stored_choices()
                    .into_iter()
                    .filter(|s| PRODUCTS.get(&pid).is_some_and(|p| p.model == s.model))
                    .collect::<Vec<_>>();
                if let Some(s) = inv
                    .key(inv.active)
                    .ok()
                    .and_then(|active| relative(&choices, active, backward))
                    .filter(|s| s.pid == pid && s.model != WIRED)
                {
                    self.request_switch(s);
                } else {
                    self.info("Choose a linked onboard profile before cycling.");
                }
            }
            Err(e) => self.info(e),
            _ => self.info("Use Onboard profiles to enable standalone switching first."),
        }
        true
    }
    pub(super) fn mouse_selection(&self, index: usize) -> Option<Selection> {
        let profile = self.library.profiles.get(index)?;
        if !self.online || profile.target != Target::Mouse {
            return None;
        }
        self.mouse_slot_selection(self.mouse_profile_slot(&profile.name)?)
    }
    // The label and the action must agree when a profile has several copies.
    pub(super) fn mouse_profile_slot(&self, name: &str) -> Option<u8> {
        let matches = |id: u8| self.library.onboard.get(&id).is_some_and(|n| n == name);
        self.current_mouse_slot()
            .filter(|s| {
                matches(s.id)
                    && self
                        .library
                        .mouse_slot(s.id)
                        .is_some_and(|saved| saved.matches(s))
            })
            .map(|s| s.id)
            .or_else(|| self.library.onboard.keys().copied().find(|&id| matches(id)))
    }
    pub(super) fn mouse_slot_selection(&self, id: u8) -> Option<Selection> {
        let name = self.library.onboard.get(&id)?;
        if !self.online
            || !self
                .library
                .profiles
                .iter()
                .any(|p| p.target == Target::Mouse && &p.name == name)
        {
            return None;
        }
        Some(Selection {
            model: WIRED,
            pid: self.pid,
            name: name.clone(),
            slot: self.library.mouse_slot(id)?,
            from: self.current_mouse_slot(),
            origin: Origin::Manual,
        })
    }
    pub(super) fn current_mouse_slot(&self) -> Option<Slot> {
        if !self.online {
            return None;
        }
        self.snap.active_key()
    }

    // A local profile can have copies in several slots. Keep the verified
    // active copy when selecting its name. Linked games target a specific slot.
    pub(super) fn catalog_profile_slot(&self, p: &Product, name: &str) -> Option<u8> {
        let links = &self.library.products.get(&p.model)?.onboard;
        self.linked_catalog_slot(p.pid)
            .filter(|id| links.get(id).is_some_and(|n| n == name))
            .or_else(|| links.iter().find_map(|(id, n)| (n == name).then_some(*id)))
    }

    pub(super) fn catalog_selection(&self, p: &Product, name: &str) -> Option<Selection> {
        self.catalog_slot_selection(p, self.catalog_profile_slot(p, name)?)
    }
    pub(super) fn catalog_slot_selection(&self, p: &Product, id: u8) -> Option<Selection> {
        if !self.hardware.connected.contains(&p.pid)
            || !(onboard::spec(p.pid).is_some_and(|s| s.slots > 1) || onboard::bluetooth(p.pid))
        {
            return None;
        }
        let (name, saved) = saved_slot(&self.library, profiles::Group::Catalog(p.model), id)?;
        let slot = if onboard::bluetooth(p.pid) {
            Slot::named(id, &format!("Profile {id}"))
        } else {
            saved
        };
        Some(Selection {
            model: p.model,
            pid: p.pid,
            name: name.into(),
            slot,
            from: None,
            origin: Origin::Manual,
        })
    }

    pub(super) fn choose_mouse(&mut self, index: usize) {
        if let Some(p) = self.mouse_selection(index) {
            self.request_switch(p);
        }
    }
    pub(super) fn live_mouse(&self) -> bool {
        self.online
            && !self.preview_mouse
            && !self.following_slot
            && self
                .switching
                .local
                .get(&WIRED)
                .is_some_and(|n| n == &self.p.name)
    }
    pub(super) fn local_mouse_request(&self, name: &str) -> anyhow::Result<Local> {
        let Some(from) = self
            .current_mouse_slot()
            .filter(|_| !self.hardware.inventory_failed())
        else {
            anyhow::bail!("Refresh the mouse to identify the active profile.");
        };
        Local::prepare(self.pid, from, &self.library, name)
    }
    pub(super) fn current_activation(&self, ticket: &Local) -> bool {
        self.local_mouse_request(&ticket.profile.name).as_ref().ok() == Some(ticket)
    }
    pub(super) fn activate_mouse(&mut self, name: &str) {
        if !self.save_profile_edits() {
            return;
        }
        match self.local_mouse_request(name) {
            Ok(request) => {
                self.games.manual(WIRED);
                self.studio.startup.remove(&Output::Mouse);
                self.switching.queue.retain(|s| s.model != WIRED);
                self.send(Job::Activate(Box::new(request), false));
            }
            Err(e) => self.info(format!("{e:#}")),
        }
    }
    pub(super) fn activated_mouse(
        &mut self,
        ticket: Local,
        snapshot: Snapshot,
        keys: crate::worker::KeyRead,
    ) {
        if !self.online
            || self.pid != ticket.pid
            || self.current_mouse_slot().as_ref() != Some(&ticket.from)
        {
            self.info("Mouse connection changed during activation. Refresh the mouse.");
            return;
        }
        let name = ticket.profile.name.clone();
        let current = self.current_activation(&ticket);
        let failure = snapshot.save.filter(|r| r.failed());
        self.refresh_settings(snapshot, keys);
        // The device has already replaced the previous live inputs. Keep the
        // old editor local if the new draft or its saved selection has changed.
        if self.live_mouse() {
            self.preview_mouse = true;
            self.writes.cancel_target(Target::Mouse);
        }
        self.switching.local.remove(&WIRED);
        if let Some(failed) = failure {
            // The worker may have installed only part of the live overlay.
            // Do not arm replay, change the selected profile or claim success.
            self.writes = Default::default();
            self.activation_unconfirmed(failed);
            return;
        }
        if !current {
            self.info("The mouse received an earlier version of this profile. Select the updated profile again.");
            return;
        }
        let mut next = self.library.clone();
        next.selected.insert(Target::Mouse, name.clone());
        if next != self.library && !self.update_library(next) {
            return;
        }
        self.following_slot = false;
        self.preview_mouse = false;
        self.verified_local_inputs(&ticket);
        self.remember_local_mouse(&ticket);
        // Local activation installed the inputs and active sensitivity. Take
        // unrelated settings from the read-back until their own edits resume.
        let mut current = self.snap.editor(Target::Mouse);
        let draft = ticket.profile;
        current.name = draft.name;
        current.maps = draft.maps;
        current.macro_names = draft.macro_names;
        current.stages = draft.stages;
        current.active = draft.active;
        current.split_xy = draft.split_xy;
        current.disabled_stages = draft.disabled_stages;
        current.disabled_active = draft.disabled_active;
        self.set_editor(current);
        self.desk.scanned = !self.snap.bindings.is_empty();
        self.switching.local.insert(WIRED, name.clone());
        self.queue_settings(Target::Mouse);
        self.activated_local(self.pid, true);
        self.msg = format!("{name} · Local profile active. Onboard profiles unchanged.");
    }
    pub(super) fn live_button_owner(&self, pid: u16) -> Option<&str> {
        self.switching
            .applied
            .get(&pid)
            .filter(|_| self.live_catalog_profile(pid))
            .map(String::as_str)
    }
    pub(super) fn manual_plan(
        &self,
        p: &Product,
        name: &str,
    ) -> anyhow::Result<Option<crate::catalog::buttons::live::Plan>> {
        self.manual_plan_in(p, name, &self.library)
    }
    pub(super) fn manual_plan_in(
        &self,
        p: &Product,
        name: &str,
        library: &Library,
    ) -> anyhow::Result<Option<crate::catalog::buttons::live::Plan>> {
        let replacing = self.switching.local.contains_key(&p.pid)
            || self.switching.applied.contains_key(&p.pid);
        // Removing the last local copy leaves the selector's implicit Default.
        // Explicitly selecting it must still release any previous live inputs.
        let fallback;
        let set = match library.products.get(&p.model) {
            Some(set) => set,
            None if replacing && name == "Default" => {
                fallback = crate::product::Profiles::default();
                &fallback
            }
            None => return Ok(None),
        };
        let mut plan = crate::catalog::buttons::live::Plan::manual(
            p,
            set,
            name,
            self.hardware.plates.get(&p.pid).copied(),
            self.active_catalog_slot(p.pid),
            &library.macros,
            replacing,
        )?;
        if let Some(plan) = &mut plan {
            plan.expected_key = self
                .switching
                .identities
                .get(&p.pid)
                .filter(|s| s.id > 1)
                .cloned();
        }
        Ok(plan)
    }
    fn local_controls(&self, p: &Product) -> bool {
        crate::catalog::buttons::live::Plan::available(p)
            || (!self.hardware.radios.contains_key(&p.pid)
                && self
                    .local_approvals()
                    .get(&p.pid)
                    .is_some_and(|a| !a.paused && !a.empty())
                && onboard::local::supported(p.pid))
    }
    pub(super) fn current_plan(&self, plan: &crate::catalog::buttons::live::Plan) -> bool {
        self.hardware.connected.contains(&plan.pid)
            && plan
                .selection()
                .and_then(|name| {
                    self.manual_plan(PRODUCTS.get(&plan.pid)?, name)
                        .ok()
                        .flatten()
                })
                .as_ref()
                == Some(plan)
    }
    pub(super) fn activation_unit(
        &self,
        plan: &crate::catalog::buttons::live::Plan,
    ) -> Option<crate::catalog::units::Unit> {
        let unit = self.hardware.arrival(plan.pid)?;
        (plan.can_review_macros()
            && unit.pid == plan.pid
            && !unit.bluetooth
            && !self.hardware.radios.contains_key(&plan.pid))
        .then_some(unit)
    }
    pub(super) fn current_catalog_activation(
        &self,
        request: &crate::catalog::buttons::live::Activation,
    ) -> bool {
        let plan = request.plan();
        let Some(p) = PRODUCTS.get(&plan.pid) else {
            return false;
        };
        self.pending.is_none()
            && !self.closing
            && !self.stopped
            && self.load_error.is_none()
            && !self.pair.busy()
            && !self.import_modal()
            && !self.foreground_inputs(plan.pid)
            && self.library.products.get(&p.model).is_some_and(|set| {
                request.current(self.activation_unit(plan), &set.selected)
                    && !set
                        .onboard
                        .values()
                        .any(|n| Some(n.as_str()) == plan.selection())
            })
            && self.current_plan(plan)
    }
    /// Manual activation is always a live bank request. In particular,
    /// an imported name matching an onboard slot is not a slot selection.
    pub(super) fn activate_catalog_inputs(&mut self, plan: crate::catalog::buttons::live::Plan) {
        use crate::catalog::buttons::live::{Activation, Request};
        let model = PRODUCTS[&plan.pid].model;
        self.games.manual(model);
        self.studio.startup.remove(&Output::model(model));
        self.switching.queue.retain(|s| s.model != model);
        if let Some(unit) = self.activation_unit(&plan)
            && let Some(set) = self.library.products.get(&model)
        {
            let request = Activation::new(plan, unit, set.selected.clone());
            self.send(Job::ActivateButtons(Box::new(request)));
        } else {
            self.send(Job::LiveButtons(Request { plan, focus: None }));
        }
    }
    pub(super) fn select_catalog_profile(&mut self, p: &Product, name: &str) {
        self.studio.startup.remove(&Output::model(p.model));
        if let Some(choice) = self.catalog_selection(p, name) {
            self.request_switch(choice);
            return;
        }
        if self.hardware.connected.contains(&p.pid) {
            match self.manual_plan(p, name) {
                Ok(Some(plan)) => {
                    self.activate_catalog_inputs(plan);
                    return;
                }
                Err(e) => {
                    self.info(format!("{e:#}"));
                    return;
                }
                Ok(None) => {}
            }
        }
        if self.load_catalog_editor(p, name, false) && self.hardware.connected.contains(&p.pid) {
            // An explicit switch to a software-only profile supersedes the
            // previous manual slot. Never reselect it on the next launch.
            self.remember_playback(p);
        }
    }
    pub(super) fn live_buttons_applied(&mut self, plan: crate::catalog::buttons::live::Plan) {
        if self.product.opened(plan.pid) {
            self.product.invalidate_live();
        }
        if let Some(name) = plan.selection() {
            let p = &PRODUCTS[&plan.pid];
            let current = self.current_plan(&plan);
            // Even if the editor changed during a successful activation,
            // the next selection must account for what the worker installed.
            self.switching.local.remove(&plan.pid);
            if self.hardware.connected.contains(&plan.pid) {
                self.switching.applied.insert(plan.pid, name.to_owned());
            }
            if !current {
                self.info(
                    "The device or profile changed during activation. Refresh and try again.",
                );
                return;
            }
            if !self.load_catalog_editor(p, name, false) {
                return;
            }
            self.remember_catalog_plan(&plan);
            if plan.key_count() > 0 || plan.dpi.is_some() {
                self.activated_local(plan.pid, false);
            }
            self.msg = match (plan.key_count(), plan.dpi) {
                (0, None) => format!("{name} · Previous live settings released"),
                (0, Some(_)) => format!("{name} · Live DPI verified"),
                (n, Some(_)) => format!("{name} · {n} live button assignments and DPI verified"),
                (n, None) => format!("{name} · {n} live button assignments verified"),
            };
            self.hardware.message.clone_from(&self.msg);
            if self.hardware.selected == Some(plan.pid) {
                self.hardware.queue_read(plan.pid);
            }
        }
    }
    pub(super) fn preview_catalog_profile(&mut self, p: &Product, name: &str) {
        self.load_catalog_editor(p, name, true);
    }
    fn load_catalog_editor(&mut self, p: &Product, name: &str, edit_locally: bool) -> bool {
        let mut next = self.library.clone();
        let profiles = next.products.entry(p.model).or_default();
        if !profiles.entries.contains_key(name) {
            return false;
        }
        profiles.selected = name.into();
        if next != self.library && !self.update_library(next) {
            return false;
        }
        if edit_locally {
            // The saved selection also changes when its product page is
            // closed. Cancel pending game returns before they can replace it.
            self.games.manual(p.model);
            self.switching.cancel_game_switch(|s| s.model == p.model);
        }
        if !self.stop_playback(p.pid) {
            return false;
        }
        if !edit_locally
            && self.hardware.connected.contains(&p.pid)
            && !self.select_local_playback(p.pid, name)
        {
            return false;
        }
        if !edit_locally && self.hardware.connected.contains(&p.pid) && self.local_controls(p) {
            self.switching.local.insert(p.pid, name.into());
            self.playback_errors.remove(&p.pid);
            self.games.manual(p.model);
            self.switching.queue.retain(|s| s.model != p.model);
        } else if !edit_locally {
            self.switching.local.remove(&p.pid);
            self.msg = format!("{name} · Loaded in the editor");
        }
        if self.product.opened(p.pid) {
            self.product.preview = true;
            self.product.edit_locally = edit_locally;
            self.product.selected_catalog_profile();
        }
        if !edit_locally {
            self.polling_profile_selected(p.pid);
        }
        true
    }
    pub(super) fn follow_mouse_rules(&mut self) {
        self.games.manual(WIRED);
        self.switching.queue.retain(|s| s.model != WIRED);
        if self.online
            && self.load_error.is_none()
            && self.linked_mouse()
            && let Some(key) = self.library.mouse_slot(self.snap.slot)
            && let Some(p) = self.selected_profile(Target::Mouse)
            && let Some(live) = self.snap.hz
            && self.mouse_rates().contains(&p.rates(self.pid)[0])
            && (p.smart
                || p.eco
                || (self.snap.stored_hz.is_some()
                    && (live != p.rates(self.pid)[0]
                        || self.pid == DOCK && live == 8000 && self.snap.stored_hz == Some(live))))
        {
            self.request_switch(Selection {
                model: WIRED,
                pid: self.pid,
                name: p.name.clone(),
                slot: key,
                from: self.current_mouse_slot(),
                origin: Origin::Physical,
            })
        }
    }
    pub(super) fn request_switch(&mut self, choice: Selection) {
        let manual = matches!(choice.origin, Origin::Manual | Origin::Shortcut(..));
        self.supersede_switch(choice.pid, choice.model, manual);
        self.switching.queue.push_back(choice);
    }

    pub(super) fn supersede_switch(&mut self, pid: u16, model: u16, manual: bool) {
        self.resume.disconnect(pid);
        if self
            .switching
            .scene
            .as_ref()
            .is_some_and(|(s, _)| s.model == model)
        {
            self.switching.scene = None;
        }
        if manual {
            self.games.manual(model);
            self.studio.startup.remove(&Output::model(model));
            if model == WIRED {
                // The paired mouse and dock share the hardware slot.
                self.studio.startup.remove(&Output::Dock);
            }
        }
        self.switching.queue.retain(|s| s.model != model);
    }
    fn ticket(&self, s: &Selection) -> Option<Switch> {
        if self.hardware.inventory_failed() {
            return None;
        }
        let bluetooth = s.model == WIRED && s.pid == NAGA_BLE;
        let mouse = s.model == WIRED && !bluetooth;
        let restoring = s.origin == Origin::Restore;
        if bluetooth && (self.online || !self.hardware.connected.contains(&s.pid)) {
            return None;
        }
        let target = s.device_slot();
        if restoring && (s.from.is_none() || !onboard::can_reselect(s.pid, &target)) {
            return None;
        }
        let saved_bluetooth = bluetooth
            && self.library.onboard.get(&s.slot.id) == Some(&s.name)
            && self.library.mouse_slot(s.slot.id).as_ref() == Some(&s.slot);
        // A restore may target a slot with no saved copy. The worker
        // checks the previous selection and live inventory first.
        let previous_slot = restoring && (s.name.is_empty() || (bluetooth && s.slot == target));
        let rule = if saved_bluetooth || previous_slot || self.direct_game_slot(s) {
            None
        } else if mouse {
            if !self.online
                || self.pid != s.pid
                || self.library.onboard.get(&s.slot.id) != Some(&s.name)
                || !self.library.mouse_slot(s.slot.id)?.matches(&s.slot)
            {
                return None;
            }
            let saved = self
                .library
                .profiles
                .iter()
                .find(|p| p.target == Target::Mouse && p.name == s.name)?;
            Some(Box::new(saved.clone()))
        } else {
            let current = self.catalog_slot_selection(PRODUCTS.get(&s.pid)?, s.slot.id)?;
            if current.model != s.model || current.name != s.name || !current.slot.matches(&s.slot)
            {
                return None;
            }
            None
        };
        let overlay = if restoring && let Some(held) = self.games.pending_overlay(s.model) {
            if self.switching.local.contains_key(&s.pid)
                || self.switching.applied.contains_key(&s.pid)
                || self.switching.identities.get(&s.pid) != s.from.as_ref()
                || !self.current_overlay(held, s.pid)
            {
                return None;
            }
            Some(Box::new(held.clone()))
        } else if matches!(s.origin, Origin::Game(_)) && !mouse && !bluetooth {
            self.game_overlay(s.pid)
        } else {
            None
        };
        // Pin game switches to the observed source so a physical change
        // can be reported before suspending any live controls.
        let mut from = s.from.clone();
        if matches!(s.origin, Origin::Game(_)) && !mouse && from.is_none() {
            from = self.switching.identities.get(&s.pid).cloned();
        }
        Some(Switch {
            overlay,
            pid: s.pid,
            target,
            from,
            mouse,
            temporary: matches!(s.origin, Origin::Game(_) | Origin::Restore),
            resume_only: s.origin == Origin::Physical,
            rule,
        })
    }
    pub(super) fn switching_busy(&self) -> bool {
        self.switching
            .cycle
            .as_ref()
            .is_some_and(|c| c.arrival.is_some())
            || !self.switching.queue.is_empty()
            || self.switching.active.is_some()
    }
    fn poll_profile_lighting(&mut self, ctx: &Context) {
        let Some((s, since)) = self.switching.scene.as_ref() else {
            return;
        };
        if self.closing || self.stopped || since.elapsed() > Duration::from_secs(4) {
            self.switching.scene = None;
            return;
        }
        if !self.scene_ready() {
            ctx.request_repaint_after(Duration::from_millis(75));
            return;
        }
        let matched = if s.model == WIRED {
            self.pid == s.pid
                && self
                    .current_mouse_slot()
                    .is_some_and(|actual| s.slot.matches(&actual))
        } else {
            self.hardware.connected.contains(&s.pid)
                && self.linked_catalog_slot(s.pid) == Some(s.slot.id)
                && self
                    .switching
                    .identities
                    .get(&s.pid)
                    .is_some_and(|actual| s.slot.matches(actual))
        };
        let Some((s, _)) = self.switching.scene.take() else {
            return;
        };
        if matched && let Origin::Shortcut(target, title) = s.origin {
            self.play_profile_scene(target, title);
        }
    }
    pub(super) fn poll_switches(&mut self, ctx: &Context) {
        if self.hardware.inventory_failed() {
            return;
        }
        self.poll_profile_lighting(ctx);
        if self.closing
            || self.stopped
            || self.switching.queue.is_empty()
            || self.assignment_pending()
        {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.pending.is_some()
            || self.recorder.is_some()
            || self.writes.in_progress()
            || self.confirmation.is_some()
            || self.onboard.is_some()
            || self.macro_update_open()
            || self.import_modal()
            || self.profile_removal.is_some()
            || self.profile_name.is_some()
            || self.pair.busy()
            || self.updates.modal()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return;
        }
        if let Some(s) = self.switching.queue.front()
            && (!self.games.still_requested(s)
                || !self.queued_game_slot_current(s)
                || !self.current_reopen(s))
        {
            self.switching.queue.pop_front();
            return;
        }
        // Hybrid cleanup can temporarily block a profile write. Retain the
        // selection until its original device is safe to switch.
        if self
            .switching
            .queue
            .front()
            .is_some_and(|s| self.hybrid_switch_waiting(s.pid))
        {
            return;
        }
        let Some(s) = self.switching.queue.pop_front() else {
            return;
        };
        self.begin_switch(s);
    }
    pub(super) fn begin_switch(&mut self, s: Selection) {
        // Never give an unrelated in-flight operation ownership of this switch.
        if self.pending.is_some() || self.switching.active.is_some() || !self.save_profile_edits() {
            return;
        }
        let Some(ticket) = self.ticket(&s) else {
            if s.origin == Origin::Restore {
                self.games.end_return(s.model);
            }
            if s.origin != Origin::Physical {
                self.info("The profile or device changed. Choose a stored profile again.");
            }
            return;
        };
        self.send(Job::Switch(ticket));
        if self.pending.is_some() {
            self.msg = format!(
                "Switching to “{}”…",
                if s.name.is_empty() {
                    &s.slot.label
                } else {
                    &s.name
                }
            );
            self.switching.active = Some(PendingSwitch {
                selection: s,
                keep_editor: false,
            });
        } else if s.origin == Origin::Restore {
            self.games.end_return(s.model);
        }
    }
    pub(super) fn switched(&mut self, result: Result<Switched, String>) {
        let Some(PendingSwitch {
            selection: s,
            keep_editor,
        }) = self.switching.active.take()
        else {
            return;
        };
        let returning =
            s.origin == Origin::Restore && self.games.pending_overlay(s.model).is_some();
        if s.origin == Origin::Restore {
            self.games.end_return(s.model);
        }
        let mut result = match result {
            Ok(r) => r,
            Err(e) => {
                self.msg = e.clone();
                if !matches!(s.origin, Origin::Physical | Origin::Reopen(_)) {
                    self.info(e);
                }
                return;
            }
        };
        // Validate the snapshot as well as the requested key before updating
        // game rules or remembering the selection for the next launch.
        let current = match &result.active {
            Active::Mouse(snapshot)
                if self.online && self.pid == s.pid && s.model == WIRED && s.pid != NAGA_BLE =>
            {
                snapshot.active_key()
            }
            Active::Catalog(inv) if inv.pid == s.pid && (s.model != WIRED || s.pid == NAGA_BLE) => {
                inv.key(inv.active).ok()
            }
            _ => None,
        };
        if !s.device_slot().matches(&result.selected) || current.as_ref() != Some(&result.selected)
        {
            self.info("The active slot did not match the requested profile.");
            return;
        }
        // Catalog switches release that panel before reading the slot,
        // even if it already matches. A dedicated switch only does so
        // when select_existing actually changes the active slot.
        if matches!(s.origin, Origin::Game(_) | Origin::Restore)
            && (matches!(result.active, Active::Catalog(_)) || result.selected != result.previous)
        {
            self.studio.switching(s.model, s.pid);
        }
        if let Some(overlay) = &result.overlay
            && (keep_editor
                || overlay.restored() != returning
                || !self.current_overlay(overlay, s.pid))
        {
            overlay.revoke();
            result.overlay = None;
            result.warning = Some("The local profile changed. Go back and review it again.".into());
        }
        let resumed = result
            .overlay
            .as_ref()
            .filter(|overlay| overlay.restored())
            .and_then(|overlay| overlay.plan().selection())
            .map(str::to_owned);
        if !keep_editor {
            self.games.confirmed(&s, &result);
        }
        if matches!(s.origin, Origin::Manual | Origin::Shortcut(..)) {
            self.remember_stored(&s, result.selected.clone());
        }
        let mut next = self.library.clone();
        let mouse = matches!(result.active, Active::Mouse(_));
        match result.active {
            Active::Mouse(snap) => {
                if matches!(s.origin, Origin::Manual | Origin::Shortcut(..))
                    && next.onboard.get(&s.slot.id) == Some(&s.name)
                {
                    next.selected.insert(Target::Mouse, s.name.clone());
                    next.stored_slots.insert(s.slot.id, result.selected.clone());
                }
                if next != self.library {
                    self.update_library(next);
                }
                self.slot_changed(*snap);
            }
            Active::Catalog(inv) => {
                self.switching.clear_local(s.pid);
                if let Some(set) = next.products.get_mut(&s.model)
                    && set.onboard.get(&s.slot.id) == Some(&s.name)
                    && set.entries.contains_key(&s.name)
                {
                    if !keep_editor {
                        set.selected = s.name.clone();
                    }
                    // Keep the USB key in the confirmed return, but don't
                    // upgrade one side of a legacy label-only game link.
                    if !onboard::bluetooth(s.pid)
                        && !matches!(s.origin, Origin::Game(_) | Origin::Restore)
                    {
                        set.stored_slots.insert(s.slot.id, result.selected.clone());
                    }
                }
                if let Some(name) = &resumed
                    && let Some(set) = next.products.get_mut(&s.model)
                {
                    set.selected.clone_from(name);
                }
                if next != self.library {
                    self.update_library(next);
                }
                if !keep_editor && self.product.opened(s.pid) {
                    self.product.preview = resumed.is_some();
                    self.product.edit_locally = false;
                    self.product.selected_catalog_profile();
                }
                self.catalog_slot(s.pid, inv.active, inv.key(inv.active).ok());
                // Slot observation clears the previous owner. Only the
                // worker-confirmed live bank may follow that observation.
                if let Some(name) = &resumed {
                    self.switching.applied.insert(s.pid, name.clone());
                    self.switching.local.insert(s.pid, name.clone());
                }
                self.polling_profile_selected(s.pid);
                self.hardware.queue_read(s.pid);
            }
        }
        self.msg = format!(
            "{} · Active in slot {}",
            if s.name.is_empty() {
                &result.selected.label
            } else {
                &s.name
            },
            result.selected.id
        );
        if let Some(name) = resumed {
            self.msg = format!("{name} · Local profile active. Onboard profiles unchanged.");
        }
        if let Some(warning) = result.warning {
            self.msg = warning.clone();
            self.info(warning);
        } else if matches!(s.origin, Origin::Manual | Origin::Shortcut(..)) {
            self.selected_slot(s.pid, mouse, result.selected.id);
        }
        if matches!(s.origin, Origin::Shortcut(..))
            && !self
                .switching
                .queue
                .iter()
                .any(|queued| queued.model == s.model)
        {
            self.switching.scene = Some((s, std::time::Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_superseded_activation_retires_the_previous_live_mouse() -> anyhow::Result<()> {
        use crate::catalog::units::Unit;
        use crate::worker::KeyRead;
        use unsynapsed_engine::simulation::{mock_with_inventory, with_library_root};
        let mut states = Vec::new();
        for external in [false, true] {
            let dir = tempfile::tempdir()?;
            with_library_root(dir.path(), || -> anyhow::Result<()> {
                let (mut app, script) = App::scripted(&Context::default());
                app.test_desktop(&dir);
                app.online = true;
                app.pid = DOCK;
                app.snap = mock_with_inventory().snapshot(false)?;
                app.hardware
                    .arrivals
                    .insert(DOCK, Unit::new(DOCK, b"dock", 1));
                let mut library = app.library.clone();
                for (name, dpi) in [("First", app.snap.dpi), ("Second", [1200; 2])] {
                    let mut p = Profile {
                        name: name.into(),
                        ..Default::default()
                    };
                    p.stages[p.active] = dpi;
                    library.profiles.push(p);
                }
                library.selected.insert(Target::Mouse, "First".into());
                app.commit_library(library)?;
                app.show_device_settings();
                let first = app.local_mouse_request("First")?;
                app.activated_mouse(first, app.snap.clone(), KeyRead::Unchanged);
                assert!(app.live_mouse());
                let approved = app.active_profiles().clone();
                app.activate_mouse("Second");
                let Some((id, Job::Activate(ticket, false), _)) = script.next_request() else {
                    panic!("expected activation")
                };
                let mut changed = app.library.clone();
                let second = changed.named_editor_mut(Target::Mouse, "Second")?;
                second.stages[second.active] = [1800; 2];
                if external {
                    changed.save(route(app.pid).model, &app.library)?;
                } else {
                    app.commit_library(changed)?;
                }
                let mut snapshot = app.snap.clone();
                snapshot.dpi = [1200; 2];
                snapshot.save = Some(crate::device::SaveResult::Live);
                script.deliver(
                    Some(id),
                    Reply::Activated(ticket, Box::new(snapshot), KeyRead::Unchanged),
                );
                app.replies();
                assert_eq!(app.snap.dpi, [1200; 2]);
                assert_eq!(app.library.selected[&Target::Mouse], "First");
                states.push((app.live_mouse(), app.mouse_preview()));
                assert!(!app.switching.local.contains_key(&WIRED));
                assert!(*app.active_profiles() == approved);
                assert!(script.next_request().is_none());
                Ok(())
            })?;
        }
        assert_eq!(states, [(false, true); 2]);
        Ok(())
    }

    #[test]
    fn a_live_local_profile_survives_reopening_the_card_until_a_physical_switch() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x8f];
        app.hardware.connected.push(p.pid);
        app.open_product(p.pid);
        let set = app.library.products.entry(p.model).or_default();
        let name = set.selected.clone();
        set.entries.insert("Stored".into(), Default::default());
        set.onboard.insert(1, "Stored".into());
        let first = Slot::named(1, "Default");
        app.switching.observe(p.pid, 1, Some(first.clone()));
        assert!(app.load_catalog_editor(p, &name, false));
        app.product.preview = false;
        app.catalog_slot(p.pid, 1, Some(first));
        assert!(app.live_catalog_profile(p.pid));
        assert!(!app.catalog_inactive(p.pid, false));
        assert!(
            app.catalog_preview(p.pid),
            "Persistent edits still need the linked slot"
        );
        app.preview_catalog_profile(p, &name);
        assert!(!app.live_catalog_profile(p.pid));
        app.catalog_slot(p.pid, 2, Some(Slot::named(2, "Another")));
        assert!(!app.switching.local.contains_key(&p.pid));
    }
    fn pick(id: u8) -> Selection {
        let name = format!("Game {id}");
        Selection {
            model: 10,
            pid: 11,
            slot: Slot::named(id, &name),
            name,
            from: None,
            origin: Origin::Manual,
        }
    }
    fn cycle_editor() -> (App, crate::worker::script::Script, onboard::Inventory) {
        let (mut app, script) = App::scripted(&Context::default());
        let pid = NAGA_V2;
        let unit = crate::catalog::units::Unit::new(pid, b"mouse", 1);
        app.hardware.arrivals.insert(pid, unit);
        app.hardware.connected.push(pid);
        app.hardware.inventory_current = true;
        app.hardware.plates.insert(pid, 1);
        let mut mock = unsynapsed_engine::simulation::mock_with_inventory();
        mock.pid = pid;
        let mut inv = onboard::inspect(&mut mock).unwrap();
        inv.driver = false;
        inv.slots.insert(2, "Work".into());
        let set = app
            .library
            .products
            .entry(PRODUCTS[&pid].model)
            .or_default();
        for id in [1, 2] {
            let key = inv.key(id).unwrap();
            set.entries.entry(key.label.clone()).or_default();
            set.onboard.insert(id, key.label.clone());
            set.stored_slots.insert(id, key);
        }
        (app, script, inv)
    }

    #[test]
    fn cycling_rechecks_for_a_second_catalog_connection_before_and_after_inspection() {
        let connect_receiver = |app: &mut App| {
            let unit = crate::catalog::units::Unit::new(0x00a8, b"radio", 2);
            app.hardware.connected.push(unit.pid);
            app.hardware.arrivals.insert(unit.pid, unit);
        };
        for before in [false, true] {
            let (mut app, script, inv) = cycle_editor();
            if before {
                connect_receiver(&mut app);
            }
            app.cycle_profiles(PRODUCTS[&NAGA_V2].model, false);
            if !before {
                let Some((request, Job::Memory(onboard::Request::Inspect(pid)), _)) =
                    script.next_request()
                else {
                    panic!("Expected one inspection")
                };
                assert_eq!(pid, NAGA_V2);
                connect_receiver(&mut app);
                script.deliver(
                    Some(request),
                    Reply::Memory(pid, Ok(onboard::Response::Inventory(inv))),
                );
                app.replies();
            }
            assert!(script.next_request().is_none());
            assert!(!app.switching_busy() && app.pending.is_none());
        }
    }

    #[test]
    fn a_stale_cycle_inventory_cannot_choose_a_profile_for_a_new_plate() {
        for replaced in [true, false] {
            let (mut app, script, inv) = cycle_editor();
            let pid = NAGA_V2;
            let p = &PRODUCTS[&pid];
            app.cycle_profiles(p.model, false);
            let Some((id, Job::Memory(onboard::Request::Inspect(target)), _)) =
                script.next_request()
            else {
                panic!("expected a scripted cycle read")
            };
            assert_eq!(target, pid);
            if replaced {
                app.hardware.plates.insert(pid, 2);
                app.recheck_device_context();
                app.hardware.plates.insert(pid, 1);
            }
            script.deliver(
                Some(id),
                Reply::Memory(pid, Ok(onboard::Response::Inventory(inv))),
            );
            app.replies();
            assert!(app.switching.cycle.is_none() && app.pending.is_none());
            assert!(script.next_request().is_none());
            if replaced {
                assert!(app.switching.queue.is_empty());
                assert!(!app.switching.observed.contains_key(&pid));
            } else {
                assert_eq!(app.switching.queue[0].slot.id, 2);
                assert_eq!(app.switching.observed[&pid], 1);
            }
        }
    }

    #[test]
    fn disconnected_cycle_consumes_only_its_own_late_inventory() {
        let mut app = App::workspace(&Context::default());
        let (mut worker, _script) = Worker::scripted();
        let request = worker.submit(Job::Discover).unwrap();
        let other = worker.submit(Job::Discover).unwrap();
        let pid = 0x8f;
        let unit = crate::catalog::units::Unit::new(pid, b"mouse", 1);
        app.hardware.arrivals.insert(pid, unit);
        app.switching.cycle = Some(Cycle {
            request,
            pid,
            backward: false,
            arrival: Some(unit),
        });
        let reply = Err("old read".into());
        assert!(!app.finish_cycle(pid, Some(other), &reply));
        assert!(app.switching_busy());
        app.switching.disconnect(pid);
        assert!(!app.switching_busy());
        assert!(app.finish_cycle(pid, Some(request), &reply));
        assert!(app.switching.cycle.is_none());
        assert!(app.switching.queue.is_empty());
    }

    #[test]
    fn failed_inventory_holds_queued_switches_and_blocks_immediate_shortcuts() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.pid = DOCK;
        app.online = true;
        let choice = Selection {
            model: WIRED,
            pid: DOCK,
            name: String::new(),
            from: Some(pick(2).slot),
            origin: Origin::Restore,
            ..pick(1)
        };
        assert!(app.ticket(&choice).is_some());
        app.request_switch(choice.clone());
        app.hardware.refresh(Err("Scan failed".into()), false);
        assert!(app.ticket(&choice).is_none());
        app.poll_switches(&ctx);
        assert!(app.switching_busy() && app.pending.is_none());
        app.disconnect_mouse();
        assert!(!app.switching_busy());
    }

    #[test]
    fn naga_bluetooth_uses_slot_numbers_and_restores_the_verified_previous_slot() {
        let mut app = App::workspace(&Context::default());
        app.online = false;
        app.hardware.connected.push(NAGA_BLE);
        app.library.onboard.insert(3, "Game".into());
        let mut choice = Selection {
            model: WIRED,
            pid: NAGA_BLE,
            name: "Game".into(),
            slot: app.library.mouse_slot(3).unwrap(),
            from: None,
            origin: Origin::Game("test".into()),
        };
        let ticket = app.ticket(&choice).unwrap();
        assert!(!ticket.mouse && ticket.rule.is_none());
        assert_eq!(ticket.target, Slot::named(3, "Profile 3"));
        app.library.onboard.remove(&3);
        assert!(app.ticket(&choice).is_none());
        choice.origin = Origin::Restore;
        choice.name.clear();
        choice.from = Some(ticket.target);
        choice.slot = Slot::named(2, "Profile 2");
        let restore = app.ticket(&choice).unwrap();
        assert!(!restore.mouse);
        assert_eq!(restore.from, choice.from);
        assert_eq!(restore.target, choice.slot);
        app.online = true;
        assert!(app.ticket(&choice).is_none());
        app.online = false;
        app.hardware.connected.clear();
        assert!(app.ticket(&choice).is_none());
    }

    #[test]
    fn dedicated_and_catalog_aliases_remain_separate_for_the_same_model() {
        let mut lib = Library::default();
        lib.onboard.insert(2, "USB".into());
        let dedicated = profiles::Group::Dedicated(Target::Mouse);
        let catalog = profiles::Group::Catalog(WIRED);
        assert!(saved_slot(&lib, catalog, 2).is_none());
        lib.products
            .entry(WIRED)
            .or_default()
            .onboard
            .insert(2, "BLE".into());
        assert_eq!(
            saved_slot(&lib, dedicated, 2),
            Some(("USB", Slot::named(2, "USB")))
        );
        assert_eq!(
            saved_slot(&lib, catalog, 2),
            Some(("BLE", Slot::named(2, "BLE")))
        );
    }
    #[test]
    fn explicit_mouse_slot_beats_a_shared_name_and_stale_owners_never_queue_a_switch() {
        let mut app = App::workspace(&Context::default());
        app.online = true;
        app.pid = DOCK;
        app.hardware.connected.push(DOCK);
        let name = String::from("Game");
        let entry = app.library.profiles.len();
        app.library.profiles.push(Profile {
            name: name.clone(),
            ..Default::default()
        });
        for id in [2, 3] {
            app.library.onboard.insert(id, name.clone());
            app.library.stored_slots.insert(
                id,
                Slot {
                    id,
                    label: name.clone(),
                    identity: Some([id; 16]),
                },
            );
        }
        app.snap.slot = 3;
        app.snap.named_slot = app.library.mouse_slot(3);
        assert_eq!(app.mouse_selection(entry).unwrap().slot.id, 3);
        let second = app.mouse_slot_selection(2).unwrap();
        let third = app.mouse_slot_selection(3).unwrap();
        assert_eq!(app.ticket(&second).unwrap().target.id, 2);
        assert_eq!(app.ticket(&third).unwrap().target.id, 3);
        app.library.stored_slots.get_mut(&3).unwrap().identity = Some([42; 16]);
        assert!(app.ticket(&third).is_none());
        assert_eq!(app.mouse_selection(entry).unwrap().slot.id, 2);
        app.library.profiles.remove(entry);
        assert!(app.mouse_slot_selection(3).is_none());
    }
    #[test]
    fn selecting_a_profile_with_two_copies_preserves_the_verified_active_slot() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x0a74];
        app.hardware.connected.push(p.pid);
        let set = app.library.products.entry(p.model).or_default();
        let name = set.selected.clone();
        for id in [1, 4] {
            set.link_slot(id, None, name.clone());
            set.stored_slots
                .insert(id, Slot::named(id, &format!("Profile {id}")));
        }
        let fourth = set.stored_slots[&4].clone();
        app.switching.observe(p.pid, 4, Some(fourth.clone()));
        assert_eq!(app.catalog_selection(p, &name).unwrap().slot, fourth);
        app.switching
            .observe(p.pid, 4, Some(Slot::named(4, "Other")));
        assert_eq!(app.catalog_selection(p, &name).unwrap().slot.id, 1);
    }
    #[test]
    fn relative_selection_wraps_across_linked_slots_and_rejects_stale_or_ambiguous_devices() {
        let mut choices = [pick(1), pick(3), pick(5)];
        for (from, back, to) in [(5, false, 1), (1, true, 5), (1, false, 3), (5, true, 3)] {
            let s = relative(&choices, pick(from).slot, back).unwrap();
            assert_eq!(s.slot.id, to);
            assert_eq!(s.from, Some(pick(from).slot));
        }
        assert!(relative(&choices, pick(4).slot, false).is_none());
        assert!(relative(&choices, Slot::named(1, "Other"), false).is_none());
        choices[1].pid = 12;
        assert!(relative(&choices, pick(1).slot, false).is_none());
    }
}

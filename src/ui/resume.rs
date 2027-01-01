//! The profile in an import or editor is not necessarily the one this PC
//! activated. Remember successful selections separately, per physical unit.
//! Rebuild the request from the local library and verify it on the new link.
use super::*;
use crate::{
    catalog::{
        PRODUCTS, Product,
        buttons::{self, live},
        units::Unit,
    },
    worker::profiles::Local,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use switching::{Origin, Selection};
mod game_return;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Choice {
    model: u16,
    name: String,
    source: Source,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Source {
    Stored(Slot),
    // Selection only. The playback service separately verifies each
    // approved input and compiled action before starting.
    Playback,
    // Keep a digest of the approved inputs, never another executable copy
    // of the mappings or their event streams in desktop preferences.
    Local([u8; 32]),
}

pub(super) type Book = BTreeMap<String, Choice>;

fn key(pid: u16, unit: Unit) -> String {
    format!("{}-{pid:04x}", unit.folder())
}

pub(super) fn stamp(data: &impl Serialize) -> Option<[u8; 32]> {
    let bytes = serde_json::to_vec(data).ok()?;
    ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .try_into()
        .ok()
}

impl Choice {
    fn can_reopen(&self, pid: u16) -> bool {
        let Source::Stored(slot) = &self.source else {
            return true;
        };
        crate::catalog::onboard::can_reselect(pid, slot)
    }

    fn references(&self, model: u16, name: &str) -> bool {
        self.model == model && self.name == name
    }
    pub(super) fn references_profile(
        &self,
        unit: &str,
        group: profiles::Group,
        name: &str,
    ) -> bool {
        if !self.references(group.model(), name) {
            return false;
        }
        // Mouse resume keys can use a cable, receiver or paired dock.
        // Only the Bluetooth PID refers to the separate catalog editor.
        let bluetooth = unit
            .rsplit_once('-')
            .is_some_and(|(_, pid)| u16::from_str_radix(pid, 16) == Ok(switching::NAGA_BLE));
        self.model != WIRED || bluetooth == (group == profiles::Group::Catalog(WIRED))
    }
    pub(super) fn follow(
        &mut self,
        unit: &str,
        group: profiles::Group,
        old: &str,
        new: Option<&str>,
    ) -> bool {
        if !self.references_profile(unit, group, old) {
            return true;
        }
        let Some(name) = new else { return false };
        name.clone_into(&mut self.name);
        true
    }
    fn mouse(ticket: &Local) -> Option<Self> {
        let p = &ticket.profile;
        // A numeric macro ID and name cannot verify its current event stream.
        // A deliberate activation can still select those assignments.
        if p.maps.values().any(|b| b.kind.is_macro() && b.value != 0) {
            return None;
        }
        // Saved actions depend on the bank underneath the live overlay.
        let depends_on_slot = p.maps.values().any(|b| b.kind == ActionKind::SavedSetting);
        if depends_on_slot && !ticket.from.identifies_bank() {
            return None;
        }
        Some(Self {
            model: WIRED,
            name: p.name.clone(),
            source: Source::Local(stamp(&(
                ticket.pid,
                depends_on_slot.then_some(&ticket.from),
                &p.maps,
                &p.macro_names,
                &ticket.macros,
                p.stages.get(p.active)?,
            ))?),
        })
    }
    fn plan(plan: &live::Plan) -> Option<Self> {
        Some(Self {
            model: PRODUCTS.get(&plan.pid)?.model,
            name: plan.selection()?.into(),
            source: Source::Local(stamp(&plan.local_inputs())?),
        })
    }
}

/// A deferred inspection must never look up a replacement approval using
/// only a matching device folder. The arrival and the choice both matter.
struct Pending {
    unit: Unit,
    choice: Option<Choice>,
}

#[derive(Default)]
pub(super) struct State {
    due: BTreeMap<u16, Pending>,
    inspect: Option<(RequestId, u16, Pending)>,
    pub activating: Option<RequestId>,
    pub revision: Option<Revision>,
}

pub(super) struct Revision {
    unit: Unit,
    pub plan: live::Plan,
    button: Option<buttons::Target>,
}

impl State {
    pub fn waiting(&self, pid: u16) -> bool {
        self.due.contains_key(&pid)
            || self.activating.is_some()
            || self.inspect.as_ref().is_some_and(|(_, p, _)| *p == pid)
    }
    pub fn disconnect(&mut self, pid: u16) {
        self.due.remove(&pid);
        if self.revision.as_ref().is_some_and(|r| r.plan.pid == pid) {
            self.revision = None;
        }
        if self.inspect.as_ref().is_some_and(|(_, p, _)| *p == pid) {
            self.inspect = None;
        }
    }
}

impl App {
    pub(super) fn follow_active_profile(
        &mut self,
        group: profiles::Group,
        old: &str,
        new: Option<&str>,
    ) {
        if self
            .active_profiles()
            .iter()
            .any(|(unit, c)| c.references_profile(unit, group, old))
        {
            self.save_active_profiles(|book| {
                book.retain(|unit, c| c.follow(unit, group, old, new))
            });
        }
    }
    fn remember_choice(&mut self, pid: u16, choice: Option<Choice>) {
        self.resume.disconnect(pid);
        // Confirmed hardware changes can select local controls attached to
        // that slot. A game switch or initial inventory is not a user choice.
        if let Some(c) = &choice
            && let Source::Stored(slot) = &c.source
            && c.model != WIRED
            && self
                .library
                .products
                .get(&c.model)
                .is_some_and(|set| set.onboard.get(&slot.id) == Some(&c.name))
            && !self.select_local_playback(pid, &c.name)
        {
            return;
        }
        let Some(unit) = self.hardware.arrival(pid) else {
            return;
        };
        let choice = choice.filter(|c| c.can_reopen(pid));
        let key = key(pid, unit);
        if self.active_profiles().get(&key) == choice.as_ref() {
            return;
        }
        self.save_active_profiles(|book| {
            if let Some(choice) = choice {
                book.insert(key, choice);
            } else {
                book.remove(&key);
            }
        });
    }
    pub(super) fn clear_resume(&mut self, pid: u16) {
        self.remember_choice(pid, None);
    }
    fn playback_choice(&self, p: &Product) -> Option<Choice> {
        let set = self.library.products.get(&p.model)?;
        let plan = self.local_approvals().get(&p.pid)?;
        let target = plan.target(set);
        if self.hardware.radios.contains_key(&p.pid)
            || !crate::catalog::onboard::local::supported(p.pid)
            || set.onboard.values().any(|name| name == target)
            || !plan.can_resume(p, &self.library)
        {
            return None;
        }
        Some(Choice {
            model: p.model,
            name: target.to_owned(),
            source: Source::Playback,
        })
    }
    pub(super) fn remember_playback(&mut self, p: &Product) {
        self.remember_choice(p.pid, self.playback_choice(p));
    }
    /// A transition observed while running is a choice. The initial read
    /// after plugging a device in may instead reflect another computer.
    pub(super) fn remember_physical(&mut self, pid: u16) {
        if self.game_owns_profile(pid) || self.switching_busy() || self.load_error.is_some() {
            return;
        }
        let choice = if self.online && pid == self.pid {
            self.current_mouse_slot().and_then(|slot| {
                let name = self.library.onboard.get(&slot.id)?;
                if self.library.mouse_slot(slot.id).as_ref() != Some(&slot)
                    || !self
                        .library
                        .profiles
                        .iter()
                        .any(|p| p.target == Target::Mouse && p.name == *name)
                {
                    return None;
                }
                Some(Choice {
                    model: WIRED,
                    name: name.clone(),
                    source: Source::Stored(slot),
                })
            })
        } else {
            self.linked_catalog_slot(pid).and_then(|id| {
                let model = PRODUCTS.get(&pid)?.model;
                let set = self.library.products.get(&model)?;
                let name = set.onboard.get(&id)?;
                let slot = self.switching.identities.get(&pid)?;
                set.entries.contains_key(name).then(|| Choice {
                    model,
                    name: name.clone(),
                    source: Source::Stored(slot.clone()),
                })
            })
        };
        // A hardware change can arrive while only the dashboard or tray is
        // visible. Follow that linked profile before scheduling its settings.
        // The open editor has its own preview and pending-edit guards.
        if let Some(c) = &choice
            && pid != self.pid
            && !self.product.opened(pid)
            && self
                .library
                .products
                .get(&c.model)
                .is_some_and(|set| set.selected != c.name)
        {
            let mut next = self.library.clone();
            next.products
                .entry(c.model)
                .or_default()
                .selected
                .clone_from(&c.name);
            if !self.update_library(next) {
                return;
            }
        }
        self.remember_choice(pid, choice);
    }
    pub(super) fn remember_local_mouse(&mut self, ticket: &Local) {
        self.remember_choice(ticket.pid, Choice::mouse(ticket));
    }
    pub(super) fn remember_catalog_plan(&mut self, plan: &live::Plan) {
        let active = plan.key_count() != 0 || plan.dpi.is_some();
        self.remember_choice(plan.pid, if active { Choice::plan(plan) } else { None });
    }
    // Capture this before saving a single edit. Never approve a whole
    // replacement from an import, a failed write or a late device reply.
    pub(super) fn active_revision(
        &self,
        p: &Product,
        next: &Library,
        button: Option<buttons::Target>,
    ) -> Option<Revision> {
        if !self.live_catalog_profile(p.pid) || self.game_owns_profile(p.pid) {
            return None;
        }
        let unit = self.hardware.arrival(p.pid)?;
        let approved = self.active_profiles().get(&key(p.pid, unit))?;
        let old = self.manual_plan(p, &approved.name).ok()??;
        if Choice::plan(&old).as_ref() != Some(approved) {
            return None;
        }
        let plan = self.manual_plan_in(p, &approved.name, next).ok()??;
        plan.revises(&old, button)
            .then_some(Revision { unit, plan, button })
    }
    pub(super) fn confirm_revision(&mut self, reply: &Reply) {
        let Some(revision) = self.resume.revision.take() else {
            return;
        };
        // The upload prompt finishes the first request, not the assignment.
        // Only the verified second reply can advance the approved plan.
        if let Reply::CatalogUpload(target, edit) = reply
            && revision.button == Some(*target)
            && revision.plan.selection() == Some(edit.profile.as_str())
            && self.confirmation.is_none()
            && self.current_button_upload(*target, edit)
        {
            self.resume.revision = Some(revision);
            return;
        }
        let plan = revision.plan;
        let pid = plan.pid;
        if self.hardware.arrival(pid) != Some(revision.unit)
            || !self.live_catalog_profile(pid)
            || !self.current_plan(&plan)
        {
            return;
        }
        let confirmed = match (revision.button, reply) {
            (Some(target), Reply::Button(t, Ok(_), true, _)) => target == *t,
            (None, Reply::Controls(id, Ok(rows))) if *id == pid => {
                // A local profile replays selector zero only. An active
                // stored stage can match while live DPI differs or failed.
                use crate::catalog::{Control, Value};
                let mut live = rows
                    .iter()
                    .filter(|(c, _)| matches!(c, Control::Dpi { .. }));
                matches!(live.next(), Some((c, Ok(Value::Dpi(x, y))))
                    if PRODUCTS[&pid].controls.contains(c)
                        && plan.dpi == Some([*x, *y])
                        && live.next().is_none())
            }
            _ => false,
        };
        if confirmed {
            self.remember_catalog_plan(&plan);
        }
    }
    pub(super) fn remember_stored(&mut self, s: &Selection, actual: Slot) {
        self.remember_choice(
            s.pid,
            Some(Choice {
                model: s.model,
                name: s.name.clone(),
                source: Source::Stored(actual),
            }),
        );
    }
    pub(super) fn queue_mouse_resume(&mut self) {
        if let Some(unit) = self.hardware.arrival(self.pid) {
            self.queue_resume(self.pid, unit);
        }
    }
    fn queue_resume(&mut self, pid: u16, unit: Unit) {
        let choice = self.active_profiles().get(&key(pid, unit)).cloned();
        self.resume.due.insert(pid, Pending { unit, choice });
    }
    fn cancel_radio_resume(&mut self, pid: u16) {
        self.resume.disconnect(pid);
        self.switching.cancel_replay(pid);
        if self.online && self.pid == pid {
            self.remembered.cancel_replay();
        }
    }
    pub(super) fn released_radio(&mut self, unit: Unit, pid: u16) {
        if self.hardware.arrival(pid) != Some(unit) {
            return;
        }
        self.cancel_radio_resume(pid);
        self.reconnect.cancel_replay(unit.endpoint(pid));
        if self.online && self.pid == pid {
            self.snap.rules.clear();
            self.snap.profile.smart = false;
            self.snap.profile.eco = false;
            self.snap.cap_threshold = None;
            self.snap.update_polling(None);
        }
    }
    pub(super) fn queue_catalog_resume(
        &mut self,
        scan: &crate::worker::Inventory,
        radio_starts: &std::collections::BTreeSet<u16>,
    ) {
        // A queued restore may outlive a successful scan. Cancel it when
        // another receiver or a missing slot makes the old route ambiguous.
        let previous = self.hardware.previous_radios();
        let stale = previous
            .keys()
            .copied()
            .chain((self.online && self.pid == DOCK).then_some(DOCK))
            .filter(|&pid| {
                self.hardware
                    .arrivals
                    .get(previous.get(&pid).unwrap_or(&pid))
                    .is_none_or(|&unit| !self.reconnect.verified(pid, unit))
            })
            .collect::<Vec<_>>();
        for pid in stale {
            self.cancel_radio_resume(pid);
        }
        if self.online && self.pid == DOCK {
            // A sleeping Naga keeps the original editor and polling session.
            // Its live slot check handles the wake. Do not leave that wake
            // available for a later capability refresh on the same dock.
            self.reconnect
                .mouse_arrived(DOCK, self.hardware.arrival(DOCK));
        }
        if self.active_profiles().is_empty() {
            return;
        }
        for &pid in scan.usb.iter().chain(radio_starts) {
            let Some(unit) = scan
                .arrivals
                .get(scan.radios.get(&pid).unwrap_or(&pid))
                .copied()
            else {
                continue;
            };
            if self.hardware.arrival(pid) != Some(unit)
                && PRODUCTS.get(&pid).is_some_and(|p| {
                    !p.dedicated() && !crate::catalog::restore::firmware_profiles(p.model)
                })
                && self.active_profiles().contains_key(&key(pid, unit))
            {
                self.queue_resume(pid, unit);
            }
        }
    }
    pub(super) fn poll_resume(&mut self, ctx: &Context) {
        if self.resume.due.is_empty()
            || self.hardware.inventory_failed()
            || self.closing
            || self.stopped
            || self.load_error.is_some()
            || self.welcome.is_some()
            || self.pending.is_some()
            || self.confirmation.is_some()
            || self.switching_busy()
            || self.import_modal()
            || self.pair.busy()
            || self.recorder.is_some()
            || self.onboard.is_some()
            || self.assignment_pending()
            || self.edits_pending()
            || self.product.memory_busy()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return;
        }
        // Consume once, including errors. Never fight a foreground or a
        // physical switch, and never keep retrying an unanswered command.
        let Some((pid, Pending { unit, choice })) = self.resume.due.pop_first() else {
            return;
        };
        if self.hardware.arrival(pid) != Some(unit)
            || self.active_profiles().get(&key(pid, unit)) != choice.as_ref()
        {
            return;
        }
        if self.game_owns_profile(pid) {
            return;
        }
        let mouse = self.online && self.pid == pid;
        if let Some(choice) = choice
            && self.resume_choice(pid, mouse, choice)
        {
            return;
        }
        if mouse && !self.preview_mouse && !self.live_mouse() {
            self.follow_mouse_rules();
        }
    }
    fn resume_choice(&mut self, pid: u16, mouse: bool, choice: Choice) -> bool {
        if crate::catalog::restore::firmware_profiles(choice.model) || !choice.can_reopen(pid) {
            return false;
        }
        let name = &choice.name;
        let local = !matches!(choice.source, Source::Stored(_));
        if mouse {
            if choice.model != WIRED
                || self.preview_mouse
                || local && self.library.selected.get(&Target::Mouse) != Some(name)
            {
                return false;
            }
        } else if !self.hardware.connected.contains(&pid)
            || !PRODUCTS
                .get(&pid)
                .is_some_and(|p| !p.dedicated() && p.model == choice.model)
            || !self.library.products.get(&choice.model).is_some_and(|s| {
                (!local || choice.source == Source::Playback || s.selected == *name)
                    && s.entries.contains_key(name)
            })
            || self.product.opened(pid) && self.product.edit_locally
        {
            return false;
        }
        match &choice.source {
            Source::Playback => {
                // Playback can fail before this queued selection is processed.
                // A delayed resume is neither a reconnect nor an explicit retry.
                if mouse
                    || self.playback_errors.contains_key(&pid)
                    || self.playback_choice(&PRODUCTS[&pid]).as_ref() != Some(&choice)
                {
                    return false;
                }
                self.switching.local.insert(pid, choice.name);
            }
            Source::Stored(key) => {
                let Some(unit) = self.hardware.arrival(pid) else {
                    return false;
                };
                // A profile may have two stored copies with different
                // settings. A name lookup can prefer the other active slot.
                let selection = if mouse {
                    self.mouse_slot_selection(key.id)
                } else {
                    self.catalog_slot_selection(&PRODUCTS[&pid], key.id)
                };
                let Some(mut s) =
                    selection.filter(|s| s.pid == pid && s.name == *name && s.slot == *key)
                else {
                    return false;
                };
                if mouse
                    && (self.current_mouse_slot().is_none()
                        || self.current_mouse_slot().as_ref() == Some(key))
                {
                    return false;
                }
                if !mouse {
                    s.from = self
                        .switching
                        .identities
                        .get(&pid)
                        .filter(|old| self.active_catalog_slot(pid) == Some(old.id))
                        .cloned();
                }
                s.origin = Origin::Reopen(unit);
                self.request_switch(s);
            }
            Source::Local(_) if mouse => {
                let Ok(ticket) = self.local_mouse_request(name) else {
                    return false;
                };
                if Choice::mouse(&ticket).as_ref() != Some(&choice) {
                    return false;
                }
                self.send(Job::Activate(Box::new(ticket), false));
                self.resume.activating = self.pending;
            }
            Source::Local(_) => {
                let p = &PRODUCTS[&pid];
                if self.catalog_selection(p, name).is_some() {
                    return false;
                }
                if crate::catalog::onboard::spec(pid).is_some_and(|s| s.slots > 1)
                    && self.active_catalog_slot(pid).is_none()
                {
                    // Read the real slot before reconstructing a local plan.
                    // A failed inspection must not requeue another inspection.
                    self.send(Job::Inspect(pid));
                    self.resume.inspect =
                        self.pending
                            .zip(self.hardware.arrival(pid))
                            .map(|(id, unit)| {
                                (
                                    id,
                                    pid,
                                    Pending {
                                        unit,
                                        choice: Some(choice),
                                    },
                                )
                            });
                    return true;
                }
                let Ok(Some(plan)) = self.manual_plan(p, name) else {
                    return false;
                };
                if Choice::plan(&plan).as_ref() != Some(&choice) {
                    return false;
                }
                self.send(Job::LiveButtons(live::Request { plan, focus: None }));
            }
        }
        true
    }

    pub(super) fn resume_inspected(&mut self, completed: RequestId, reply: &Reply) {
        let Some((_, pid, pending)) = self.resume.inspect.take_if(|(id, _, _)| *id == completed)
        else {
            return;
        };
        if matches!(reply, Reply::Controls(p, Ok(_)) if *p == pid)
            && self.hardware.arrival(pid) == Some(pending.unit)
            && self.active_profiles().get(&key(pid, pending.unit)) == pending.choice.as_ref()
            && self.active_catalog_slot(pid).is_some()
        {
            self.resume.due.insert(pid, pending);
        }
    }

    /// The switch queue can wait for a device operation after poll_resume.
    /// A new selection, slot change or game during that wait takes priority.
    pub(super) fn current_reopen(&self, s: &Selection) -> bool {
        let Origin::Reopen(unit) = s.origin else {
            return true;
        };
        if self.hardware.arrival(s.pid) != Some(unit)
            || !self.reconnect.verified(s.pid, unit)
            || self.game_owns_profile(s.pid)
            || !self
                .active_profiles()
                .get(&key(s.pid, unit))
                .is_some_and(|c| {
                    c.can_reopen(s.pid)
                        && c.references(s.model, &s.name)
                        && matches!(&c.source, Source::Stored(slot) if slot == &s.slot)
                })
        {
            return false;
        }
        if s.model == WIRED {
            self.online
                && self.pid == s.pid
                && !self.preview_mouse
                && self.current_mouse_slot() == s.from
        } else {
            self.hardware.connected.contains(&s.pid)
                && !(self.product.opened(s.pid) && self.product.edit_locally)
                && s.from.as_ref().is_none_or(|old| {
                    self.switching.identities.get(&s.pid) == Some(old)
                        && self.active_catalog_slot(s.pid) == Some(old.id)
                })
        }
    }
}

#[cfg(test)]
mod tests;

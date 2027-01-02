//! USB and wireless presence are different signals. Consume one restore per
//! arrival, even if the device rejects a write or another controller edits it.
use super::*;
use crate::catalog::{
    PRODUCTS, audio_presence, buttons, polling,
    restore::{self, Edit, Request, Saved, wireless},
    scenes::adaptive,
    units::Unit,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};
mod radio;
#[cfg(test)]
pub(super) mod workflows;

pub(super) fn follow_settings(book: &mut restore::Book, model: u16, old: &str, new: Option<&str>) {
    book.retain(|_, device| {
        if PRODUCTS.get(&device.pid).is_some_and(|p| p.model == model)
            && let Some(settings) = device.profiles.remove(old)
            && let Some(name) = new
        {
            device.profiles.insert(name.into(), settings);
        }
        !device.profiles.is_empty() || device.shared.is_some()
    });
}

// A rule may be paused while another physical slot or local profile is
// selected. Stopping it must revoke the original approval, not the selection.
struct RateOwner {
    profile: String,
    slot: Option<Slot>,
    rule: polling::Rule,
}

// A session-only start can precede a stable unit identification. Keep its
// editor pinned to the reviewed local profile without granting auto-resume.
struct SessionRate {
    profile: String,
    slot: Option<Slot>,
}

// A selected profile may take over an existing rule on its own bank.
// Do not let the later general restore repeat even a failed activation.
#[derive(Default)]
enum Handover {
    #[default]
    Idle,
    Selected(String, Option<Slot>),
    Applying,
    Done,
}

struct Watch {
    rate: Handover,
    owners: BTreeMap<u8, RateOwner>,
    unit: Unit,
    online: Option<bool>,
    check_at: Instant,
    checking: bool,
    due: bool,
    device_due: bool,
    wake_color: bool,
    error: Option<String>,
}
impl Watch {
    fn new(unit: Unit) -> Self {
        Self {
            unit,
            online: None,
            check_at: Instant::now(),
            checking: false,
            owners: BTreeMap::new(),
            rate: Handover::Idle,
            due: true,
            device_due: Self::shared(unit.pid),
            wake_color: false,
            error: None,
        }
    }
    fn shared(pid: u16) -> bool {
        PRODUCTS.get(&pid).is_some_and(|p| {
            p.controls
                .iter()
                .copied()
                .any(|c| restore::eligible(pid, c) && restore::device_setting(pid, c))
        })
    }
    fn ready(&self, probe: bool, now: Instant) -> bool {
        if self.checking {
            return false;
        }
        if probe {
            self.check_at <= now || ((self.due || self.device_due) && self.online == Some(true))
        } else {
            self.due || self.device_due
        }
    }
    fn observe(&mut self, online: bool) {
        self.wake_color = false;
        if !online {
            self.due = true;
            self.device_due = Self::shared(self.unit.pid);
            self.rate = Handover::Idle;
        }
        self.online = Some(online);
        self.error = None;
    }
}

#[derive(Default)]
pub(super) struct State {
    watches: BTreeMap<u16, Watch>,
    radio: radio::Arrivals,
    sessions: BTreeMap<(u16, u8), SessionRate>,
    pub edits: Vec<Edit>,
    pub rule: Option<RuleEdit>,
    pub button: Option<ButtonEdit>,
}

pub(super) struct ButtonEdit {
    target: buttons::Target,
    unit: Unit,
    profile: String,
    slot: Option<crate::model::Slot>,
    output: buttons::live::ConfirmedButton,
}

enum Action {
    Resuming(polling::Rule),
    Polling {
        previous: Option<polling::Rule>,
        next: Option<polling::Rule>,
    },
    Lighting(adaptive::Options),
    StopLighting(adaptive::Options),
}
pub(super) struct RuleEdit {
    unit: Unit,
    profile: String,
    slot: Option<Slot>,
    action: Action,
}
impl RuleEdit {
    fn confirmed(&self, reply: &Reply) -> bool {
        match (&self.action, reply) {
            (Action::Polling { next, .. }, Reply::Polling(pid, rules, message))
                if *pid == self.unit.pid =>
            {
                let slot = self.slot.as_ref().map_or(0, |s| s.id);
                match next {
                    Some(rule) => {
                        message.is_empty() && polling_edit::confirmed_rule(rules, slot, *rule)
                    }
                    // A failed restoration must not re-arm a rule the user stopped.
                    None => !rules.iter().any(|s| s.slot == slot),
                }
            }
            (Action::Lighting(_), Reply::LightingRule(pid, Ok(true)))
            | (Action::StopLighting(_), Reply::LightingRule(pid, Ok(false) | Err(_))) => {
                *pid == self.unit.pid
            }
            _ => false,
        }
    }
    fn stopped_on_error(&self, reply: &Reply) -> bool {
        let Action::Polling {
            previous: Some(_),
            next: Some(_),
        } = self.action
        else {
            return false;
        };
        matches!(reply, Reply::Polling(pid, rules, message)
            if *pid == self.unit.pid && !message.is_empty() &&
                !rules.iter().any(|s| s.slot == self.slot.as_ref().map_or(0, |s| s.id)))
    }

    fn revoke(&self, book: &mut restore::Book) {
        let Action::Polling {
            previous: Some(previous),
            next,
        } = self.action
        else {
            return;
        };
        let Some(saved) = book
            .get_mut(&self.unit.folder())
            .filter(|d| d.pid == self.unit.pid)
            .and_then(|d| d.profiles.get_mut(&self.profile))
            .filter(|s| s.slot == self.slot)
        else {
            return;
        };
        if saved.polling == Some(previous) {
            saved.polling = None;
        }
        // A failed revision can have already changed the saved selector.
        // Keep the draft, but don't replay an old authorization on reconnect.
        if next.is_some_and(|n| n.desktop != previous.desktop || n == previous) {
            for key in self.polling_keys() {
                if saved.values.get(&key)
                    == Some(&restore::Target::Setting(crate::catalog::Value::Polling(
                        previous.desktop,
                    )))
                {
                    saved.values.remove(&key);
                }
            }
        }
    }

    fn polling_keys(&self) -> impl Iterator<Item = String> + use<> {
        PRODUCTS[&self.unit.pid]
            .controls
            .iter()
            .copied()
            .filter(|c| c.polling_control())
            .map(crate::catalog::saved::setting_key)
    }

    fn reported_rate(&self, reply: &Reply) -> Option<u16> {
        let Reply::Polling(pid, rules, message) = reply else {
            return None;
        };
        if !message.is_empty() || *pid != self.unit.pid {
            return None;
        }
        let id = self.slot.as_ref().map_or(0, |s| s.id);
        rules.iter().find(|s| s.slot == id)?.rate
    }

    fn save(self, book: &mut restore::Book, reported: Option<u16>) {
        match self.action {
            Action::Polling { next: None, .. } => self.revoke(book),
            Action::Polling {
                previous,
                next: Some(new),
            } => {
                let pid = self.unit.pid;
                let saved = if let Some(old) = previous {
                    // A revision can update an existing approval only. An
                    // equal-rate rule is idle but still belongs to this session.
                    book.get_mut(&self.unit.folder())
                        .filter(|d| d.pid == self.unit.pid)
                        .and_then(|d| d.profiles.get_mut(&self.profile))
                        .filter(|s| {
                            s.slot == self.slot
                                && s.polling == (old.desktop != old.fullscreen).then_some(old)
                        })
                } else {
                    restore::entry(book, self.unit, self.profile, self.slot)
                };
                let Some(saved) = saved else { return };
                if let Some(old) = previous
                    && (old.desktop != new.desktop || old == new)
                    && let Some(live) = reported
                    && let Some(&control) =
                        PRODUCTS[&pid].controls.iter().find(|c| c.polling_control())
                    && restore::eligible(pid, control)
                    && !restore::device_setting(pid, control)
                {
                    use crate::catalog::{Control, Value, saved::setting_key};
                    // An ordinary control may still be showing its fullscreen
                    // override. A dual-selector edit separately verifies the
                    // stored rate, even when the live override stays active.
                    let key = setting_key(control);
                    if control.editor_rate(new, live) == new.desktop
                        || matches!(
                            control,
                            Control::FastPolling {
                                store_tx: Some(_),
                                ..
                            }
                        )
                    {
                        saved
                            .values
                            .insert(key, restore::Target::Setting(Value::Polling(new.desktop)));
                    } else if saved.values.get(&key)
                        == Some(&restore::Target::Setting(Value::Polling(old.desktop)))
                    {
                        saved.values.remove(&key);
                    }
                }
                // Equal targets are useful midway through swapping two rates.
                // There is nothing to switch or resume until they differ again.
                saved.polling = (new.desktop != new.fullscreen).then_some(new);
            }
            Action::Lighting(rule) => {
                if let Some(saved) = restore::entry(book, self.unit, self.profile, self.slot) {
                    saved.lighting = Some(rule);
                }
            }
            Action::StopLighting(previous) => {
                // Stop revokes the approval even if restoring brightness
                // failed. Never create or replace a profile while revoking.
                if let Some(saved) = book
                    .get_mut(&self.unit.folder())
                    .filter(|d| d.pid == self.unit.pid)
                    .and_then(|d| d.profiles.get_mut(&self.profile))
                    .filter(|s| s.slot == self.slot && s.lighting == Some(previous))
                {
                    saved.lighting = None;
                }
            }
            Action::Resuming(_) => {}
        }
    }
}
impl State {
    /// Changes to the other slot may invalidate the controls without
    /// granting permission to replay a profile on the surviving child.
    pub fn inventory(&mut self, scan: &crate::worker::Inventory) -> BTreeSet<u16> {
        self.radio.observe(scan);
        let mut starts = BTreeSet::new();
        let mut skipped = Vec::new();
        let mut devices = scan.arrivals.clone();
        for (&pid, receiver) in &scan.radios {
            if let Some(&unit) = scan.arrivals.get(receiver) {
                let endpoint = unit.endpoint(pid);
                devices.insert(pid, endpoint);
                if PRODUCTS.get(&pid).is_some_and(|p| !p.dedicated()) {
                    if self.radio.take(unit, pid) {
                        starts.insert(pid);
                    } else if self.get(endpoint).is_none() || !self.radio.verified(unit, pid) {
                        skipped.push(endpoint);
                    }
                }
            }
        }
        self.observe(&devices);
        for endpoint in skipped {
            self.cancel_replay(endpoint);
        }
        starts
    }
    pub fn cancel_replay(&mut self, endpoint: Unit) {
        if let Some(w) = self.get(endpoint) {
            w.due = false;
            w.device_due = false;
            w.rate = Handover::Idle;
        }
    }
    pub fn verified(&self, pid: u16, unit: Unit) -> bool {
        if pid == DOCK {
            unit.pid == DOCK && self.radio.verified(unit, DONGLE)
        } else {
            unit.pid == pid || self.radio.verified(unit, pid)
        }
    }
    pub fn mouse_arrived(&mut self, pid: u16, unit: Option<Unit>) -> bool {
        let Some(unit) = unit else { return false };
        if pid == DOCK {
            unit.pid == DOCK && self.radio.take(unit, DONGLE)
        } else {
            unit.pid == pid || self.radio.take(unit, pid)
        }
    }
    #[cfg(target_os = "linux")]
    pub(super) fn select_raptor(&mut self, unit: Option<Unit>) {
        let pid = crate::catalog::display::FAST;
        if self.watches.get(&pid).map(|w| w.unit) == unit {
            return;
        }
        self.disconnected(pid);
        if let Some(unit) = unit.filter(|u| u.pid == pid && restore::supported(pid)) {
            self.watches.insert(pid, Watch::new(unit));
            // Navigation alone never authorizes replaying saved settings.
            self.cancel_replay(unit);
        }
    }
    pub fn disconnected(&mut self, pid: u16) {
        self.watches.remove(&pid);
        self.sessions.retain(|(device, _), _| *device != pid);
        if self.rule.as_ref().is_some_and(|r| r.unit.pid == pid) {
            self.rule = None;
        }
    }
    pub fn rate_status(&mut self, pid: u16, rules: &[polling::Status]) {
        self.sessions
            .retain(|(device, id), _| *device != pid || rules.iter().any(|s| s.slot == *id));
        if let Some(watch) = self.watches.get_mut(&pid) {
            watch
                .owners
                .retain(|id, owner| rules.iter().any(|s| s.slot == *id && s.rule == owner.rule));
        }
    }
    pub fn selected(&mut self, pid: u16) {
        if let Some(watch) = self.watches.get_mut(&pid) {
            watch.due = true;
            watch.wake_color = false;
            watch.error = None;
            watch.rate = Handover::Idle;
        }
    }
    pub fn observe(&mut self, devices: &BTreeMap<u16, Unit>) {
        self.watches
            .retain(|pid, w| devices.get(pid) == Some(&w.unit));
        for (&pid, &u) in devices {
            if crate::catalog::restore::supported(pid) {
                self.watches.entry(pid).or_insert_with(|| Watch::new(u));
            }
        }
    }
    fn get(&mut self, unit: Unit) -> Option<&mut Watch> {
        self.watches.get_mut(&unit.pid).filter(|w| w.unit == unit)
    }
    pub fn presence(&mut self, unit: Unit, result: Result<bool, String>) {
        let Some(w) = self.get(unit) else { return };
        w.checking = false;
        w.check_at = Instant::now() + Duration::from_secs(4);
        if wireless::supported(unit.pid) {
            // A powered USB receiver is still the same arrival. Its status
            // reply may authorize a color check, never a full reconnect.
            if let Ok(awake) = result {
                w.wake_color = awake && w.online == Some(false);
                w.online = Some(awake);
            } else {
                // Some revisions omit the primary slot. Do not mistake this
                // for sleep, block normal restores or keep retrying quickly.
                w.check_at = Instant::now() + Duration::from_secs(60);
            }
            return;
        }
        match result {
            Ok(online) => {
                if w.online != Some(online) {
                    w.observe(online);
                }
            }
            // A timeout does not rearm a restore or imply disconnection.
            Err(e) if w.due => w.error = Some(e),
            Err(_) => {}
        }
    }
}

impl App {
    fn restore_profile_name(&self, pid: u16) -> &str {
        self.library
            .products
            .get(&PRODUCTS[&pid].model)
            .map_or("Default", |s| s.selected.as_str())
    }
    pub(super) fn saved_settings(&self, unit: Unit) -> Option<&Saved> {
        let device = self.restore_settings().get(&unit.folder())?;
        if device.pid != unit.pid {
            return None;
        }
        device
            .profiles
            .get(self.restore_profile_name(unit.pid))
            .filter(|saved| restore::profile_scope(unit.pid, saved.slot.as_ref()))
    }
    // A local profile may be stored in more than one bank. An approval
    // for one of them never follows its name to another. At startup we
    // can still ask the worker to verify a slot we have not observed yet.
    fn matching_settings(&self, unit: Unit) -> Option<&Saved> {
        let pid = unit.pid;
        self.saved_settings(unit).filter(|saved| {
            saved.slot.as_ref().is_none_or(|slot| {
                self.active_catalog_slot(pid).is_none_or(|id| id == slot.id)
                    && self
                        .switching
                        .identities
                        .get(&pid)
                        .is_none_or(|key| key == slot)
            })
        })
    }
    fn shared_settings(&self, unit: Unit) -> Option<&Saved> {
        self.restore_settings()
            .get(&unit.folder())
            .filter(|d| d.pid == unit.pid)?
            .shared
            .as_ref()
    }
    fn profile_restore_allowed(&self, pid: u16) -> bool {
        !(self.game_owns_profile(pid)
            || self.product.opened(pid) && self.product.edit_locally
            || restore::multi_slot(pid) && self.live_catalog_profile(pid)
            || self.active_catalog_slot(pid).is_some() && self.catalog_inactive(pid, false))
    }

    /// Assemble a read-only preview. Do not consume a pending restore,
    /// refresh an approval or schedule a new connection check.
    pub(super) fn restore_review(&self, pid: u16) -> (Option<Request>, Option<Request>) {
        let Some(master) = self.hardware.arrival(pid) else {
            return (None, None);
        };
        let unit = master.endpoint(pid);
        if self.stopped
            || self.load_error.is_some()
            || !self.hardware.connected.contains(&pid)
            || !self.reconnect.verified(pid, master)
            || self
                .reconnect
                .watches
                .get(&pid)
                .is_none_or(|w| w.unit != unit)
        {
            return (None, None);
        }
        let profile = self
            .saved_settings(unit)
            .filter(|s| {
                self.profile_restore_allowed(pid)
                    && s.slot.as_ref().is_none_or(|k| {
                        self.active_catalog_slot(pid) == Some(k.id)
                            && self.switching.identities.get(&pid) == Some(k)
                    })
            })
            .and_then(|s| {
                Request::from_profile(
                    unit,
                    s,
                    self.library.products.get(&PRODUCTS[&pid].model),
                    &self.library.macros,
                    self.hardware.plates.get(&pid).copied(),
                )
            });
        let shared = self
            .shared_settings(unit)
            .and_then(|s| Request::from_device(unit, s));
        let review = |mut r: Request| {
            if !self.hardware.allows_lighting(pid) {
                r.skip_lighting();
            }
            r
        };
        (profile.map(review), shared.map(review))
    }
    pub(super) fn pin_session_rate(&mut self, job: &Job, remembered: bool) {
        let Job::Polling(rule, slot) = job else {
            return;
        };
        let key = (rule.pid, slot.as_ref().map_or(0, |s| s.id));
        if remembered {
            self.reconnect.sessions.remove(&key);
        } else {
            let profile = self.restore_profile_name(rule.pid).to_owned();
            self.reconnect.sessions.insert(
                key,
                SessionRate {
                    profile,
                    slot: slot.clone(),
                },
            );
        }
    }

    pub(super) fn editing_rate_owner(&self, status: polling::Status) -> bool {
        let pid = status.rule.pid;
        let matches = |profile: &str, slot: Option<&Slot>| {
            profile == self.restore_profile_name(pid)
                && slot.is_none_or(|s| self.switching.identities.get(&pid) == Some(s))
        };
        if let Some(owner) = self
            .reconnect
            .watches
            .get(&pid)
            .and_then(|w| w.owners.get(&status.slot))
        {
            return owner.rule == status.rule && matches(&owner.profile, owner.slot.as_ref());
        }
        self.reconnect
            .sessions
            .get(&(pid, status.slot))
            .is_some_and(|owner| matches(&owner.profile, owner.slot.as_ref()))
    }

    fn can_remember_rate(&self, rule: polling::Rule) -> bool {
        let pid = rule.pid;
        restore::supported(pid)
            && self
                .library
                .products
                .get(&PRODUCTS[&pid].model)
                .is_none_or(|p| rule.matches_desktop(p))
    }

    // Save the reviewed fullscreen rate under this connection only. Older
    // profiles have one shared preference. Never copy it during preview,
    // cancellation, a failed start, automatic resume or across transports.
    fn scoped_polling_profile(&self, rule: polling::Rule) -> Result<Option<Library>, ()> {
        if !self.can_remember_rate(rule) {
            return Err(());
        }
        let pid = rule.pid;
        let model = PRODUCTS[&pid].model;
        let key = polling::preference(pid);
        let value = crate::product::Preference::Number(i32::from(rule.fullscreen));
        if let Some(existing) = self
            .library
            .products
            .get(&model)
            .and_then(|p| p.preferences.get(&p.selected))
            .and_then(|prefs| prefs.get(&key))
        {
            return (*existing == value).then_some(None).ok_or(());
        }
        let mut next = self.library.clone();
        let set = next.products.entry(model).or_default();
        set.preferences
            .entry(set.selected.clone())
            .or_default()
            .insert(key, value);
        Ok(Some(next))
    }

    fn remember_fullscreen(&mut self, rule: polling::Rule) -> bool {
        match self.scoped_polling_profile(rule) {
            Ok(Some(next)) => self.update_library(next),
            Ok(None) => true,
            Err(()) => false,
        }
    }

    pub(super) fn rule_edit(&self, job: &Job) -> Option<RuleEdit> {
        let (pid, action) = match job {
            Job::Polling(rule, _) if self.can_remember_rate(*rule) => (
                rule.pid,
                Action::Polling {
                    previous: None,
                    next: Some(*rule),
                },
            ),
            Job::ReviseRate(prior, rule)
                if prior.rule.pid == rule.pid && self.editing_rate_owner(*prior) =>
            {
                // A session-only start must stay session-only even if a later
                // read resolves the unit or active slot. Never mint a new
                // startup approval by editing a rule that is already running.
                let watch = self.reconnect.watches.get(&rule.pid)?;
                let owner = watch.owners.get(&prior.slot)?;
                return Some(RuleEdit {
                    unit: watch.unit,
                    profile: owner.profile.clone(),
                    slot: owner.slot.clone(),
                    action: Action::Polling {
                        previous: Some(prior.rule),
                        next: Some(*rule),
                    },
                });
            }
            Job::StopRate(pid, id) => {
                let watch = self.reconnect.watches.get(pid)?;
                let owner = watch.owners.get(id)?;
                return Some(RuleEdit {
                    unit: watch.unit,
                    profile: owner.profile.clone(),
                    slot: owner.slot.clone(),
                    action: Action::Polling {
                        previous: Some(owner.rule),
                        next: None,
                    },
                });
            }
            Job::RestoreSettings(request) => {
                let rule = request.rules.polling?;
                let watch = self.reconnect.watches.get(&rule.pid)?;
                let slot = request.rules.slot.clone();
                let id = slot.as_ref().map_or(0, |s| s.id);
                if watch.unit != request.unit
                    || !request.rules.activate_polling && watch.owners.contains_key(&id)
                {
                    return None;
                }
                return Some(RuleEdit {
                    unit: watch.unit,
                    slot,
                    profile: self.restore_profile_name(rule.pid).to_owned(),
                    action: Action::Resuming(rule),
                });
            }
            Job::LightingRule(r) => {
                if r.scene.is_some() || !adaptive::candidate(r.pid) {
                    return None;
                }
                let unit = self.reconnect.watches.get(&r.pid)?.unit;
                #[cfg(target_os = "linux")]
                if r.pid == crate::catalog::display::FAST
                    && self.hardware.lighting_arrival(r.pid) != Some(unit)
                {
                    return None;
                }
                let active = r
                    .target
                    .as_ref()
                    .or_else(|| self.hardware.lighting_rules.get(&r.pid))?;
                let action = if r.target.is_some() {
                    Action::Lighting(active.options)
                } else {
                    // The device can have switched banks since the start.
                    // A capabilities change can also have disabled part of
                    // the rule. Revoke only the exact original receipt.
                    let previous = self
                        .restore_settings()
                        .get(&unit.folder())
                        .filter(|d| d.pid == unit.pid)?
                        .profiles
                        .get(&active.profile)
                        .filter(|s| s.slot == active.slot)?
                        .lighting?;
                    Action::StopLighting(previous)
                };
                return Some(RuleEdit {
                    unit,
                    profile: active.profile.clone(),
                    slot: active.slot.clone(),
                    action,
                });
            }
            _ => return None,
        };
        let unit = self.reconnect.watches.get(&pid)?.unit;
        let profile = self.restore_profile_name(pid).to_owned();
        let slot = if restore::multi_slot(pid) {
            Some(self.switching.identities.get(&pid)?.clone())
        } else {
            None
        };
        if let Job::Polling(_, reviewed) = job
            && (*reviewed != slot || !restore::profile_scope(pid, slot.as_ref()))
        {
            return None;
        }
        Some(RuleEdit {
            unit,
            profile,
            slot,
            action,
        })
    }
    pub(super) fn restore_button(&self, job: &Job) -> Option<ButtonEdit> {
        let Job::Button(target, Some(edit), ..) = job else {
            return None;
        };
        let pid = target.pid;
        // An activated local profile has a separate, complete input plan.
        if self.live_catalog_profile(pid)
            || self.game_owns_profile(pid)
            || edit.profile != self.restore_profile_name(pid)
        {
            return None;
        }
        Some(ButtonEdit {
            target: *target,
            unit: self.reconnect.watches.get(&pid)?.unit,
            slot: if restore::multi_slot(pid) {
                Some(self.switching.identities.get(&pid)?.clone())
            } else {
                None
            },
            profile: edit.profile.clone(),
            output: buttons::live::ConfirmedButton::capture(*target, edit)?,
        })
    }
    pub(super) fn restore_edits(&self, job: &Job) -> Vec<Edit> {
        let changes = match job {
            Job::Change(c) | Job::ManualRate(c, _) => std::slice::from_ref(c),
            Job::QuickLighting(plan) => plan.live_edits(),
            _ => &[],
        };
        changes
            .iter()
            .filter_map(|c| {
                let unit = self.reconnect.watches.get(&c.pid)?.unit;
                Edit::new(unit, self.restore_profile_name(c.pid).into(), *c)?
                    .pin(self.switching.identities.get(&c.pid).cloned())
            })
            .collect()
    }
    // RestoreSettings publishes the worker's current policy list immediately
    // before SettingsRestored. A partial restore may still have armed polling.
    fn track_rate_owner(&mut self, edit: &RuleEdit, reply: &Reply) {
        let id = edit.slot.as_ref().map_or(0, |s| s.id);
        let pid = edit.unit.pid;
        let Some(watch) = self.reconnect.get(edit.unit) else {
            return;
        };
        let rule = match edit.action {
            Action::Polling { next: Some(r), .. } if edit.confirmed(reply) => r,
            Action::Resuming(r)
                if matches!(reply, Reply::SettingsRestored(u, _, Some(status))
                        if *u == edit.unit && status.slot == id && status.rule == r) =>
            {
                r
            }
            _ => return,
        };
        watch.owners.insert(
            id,
            RateOwner {
                profile: edit.profile.clone(),
                slot: edit.slot.clone(),
                rule,
            },
        );
        self.reconnect.sessions.remove(&(pid, id));
    }

    pub(super) fn confirm_restore_edits(
        &mut self,
        reply: &Reply,
        write: Option<crate::catalog::WriteEvidence>,
    ) {
        if let Some(edit) = self.reconnect.button.take()
            && let Reply::Button(target, Ok(_), true, _) = reply
            && *target == edit.target
            && self.reconnect.get(edit.unit).is_some()
            && self.restore_profile_name(target.pid) == edit.profile
            && edit
                .slot
                .as_ref()
                .is_none_or(|slot| self.switching.identities.get(&target.pid) == Some(slot))
        {
            self.save_restore_settings(|book| {
                if let Some(saved) = restore::entry(book, edit.unit, edit.profile, edit.slot) {
                    edit.output.replace(&mut saved.buttons);
                }
            });
        }
        if let Some(rule) = self.reconnect.rule.take() {
            self.track_rate_owner(&rule, reply);
            if rule.stopped_on_error(reply) {
                self.save_restore_settings(|book| rule.revoke(book));
            } else if rule.confirmed(reply) {
                let current = match rule.action {
                    Action::Polling { next: None, .. } | Action::StopLighting(_) => true,
                    Action::Polling { next: Some(_), .. } => {
                        self.reconnect.get(rule.unit).is_some()
                            && self.restore_profile_name(rule.unit.pid) == rule.profile
                            && rule.slot.as_ref().is_none_or(|key| {
                                self.switching.identities.get(&rule.unit.pid) == Some(key)
                            })
                    }
                    Action::Lighting(_) => {
                        self.reconnect.get(rule.unit).is_some()
                            && self.restore_profile_name(rule.unit.pid) == rule.profile
                            && rule.slot.as_ref().is_none_or(|slot| {
                                self.switching.identities.get(&rule.unit.pid) == Some(slot)
                            })
                    }
                    Action::Resuming(_) => false,
                };
                if current {
                    if let Action::Polling {
                        previous: None,
                        next: Some(start),
                    } = rule.action
                        && !self.remember_fullscreen(start)
                    {
                        self.info("Smart Polling started for this session only. Check the saved profile before restarting.");
                        return;
                    }
                    let rate = rule.reported_rate(reply);
                    self.save_restore_settings(|book| rule.save(book, rate));
                }
            }
        }
        let edits = std::mem::take(&mut self.reconnect.edits);
        let Some(first) = edits.first() else { return };
        let unit = first.unit;
        if matches!(reply, Reply::UnconfirmedRate(pid, _) if *pid == unit.pid) {
            self.save_restore_settings(|book| first.revoke_rate(book));
            return;
        }
        // A physical switch can arrive before this completion. The new
        // bank can have the same local name and even the same setting.
        if self.hardware.inventory_failed()
            || first.profile != self.restore_profile_name(unit.pid)
            || first
                .slot()
                .is_some_and(|slot| self.switching.identities.get(&unit.pid) != Some(slot))
        {
            return;
        }
        let Some(w) = self.reconnect.get(unit) else {
            return;
        };
        // A foreground edit takes precedence over a delayed wake event.
        if first.shared() {
            w.device_due = false;
        } else {
            w.due = false;
        }
        if let Reply::Controls(pid, Ok(rows)) | Reply::QuickLighting(pid, None, Ok(rows)) = reply
            && *pid == unit.pid
        {
            w.observe(true);
            self.save_restore_settings(|book| {
                for edit in edits {
                    edit.confirm(rows, book);
                }
            });
        } else if matches!(reply, Reply::Controls(pid, Err(_)) if *pid == unit.pid)
            && matches!(
                write,
                Some(crate::catalog::WriteEvidence::RuleStopped { .. })
            )
        {
            self.save_restore_settings(|book| first.revoke_stopped_rule(book));
        }
    }
    pub(super) fn follow_restore_settings(&mut self, model: u16, old: &str, new: Option<&str>) {
        self.follow_restore_sessions(model, old, new);
        if !self.restore_settings().is_empty() {
            self.save_restore_settings(|book| follow_settings(book, model, old, new));
        }
    }
    pub(super) fn follow_restore_sessions(&mut self, model: u16, old: &str, new: Option<&str>) {
        for ((pid, _), owner) in &mut self.reconnect.sessions {
            if PRODUCTS[pid].model == model && owner.profile == old {
                owner.profile = new.unwrap_or_default().to_owned();
            }
        }
        for watch in self
            .reconnect
            .watches
            .values_mut()
            .filter(|w| PRODUCTS[&w.unit.pid].model == model)
        {
            if let Handover::Selected(name, _) = &mut watch.rate
                && name == old
            {
                if let Some(new) = new {
                    new.clone_into(name);
                } else {
                    watch.rate = Handover::Done;
                    watch.due = false;
                }
            }
            for owner in watch.owners.values_mut().filter(|o| o.profile == old) {
                // A deleted profile may later be recreated with the same name.
                // An empty name cannot identify an approved local profile.
                owner.profile = new.unwrap_or_default().to_owned();
            }
        }
    }
    pub(super) fn polling_profile_pending(&self, pid: u16) -> bool {
        self.reconnect
            .watches
            .get(&pid)
            .is_some_and(|w| matches!(w.rate, Handover::Selected(..) | Handover::Applying))
    }

    // An unopened device editor is read-only for manual edits. A verified
    // physical switch or a tray selection can still activate a linked
    // profile while another device is being edited.
    fn polling_selection_live(&self, pid: u16) -> bool {
        !self.game_owns_profile(pid)
            && if self.product.opened(pid) {
                !self.polling_preview(pid)
            } else {
                !self.catalog_inactive(pid, false)
            }
    }

    pub(super) fn polling_profile_selected(&mut self, pid: u16) {
        self.cancel_rate_edit(pid);
        self.reconnect.selected(pid);
        if !PRODUCTS.get(&pid).is_some_and(|p| p.switching()) || !self.polling_selection_live(pid) {
            return;
        }
        let slot = if restore::multi_slot(pid) {
            let Some(slot) = self
                .switching
                .identities
                .get(&pid)
                .filter(|slot| Some(slot.id) == self.active_catalog_slot(pid))
            else {
                return;
            };
            Some(slot.clone())
        } else {
            None
        };
        let profile = self.restore_profile_name(pid).to_owned();
        if let Some(w) = self.reconnect.watches.get_mut(&pid) {
            w.rate = Handover::Selected(profile, slot);
        }
    }

    pub(super) fn poll_restores(&mut self, ctx: &Context) {
        if self.reconnect.watches.is_empty()
            || self.stopped
            || self.closing
            || self.load_error.is_some()
            || self.import_modal()
            || self.welcome.is_some()
            || self.pending.is_some()
            || self.confirmation.is_some()
            || self.pair.busy()
            || self.switching_busy()
            || self.recorder.is_some()
            || self.edits_pending()
            || self.product.memory_busy()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return;
        }
        let now = Instant::now();
        let mut color_check = None;
        for &pid in &self.hardware.connected {
            if self.resume.waiting(pid) {
                continue;
            }
            let Some(w) = self.reconnect.watches.get(&pid) else {
                continue;
            };
            let unit = w.unit;
            let probe = audio_presence::supported(pid);
            if !w.ready(probe, now) {
                if !w.checking
                    && (w.wake_color || now >= w.check_at)
                    && wireless::supported(pid)
                    && !self.hardware.radios.contains_key(&pid)
                    && color_check.is_none_or(|(due, _)| (!w.wake_color, w.check_at) < due)
                {
                    color_check = Some(((!w.wake_color, w.check_at), unit));
                }
                continue;
            }
            // Only the explicitly selected profile may take over a running
            // rule, and only once for this exact connection and slot.
            if let Handover::Selected(name, slot) = &w.rate {
                let current = name == self.restore_profile_name(pid)
                    && self.polling_selection_live(pid)
                    && slot.as_ref().is_none_or(|key| {
                        self.switching.identities.get(&pid) == Some(key)
                            && self.active_catalog_slot(pid) == Some(key.id)
                    });
                let request = current
                    .then(|| {
                        Request::polling_activation(
                            unit,
                            slot.clone(),
                            self.saved_settings(unit),
                            self.library.products.get(&PRODUCTS[&pid].model),
                        )
                    })
                    .flatten();
                let retry = Handover::Selected(name.clone(), slot.clone());
                let Some(w) = self.reconnect.get(unit) else {
                    continue;
                };
                w.rate = Handover::Done;
                if !current {
                    // A superseded selection must not apply the replacement
                    // profile's other settings as a side effect either.
                    w.due = false;
                }
                if let Some(request) = request {
                    w.rate = Handover::Applying;
                    self.send(Job::RestoreSettings(Box::new(request)));
                    if self.pending.is_none() {
                        if let Some(w) = self.reconnect.get(unit) {
                            w.rate = retry;
                        }
                        return;
                    }
                    self.hardware.forget_reading(pid);
                    if self.hardware.selected == Some(pid) {
                        // A stop reply must not briefly present the old
                        // rule's desktop rate as the incoming live value.
                        for (c, reading, edit) in &mut self.hardware.readings {
                            if c.polling_control() {
                                *reading =
                                    Err("Reading the selected profile's polling rate…".into());
                                *edit = None;
                            }
                        }
                    }
                    return;
                }
            }
            let rate_done = self
                .reconnect
                .watches
                .get(&pid)
                .is_some_and(|w| matches!(w.rate, Handover::Done));
            let request = self.matching_settings(unit).and_then(|s| {
                Request::from_profile(
                    unit,
                    s,
                    self.library.products.get(&PRODUCTS[&pid].model),
                    &self.library.macros,
                    self.hardware.plates.get(&pid).copied(),
                )
            });
            let request = request
                .map(|mut request| {
                    if rate_done {
                        request.skip_polling();
                    }
                    request
                })
                .filter(|_| self.profile_restore_allowed(pid));
            let shared = self
                .shared_settings(unit)
                .and_then(|s| Request::from_device(unit, s));
            #[cfg(windows)]
            let wait_for_mode = request.as_ref().is_some_and(|r| r.touches_gaming_mode())
                && crate::catalog::gaming::hybrid::test_connection(pid)
                && (self.hybrid_transition_busy(pid) || self.hybrid_waiting_for_off(pid));
            let Some(w) = self.reconnect.get(unit) else {
                continue;
            };
            if request.is_none() && shared.is_none() {
                w.due = false;
                w.device_due = false;
                w.check_at = now + Duration::from_secs(4);
                continue;
            }
            if probe && w.check_at <= now {
                if self.worker.submit(Job::WirelessPresence(unit)).is_err() {
                    self.worker_stopped();
                    return;
                }
                w.checking = true;
                continue;
            }
            if probe && w.online != Some(true) {
                continue;
            }
            // Consume each approved restore once. Wait for a live handover,
            // but a failed submission must never be retried every UI tick.
            if std::mem::take(&mut w.device_due)
                && let Some(shared) = shared
            {
                self.send(Job::RestoreSettings(Box::new(shared)));
                return;
            }
            if w.due {
                if let Some(request) = request {
                    #[cfg(windows)]
                    if wait_for_mode {
                        continue;
                    }
                    w.due = false;
                    self.send(Job::RestoreSettings(Box::new(request)));
                    return;
                }
                w.due = false;
            }
        }
        if let Some((_, unit)) = color_check {
            self.poll_wireless_color(unit, now);
        }
    }

    /// A shared dock already removes sleeping children from its inventory.
    /// Check a direct dongle only while this profile owns a verified color.
    fn poll_wireless_color(&mut self, unit: Unit, now: Instant) {
        let pid = unit.pid;
        let Some(w) = self.reconnect.get(unit) else {
            return;
        };
        let wake = std::mem::take(&mut w.wake_color);
        w.check_at = now + Duration::from_secs(4);
        if !self.hardware.allows_lighting(pid)
            || self.game_owns_profile(pid)
            || self.product.opened(pid) && self.product.edit_locally && self.product.preview
            || self.catalog_inactive(pid, false)
            || self.playing_on(crate::studio::Output::model(PRODUCTS[&pid].model))
        {
            return;
        }
        let Some(saved) = self
            .matching_settings(unit)
            .filter(|s| s.follows_static_color())
        else {
            return;
        };
        let Some(request) = Request::from_profile(
            unit,
            saved,
            self.library.products.get(&PRODUCTS[&pid].model),
            &self.library.macros,
            self.hardware.plates.get(&pid).copied(),
        )
        .and_then(Request::wake_color) else {
            return;
        };
        if wake {
            self.send(Job::RestoreSettings(Box::new(request)));
        } else if self.worker.submit(Job::WirelessPresence(unit)).is_err() {
            self.worker_stopped();
        } else if let Some(w) = self.reconnect.get(unit) {
            w.checking = true;
        }
    }

    pub(super) fn settings_restored(&mut self, unit: Unit, result: Result<usize, String>) {
        let Some(w) = self.reconnect.get(unit) else {
            return;
        };
        if matches!(w.rate, Handover::Applying) {
            w.rate = Handover::Done;
        }
        if let Err(e) = &result {
            w.error = Some(e.clone());
            self.info(format!(
                "{} · Check device settings. {e}",
                PRODUCTS[&unit.pid].name
            ));
        }
        if self.hardware.selected == Some(unit.pid) && self.page == Screen::Product {
            self.hardware.queue_read(unit.pid);
        }
    }

    pub(super) fn restore_overview(&mut self, ui: &mut Ui, pid: u16) {
        let Some(w) = self.reconnect.watches.get(&pid) else {
            return;
        };
        let unit = w.unit;
        if let Some(e) = &w.error {
            ui.colored_label(Color32::LIGHT_RED, notice(e));
        }
        let mut shown = false;
        for (shared, label) in [
            (true, tr("Restore device settings on reconnect")),
            (false, tr("Restore profile settings on reconnect")),
        ] {
            let Some(saved) = (if shared {
                self.shared_settings(unit)
            } else {
                self.saved_settings(unit)
            }) else {
                continue;
            };
            let mut fields = saved
                .controls(pid, shared)
                .map(|(c, _)| tr(c.label()).to_owned())
                .collect::<Vec<_>>();
            if !shared {
                for key in saved.values.keys() {
                    if let Some(n) = key.strip_prefix("zone-") {
                        fields.push(trf!("Zone {0} brightness", n));
                    } else if let Some(n) = key.strip_prefix("effect-") {
                        fields.push(trf!("Zone {0} effect", n));
                    }
                }
            }
            if saved.polling.is_some() {
                fields.push(tr("Smart Polling").into());
            }
            if !saved.buttons.is_empty() {
                fields.push(tr("Button assignments").into());
            }
            if saved.dock_battery && !shared && crate::catalog::scenes::dock::supported(pid) {
                fields.push(tr("Battery Level").into());
            }
            if saved.lighting.is_some() {
                fields.push(tr("Lighting rules").into());
            }
            if fields.is_empty() {
                continue;
            }
            shown = true;
            let mut enabled = !saved.paused;
            let changed = ui.checkbox(&mut enabled, label).changed();
            caption(ui, fields.join(" · "));
            if !changed {
                continue;
            }
            let name = self.restore_profile_name(pid).to_owned();
            self.save_restore_settings(|book| {
                if let Some(s) = book.get_mut(&unit.folder()).and_then(|d| {
                    if shared {
                        d.shared.as_mut()
                    } else {
                        d.profiles.get_mut(&name)
                    }
                }) {
                    s.paused = !enabled;
                }
            });
        }
        if !shown {
            caption(
                ui,
                tr("Confirmed settings can be restored when this device reconnects."),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_rule_review_scopes_legacy_rates_and_never_grants_a_different_desktop() {
        use crate::catalog::{Value, saved::setting_key};
        use crate::product::{Preference, preference_key};
        let mut app = App::workspace(&Context::default());
        let pid = 0x02b4;
        let model = PRODUCTS[&pid].model;
        let unit = Unit::new(pid, b"receiver", 1);
        let rule = polling::Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let slot = Slot {
            identity: Some([7; 16]),
            ..Slot::named(2, "Desk")
        };
        app.reconnect.observe(&BTreeMap::from([(pid, unit)]));
        let job = Job::Polling(rule, Some(slot.clone()));
        let legacy = preference_key("Performance", "Polling Rate", "Full-Screen Polling Rate");
        let set = app.library.products.entry(model).or_default();
        let name = set.selected.clone();
        set.preferences
            .entry(name.clone())
            .or_default()
            .insert(legacy.clone(), Preference::Number(4000));
        // A matching label and slot number cannot authorize automatic
        // resumption after an unreadable or erased USB profile header.
        for identity in [None, Some([0; 16]), Some([0xff; 16])] {
            let erased = Slot {
                identity,
                ..slot.clone()
            };
            app.switching.identities.insert(pid, erased.clone());
            assert!(app.rule_edit(&Job::Polling(rule, Some(erased))).is_none());
        }
        app.switching.identities.insert(pid, slot);
        let edit = app.rule_edit(&job).unwrap();
        let mut book = restore::Book::new();
        edit.save(&mut book, None);
        let original = &app.library.products[&model];
        let saved = &book[&unit.folder()].profiles[&name];
        let resumes = |p: &crate::product::Profiles| {
            Request::from_profile(unit, saved, Some(p), &[], None)
                .and_then(|request| request.rules.polling)
        };
        assert!(resumes(original).is_none());
        let scoped = app.scoped_polling_profile(rule).unwrap().unwrap();
        let profiles = &scoped.products[&model];
        assert_eq!(resumes(profiles), Some(rule));
        let form = &profiles.preferences[&name];
        assert_eq!(form[&legacy], Preference::Number(4000));
        assert!(!form.contains_key(&polling::preference(0x02b3)));
        assert!(!original.preferences[&name].contains_key(&polling::preference(pid)));
        assert!(profiles.settings.is_empty());
        app.library = scoped;
        assert!(app.scoped_polling_profile(rule).unwrap().is_none());
        let control = PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| c.polling_control())
            .unwrap();
        let set = app.library.products.get_mut(&model).unwrap();
        set.settings
            .entry(name)
            .or_default()
            .entry(pid)
            .or_default()
            .insert(setting_key(*control), Value::Polling(500));
        assert!(resumes(set).is_none());
        assert!(app.rule_edit(&job).is_none());
        assert!(app.scoped_polling_profile(rule).is_err());
    }

    #[test]
    fn session_only_rate_edits_follow_the_reviewed_profile_without_approving_resume() {
        let pid = 0x02b4;
        let model = PRODUCTS[&pid].model;
        let mut app = App::workspace(&Context::default());
        let slot = Slot {
            id: 1,
            label: "Bank".into(),
            identity: Some([1; 16]),
        };
        let rule = polling::Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let mut status = polling::Status {
            rule,
            slot: 1,
            rate: Some(1000),
            live_selector: true,
        };
        let job = Job::Polling(rule, Some(slot.clone()));
        app.switching.identities.insert(pid, slot.clone());
        app.library.products.entry(model).or_default().selected = "Work".into();
        assert!(app.rule_edit(&job).is_none());
        app.pin_session_rate(&job, false);
        app.reconnect.rate_status(pid, &[status]);
        assert!(app.editing_rate_owner(status));
        app.library.products.get_mut(&model).unwrap().selected = "Play".into();
        assert!(!app.editing_rate_owner(status));
        app.follow_restore_settings(model, "Work", Some("Desk"));
        app.library.products.get_mut(&model).unwrap().selected = "Desk".into();
        status.rule.fullscreen = 2000;
        app.reconnect.rate_status(pid, &[status]);
        assert!(app.editing_rate_owner(status));
        let unit = Unit::new(pid, b"later", 1);
        app.reconnect.observe(&BTreeMap::from([(pid, unit)]));
        assert!(app.rule_edit(&Job::ReviseRate(status, rule)).is_none());
        assert!(app.rule_edit(&Job::StopRate(pid, 1)).is_none());
        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
        assert!(!app.editing_rate_owner(status));
        app.switching.identities.insert(pid, slot);
        app.follow_restore_settings(model, "Desk", None);
        assert!(!app.editing_rate_owner(status));
        app.reconnect.rate_status(pid, &[]);
        assert!(app.reconnect.sessions.is_empty());
        app.pin_session_rate(&job, false);
        app.reconnect.disconnected(pid);
        assert!(app.reconnect.sessions.is_empty());
    }

    #[test]
    fn rate_revisions_require_the_exact_active_bank_and_keep_the_desktop_restore() {
        use crate::catalog::{Value, saved::setting_key};
        let unit = Unit::new(0x2b4, b"receiver", 1);
        let old = polling::Rule {
            pid: unit.pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let next = polling::Rule {
            desktop: 500,
            fullscreen: 2000,
            ..old
        };
        let slot = Slot {
            id: 2,
            label: "Desk".into(),
            identity: Some([7; 16]),
        };
        let prior = polling::Status {
            slot: slot.id,
            rule: old,
            rate: Some(1000),
            live_selector: true,
        };
        let mut app = App::workspace(&Context::default());
        app.reconnect.observe(&BTreeMap::from([(unit.pid, unit)]));
        app.switching.identities.insert(unit.pid, slot.clone());
        let job = Job::ReviseRate(prior, next);
        // No recorded owner, e.g. a session-only rule that started before
        // this unit could be identified, cannot become a remembered rule.
        assert!(app.rule_edit(&job).is_none());
        let start = app
            .rule_edit(&Job::Polling(old, Some(slot.clone())))
            .unwrap();
        app.track_rate_owner(
            &start,
            &Reply::Polling(unit.pid, vec![prior], String::new()),
        );
        let edit = app.rule_edit(&job).unwrap();
        let status = polling::Status {
            rule: next,
            rate: Some(2000),
            ..prior
        };
        let reply = |s| Reply::Polling(unit.pid, vec![s], String::new());
        assert!(!edit.confirmed(&reply(polling::Status { slot: 1, ..status })));
        assert!(!edit.confirmed(&reply(polling::Status {
            rate: None,
            ..status
        })));
        assert!(!edit.confirmed(&Reply::Polling(unit.pid, vec![status], "Failed".into())));
        assert!(edit.confirmed(&reply(status)));
        let mut book = restore::Book::new();
        let key = setting_key(
            *PRODUCTS[&unit.pid]
                .controls
                .iter()
                .find(|c| c.polling_control())
                .unwrap(),
        );
        let profile = edit.profile.clone();
        let saved = restore::entry(&mut book, unit, profile.clone(), Some(slot.clone())).unwrap();
        saved
            .values
            .insert(key.clone(), restore::Target::Setting(Value::Polling(1000)));
        // A revoked rule must stay revoked even on a successful reply.
        let mut revoked = book.clone();
        let before = revoked.clone();
        app.rule_edit(&job).unwrap().save(&mut revoked, Some(2000));
        assert!(revoked == before);
        let saved = restore::entry(&mut book, unit, profile.clone(), Some(slot.clone())).unwrap();
        saved.polling = Some(old);
        let confirmed = edit.reported_rate(&reply(status));
        let mut first = book.clone();
        first
            .get_mut(&unit.folder())
            .unwrap()
            .profiles
            .get_mut(&profile)
            .unwrap()
            .values
            .clear();
        app.rule_edit(&job).unwrap().save(&mut first, confirmed);
        assert!(matches!(
            first[&unit.folder()].profiles[&profile].values.get(&key),
            Some(restore::Target::Setting(Value::Polling(500)))
        ));
        edit.save(&mut book, confirmed);
        let saved = restore::entry(&mut book, unit, profile, Some(slot.clone())).unwrap();
        assert_eq!(saved.polling, Some(next));
        assert!(matches!(
            saved.values.get(&key),
            Some(restore::Target::Setting(Value::Polling(500)))
        ));
        app.switching.identities.get_mut(&unit.pid).unwrap().id = 1;
        assert!(app.rule_edit(&job).is_none());
    }

    #[test]
    fn full_screen_edits_never_approve_a_desktop_that_was_not_confirmed() {
        let unit = Unit::new(0x6e, b"mouse", 1);
        let old = polling::Rule {
            pid: unit.pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let mut book = restore::Book::new();
        let saved = restore::entry(&mut book, unit, "Work".into(), None).unwrap();
        saved.polling = Some(old);
        for (new, live, authorized) in [
            (
                polling::Rule {
                    fullscreen: 125,
                    ..old
                },
                1000,
                false,
            ),
            (
                polling::Rule {
                    desktop: 125,
                    ..old
                },
                500,
                false,
            ),
            (
                polling::Rule {
                    desktop: 125,
                    ..old
                },
                125,
                true,
            ),
        ] {
            let mut state = book.clone();
            let edit = RuleEdit {
                unit,
                profile: "Work".into(),
                slot: None,
                action: Action::Polling {
                    previous: Some(old),
                    next: Some(new),
                },
            };
            edit.save(&mut state, Some(live));
            let saved = &state[&unit.folder()].profiles["Work"];
            assert_eq!(saved.polling, Some(new));
            assert_eq!(!saved.values.is_empty(), authorized);
        }
    }

    #[test]
    fn uncertain_rate_revision_revokes_only_the_old_desktop_and_rule() {
        use crate::catalog::{Value, saved::setting_key};
        let unit = Unit::new(0x6e, b"mouse", 1);
        let previous = polling::Rule {
            pid: unit.pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let next = polling::Rule {
            desktop: 500,
            ..previous
        };
        let mut book = restore::Book::new();
        let saved = restore::entry(&mut book, unit, "Work".into(), None).unwrap();
        saved.polling = Some(previous);
        let key = setting_key(
            *PRODUCTS[&unit.pid]
                .controls
                .iter()
                .find(|c| c.polling_control())
                .unwrap(),
        );
        saved
            .values
            .insert(key.clone(), restore::Target::Setting(Value::Polling(1000)));
        saved.paused = true;
        let edit = RuleEdit {
            unit,
            slot: None,
            profile: "Work".into(),
            action: Action::Polling {
                previous: Some(previous),
                next: Some(next),
            },
        };
        let busy = polling::Status {
            slot: 0,
            rate: Some(1000),
            live_selector: true,
            rule: previous,
        };
        assert!(!edit.stopped_on_error(&Reply::Polling(unit.pid, vec![busy], "Busy".into())));
        assert!(edit.stopped_on_error(&Reply::Polling(
            unit.pid,
            vec![],
            "Verify the live rate".into()
        )));
        let mut idle = book.clone();
        edit.revoke(&mut book);
        let saved = &book[&unit.folder()].profiles["Work"];
        assert!(saved.paused);
        assert!(saved.polling.is_none() && !saved.values.contains_key(&key));
        edit.save(&mut idle, Some(next.desktop));
        let saved = &idle[&unit.folder()].profiles["Work"];
        assert!(saved.polling.is_none() && saved.values.contains_key(&key));
    }

    #[test]
    fn a_playback_rule_never_approves_a_later_connection() {
        let mut app = App::workspace(&Context::default());
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        for pid in PRODUCTS
            .keys()
            .copied()
            .filter(|&pid| adaptive::playback_only(pid) || adaptive::headset_effect(pid))
        {
            let unit = Unit::new(pid, b"USB", 1);
            app.hardware.connected = vec![pid];
            app.hardware.arrivals.insert(pid, unit);
            app.reconnect.observe(&[(pid, unit)].into());
            let settings = adaptive::Settings {
                profile: "Default".into(),
                slot: None,
                options: adaptive::Options {
                    display: true,
                    ..Default::default()
                },
            };
            for scene in [None, Some(1)] {
                app.hardware.lighting_rules.clear();
                let start = Job::LightingRule(adaptive::Request {
                    pid,
                    scene,
                    target: Some(settings.clone()),
                });
                assert!(app.rule_edit(&start).is_none());
                app.hardware.lighting_rules.insert(pid, settings.clone());
                let stop = Job::LightingRule(adaptive::Request {
                    pid,
                    scene,
                    target: None,
                });
                assert!(app.rule_edit(&stop).is_none());
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn raptor_lighting_start_and_stop_belong_only_to_the_selected_stand() {
        use crate::catalog::display::{FAST, Target};
        let (a, b) = (Target::from("test-a"), Target::from("test-b"));
        let mut app = App::workspace(&Context::default());
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        app.hardware.connected = vec![FAST];
        app.hardware.raptors.usb = vec![a.clone(), b.clone()];
        let unit = |t: &Target| Unit::new(FAST, t.usb.as_bytes(), 0);
        let (first, last) = (unit(&a), unit(&b));
        // A stale discovery entry for the other USB endpoint is never
        // evidence that this command can be saved against that endpoint.
        app.reconnect.observe(&[(FAST, last)].into());
        app.hardware.arrivals.insert(FAST, last);
        app.hardware.select_raptor(a.clone());
        let options = adaptive::Options {
            display: true,
            ..Default::default()
        };
        let active = adaptive::Settings {
            profile: "Default".into(),
            slot: None,
            options,
        };
        let start = Job::LightingRule(adaptive::Request {
            pid: FAST,
            scene: None,
            target: Some(active.clone()),
        });
        assert!(app.rule_edit(&start).is_none());
        for (target, current) in [(&a, first), (&b, last)] {
            app.raptor_selected(target.clone());
            assert_eq!(app.hardware.arrival(FAST), Some(current));
            let watch = &app.reconnect.watches[&FAST];
            assert_eq!(watch.unit, current);
            assert!(!watch.due && !watch.device_due);
            app.reconnect.rule = app.rule_edit(&start);
            assert_eq!(app.reconnect.rule.as_ref().unwrap().unit, current);
            app.confirm_restore_edits(&Reply::LightingRule(FAST, Ok(true)), None);
            assert_eq!(
                app.saved_settings(current).and_then(|s| s.lighting),
                Some(options)
            );
        }
        app.raptor_selected(a);
        app.hardware.lighting_rules.insert(FAST, active);
        let stop = Job::LightingRule(adaptive::Request {
            pid: FAST,
            scene: None,
            target: None,
        });
        app.reconnect.rule = app.rule_edit(&stop);
        app.confirm_restore_edits(&Reply::LightingRule(FAST, Ok(false)), None);
        assert_eq!(app.saved_settings(first).and_then(|s| s.lighting), None);
        assert_eq!(
            app.saved_settings(last).and_then(|s| s.lighting),
            Some(options)
        );
    }

    #[test]
    fn a_lighting_stop_revokes_only_the_original_receipt_even_when_recovery_fails() {
        let unit = Unit::new(0x2b4, b"receiver", 1);
        let slot = Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([1; 16]),
        };
        let options = adaptive::Options {
            display: true,
            ..Default::default()
        };
        let active = adaptive::Settings {
            profile: "Work".into(),
            slot: Some(slot.clone()),
            options,
        };
        let mut app = App::workspace(&Context::default());
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        app.reconnect.observe(&BTreeMap::from([(unit.pid, unit)]));
        app.hardware.lighting_rules.insert(unit.pid, active);
        let stop = Job::LightingRule(adaptive::Request {
            pid: unit.pid,
            scene: None,
            target: None,
        });
        // A session-only rule must not create an approval on Stop.
        assert!(app.rule_edit(&stop).is_none());
        app.save_restore_settings(|book| {
            for name in ["Work", "Other"] {
                restore::entry(book, unit, name.into(), Some(slot.clone()))
                    .unwrap()
                    .lighting = Some(options);
            }
        });
        // No new active slot identity is required just to revoke permission.
        let edit = app.rule_edit(&stop).unwrap();
        assert!(!edit.confirmed(&Reply::LightingRule(unit.pid, Ok(true))));
        assert!(!edit.confirmed(&Reply::LightingRule(0x25d, Err("Disconnected".into()))));
        let mut replacement = app.restore_settings().clone();
        let other = Slot {
            identity: Some([2; 16]),
            ..slot
        };
        restore::entry(&mut replacement, unit, "Work".into(), Some(other))
            .unwrap()
            .lighting = Some(options);
        let before = replacement.clone();
        edit.save(&mut replacement, None);
        assert!(replacement == before);
        let mut revised = app.restore_settings().clone();
        revised
            .get_mut(&unit.folder())
            .unwrap()
            .profiles
            .get_mut("Work")
            .unwrap()
            .lighting = Some(adaptive::Options {
            minutes: Some(1),
            ..options
        });
        let before = revised.clone();
        app.rule_edit(&stop).unwrap().save(&mut revised, None);
        assert!(revised == before);
        app.reconnect.rule = app.rule_edit(&stop);
        app.confirm_restore_edits(
            &Reply::LightingRule(unit.pid, Err("Level unavailable".into())),
            None,
        );
        let profiles = &app.restore_settings()[&unit.folder()].profiles;
        assert_eq!(profiles["Work"].lighting, None);
        assert_eq!(profiles["Other"].lighting, Some(options));
        assert!(app.rule_edit(&stop).is_none());
    }

    #[test]
    fn stopping_an_inactive_bank_revokes_only_the_origin_even_if_restore_failed() {
        let unit = Unit::new(0x2b4, b"receiver", 1);
        let slot = Slot {
            id: 1,
            label: "Work".into(),
            identity: Some([1; 16]),
        };
        let other = Slot {
            id: 2,
            label: "Play".into(),
            identity: Some([2; 16]),
        };
        let rule = polling::Rule {
            pid: unit.pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let status = polling::Status {
            rule,
            slot: 1,
            rate: Some(1000),
            live_selector: true,
        };
        let mut app = App::workspace(&Context::default());
        app.reconnect.observe(&BTreeMap::from([(unit.pid, unit)]));
        app.switching.identities.insert(unit.pid, slot.clone());
        let mut book = restore::Book::new();
        let start = app
            .rule_edit(&Job::Polling(rule, Some(slot.clone())))
            .unwrap();
        let owner = start.profile.clone();
        app.track_rate_owner(
            &start,
            &Reply::Polling(unit.pid, vec![status], String::new()),
        );
        start.save(&mut book, None);
        restore::entry(&mut book, unit, "Play".into(), Some(other.clone()))
            .unwrap()
            .polling = Some(rule);
        assert!(app.editing_rate_owner(status));
        let set = app
            .library
            .products
            .entry(PRODUCTS[&unit.pid].model)
            .or_default();
        set.selected = "Play".into();
        assert!(!app.editing_rate_owner(status));
        assert!(app.rule_edit(&Job::ReviseRate(status, rule)).is_none());
        app.switching.identities.insert(unit.pid, other);
        let stop = Job::StopRate(unit.pid, 1);
        let edit = app.rule_edit(&stop).unwrap();
        assert!(!edit.confirmed(&Reply::Polling(unit.pid, vec![status], String::new())));
        assert!(edit.confirmed(&Reply::Polling(unit.pid, vec![], "Slot changed".into())));
        edit.save(&mut book, None);
        let profiles = &book[&unit.folder()].profiles;
        assert_eq!(profiles.len(), 2);
        assert!(profiles[&owner].polling.is_none());
        assert_eq!(profiles[&owner].slot.as_ref(), Some(&slot));
        assert_eq!(profiles["Play"].polling, Some(rule));

        // Don't transfer a stop to a new bank at the same physical index.
        let replacement = Slot {
            identity: Some([9; 16]),
            ..slot
        };
        restore::entry(&mut book, unit, owner, Some(replacement))
            .unwrap()
            .polling = Some(rule);
        let before = book.clone();
        app.rule_edit(&stop).unwrap().save(&mut book, None);
        assert!(book == before);
        app.reconnect.rate_status(unit.pid, &[]);
        assert!(app.rule_edit(&stop).is_none());
    }

    #[test]
    fn a_resumed_rule_keeps_its_original_unit_and_does_not_create_an_approval() {
        let unit = Unit::new(0x6e, b"mouse", 1);
        let rule = polling::Rule {
            pid: unit.pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let status = polling::Status {
            slot: 0,
            rule,
            rate: Some(500),
            live_selector: true,
        };
        let mut app = App::workspace(&Context::default());
        app.reconnect.observe(&BTreeMap::from([(unit.pid, unit)]));
        let edit = RuleEdit {
            unit,
            profile: "Work".into(),
            slot: None,
            action: Action::Resuming(rule),
        };
        let stop = Job::StopRate(unit.pid, 0);
        app.hardware.polling.insert(unit.pid, vec![status]);
        app.track_rate_owner(&edit, &Reply::SettingsRestored(unit, Ok(1), None));
        assert!(app.rule_edit(&stop).is_none());
        app.track_rate_owner(
            &edit,
            &Reply::SettingsRestored(unit, Err("Lighting failed".into()), Some(status)),
        );
        let mut book = restore::Book::new();
        let stop_edit = app.rule_edit(&stop).unwrap();
        assert_eq!(stop_edit.profile, "Work");
        stop_edit.save(&mut book, None);
        assert!(book.is_empty());

        // A stale snapshot, an unrelated success or a rejected handoff
        // cannot transfer ownership, even for identical rates.
        let next = RuleEdit {
            profile: "Play".into(),
            ..edit
        };
        for reply in [
            Reply::SettingsRestored(unit, Err("Connection changed".into()), None),
            Reply::SettingsRestored(unit, Ok(1), None),
            Reply::SettingsRestored(unit, Ok(1), Some(polling::Status { slot: 1, ..status })),
        ] {
            app.track_rate_owner(&next, &reply);
            assert_eq!(app.rule_edit(&stop).unwrap().profile, "Work");
        }
        app.track_rate_owner(&next, &Reply::SettingsRestored(unit, Ok(0), Some(status)));
        assert_eq!(app.rule_edit(&stop).unwrap().profile, "Play");
        let other = Unit::new(unit.pid, b"another", 2);
        app.reconnect.observe(&BTreeMap::from([(unit.pid, other)]));
        assert!(app.rule_edit(&stop).is_none());
    }

    #[test]
    fn background_slot_selection_follows_a_rename_but_not_a_replacement() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x02b4;
        let model = PRODUCTS[&pid].model;
        let unit = Unit::new(pid, b"receiver", 2);
        let slot = Slot {
            id: 2,
            label: "Desk".into(),
            identity: Some([1; 16]),
        };
        app.hardware.connected.push(pid);
        app.reconnect.observe(&BTreeMap::from([(pid, unit)]));
        let set = app.library.products.entry(model).or_default();
        set.selected = "Desk".into();
        set.entries.insert("Desk".into(), Default::default());
        set.link_slot(2, None, "Desk".into());
        set.stored_slots.insert(2, slot.clone());
        app.switching.observe(pid, 2, Some(slot.clone()));
        assert!(!app.product.opened(pid));
        assert!(
            app.catalog_preview(pid),
            "background editors cannot issue manual writes"
        );
        app.polling_profile_selected(pid);
        assert!(app.polling_profile_pending(pid));
        app.follow_restore_settings(model, "Desk", Some("Work"));
        assert!(matches!(&app.reconnect.get(unit).unwrap().rate,
            Handover::Selected(name, Some(key)) if name == "Work" && key == &slot));
        app.follow_restore_settings(model, "Work", None);
        assert!(!app.polling_profile_pending(pid));
        assert!(!app.reconnect.get(unit).unwrap().due);

        app.polling_profile_selected(pid);
        assert!(app.polling_profile_pending(pid));
        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
        assert!(!app.polling_selection_live(pid));
        app.polling_profile_selected(pid);
        assert!(!app.polling_profile_pending(pid));
    }

    #[test]
    fn mouse_radio_wake_does_not_rearm_other_settings_or_cross_receivers() {
        let unit = Unit::new(0xab, b"receiver", 1);
        let mut state = State::default();
        state.observe(&BTreeMap::from([(unit.pid, unit)]));
        let w = state.get(unit).unwrap();
        w.due = false;
        w.device_due = false;
        for result in [
            Ok(true),
            Err("busy".into()),
            Ok(true),
            Ok(false),
            Err("busy".into()),
        ] {
            state.presence(unit, result);
            let w = state.get(unit).unwrap();
            assert!(!w.due && !w.device_due && !w.wake_color);
        }
        state.presence(unit, Ok(true));
        let w = state.get(unit).unwrap();
        assert!(w.wake_color && !w.due && !w.device_due);
        state.selected(unit.pid);
        assert!(!state.get(unit).unwrap().wake_color);
        state.presence(unit, Ok(false));
        let new = Unit::new(unit.pid, b"replacement", 2);
        state.observe(&BTreeMap::from([(unit.pid, new)]));
        state.presence(unit, Ok(true));
        let w = state.get(new).unwrap();
        assert!(w.online.is_none() && !w.wake_color);
    }

    #[test]
    fn wake_on_the_same_receiver_rearms_once_and_ignores_timeouts() {
        let u = Unit::new(0x51a, b"receiver", 1);
        let mut state = State::default();
        let receivers = BTreeMap::from([(u.pid, u)]);
        state.observe(&receivers);
        assert!(state.get(u).unwrap().ready(true, Instant::now()));
        state.presence(u, Ok(true));
        let w = state.get(u).unwrap();
        assert!(w.ready(true, Instant::now()));
        w.due = false;
        state.presence(u, Err("busy".into()));
        state.presence(u, Ok(true));
        state.observe(&receivers);
        assert!(!state.get(u).unwrap().due);
        state.presence(u, Ok(false));
        assert!(!state.get(u).unwrap().ready(true, Instant::now()));
        state.presence(u, Ok(true));
        assert!(state.get(u).unwrap().ready(true, Instant::now()));
        let new = Unit::new(u.pid, b"receiver", 2);
        state.observe(&BTreeMap::from([(u.pid, new)]));
        state.presence(u, Ok(true));
        assert_eq!(state.get(new).unwrap().online, None);
        assert!(state.get(new).unwrap().due);
    }
    #[test]
    fn a_slot_change_never_rearms_device_settings_until_the_next_arrival() {
        let mut checked = 0;
        for &pid in PRODUCTS.keys().filter(|&&pid| Watch::shared(pid)) {
            let first = Unit::new(pid, b"device", 4);
            let devices = BTreeMap::from([(pid, first)]);
            let mut state = State::default();
            state.observe(&devices);
            let w = state.get(first).unwrap();
            assert!(w.due && w.device_due);
            w.due = false;
            w.device_due = false;
            state.observe(&devices);
            state.selected(pid);
            let w = state.get(first).unwrap();
            assert!(w.due && !w.device_due);
            w.due = false;
            state.observe(&devices);
            assert!(!state.get(first).unwrap().due);
            let next = Unit::new(pid, b"device", 5);
            state.observe(&BTreeMap::from([(pid, next)]));
            assert!(state.get(first).is_none());
            let w = state.get(next).unwrap();
            assert!(w.due && w.device_due);
            checked += 1;
        }
        assert!(checked > 50);
    }

    #[test]
    fn routine_inventory_never_reapplies_wired_settings() {
        let unit = Unit::new(0x533, b"headset", 1);
        let devices = BTreeMap::from([(unit.pid, unit)]);
        let mut state = State::default();
        state.observe(&devices);
        state.get(unit).unwrap().due = false;
        state.observe(&devices);
        assert!(!state.get(unit).unwrap().ready(false, Instant::now()));
        state.observe(&BTreeMap::new());
        state.observe(&devices);
        assert!(state.get(unit).unwrap().ready(false, Instant::now()));
    }
}

//! USB and wireless presence are different signals. Consume one restore per
//! arrival, even if the device rejects a write or another controller edits it.
use super::*;
use crate::catalog::{
    PRODUCTS, audio_presence, buttons, polling,
    restore::{self, Edit, Request, Saved},
    scenes::adaptive,
    units::Unit,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Watch {
    unit: Unit,
    online: Option<bool>,
    check_at: Instant,
    checking: bool,
    due: bool,
    device_due: bool,
    error: Option<String>,
    // A real selection, not the name currently being browsed in the editor.
    rate_selection: Option<(String, Option<Slot>)>,
    rate_done: bool,
    rate_switching: bool,
}
impl Watch {
    fn new(unit: Unit) -> Self {
        Self {
            unit,
            online: None,
            check_at: Instant::now(),
            checking: false,
            due: true,
            device_due: Self::shared(unit.pid),
            error: None,
            rate_selection: None,
            rate_done: false,
            rate_switching: false,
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
        if !online {
            self.due = true;
            self.device_due = Self::shared(self.unit.pid);
            self.rate_selection = None;
            self.rate_done = false;
            self.rate_switching = false;
        }
        self.online = Some(online);
        self.error = None;
    }
}

#[derive(Default)]
pub(super) struct State {
    watches: BTreeMap<u16, Watch>,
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
    Polling(Option<polling::Rule>),
    Lighting(Option<adaptive::Options>),
}
pub(super) struct RuleEdit {
    unit: Unit,
    profile: String,
    slot: Option<Slot>,
    action: Action,
    polling_key: Option<String>,
}
impl RuleEdit {
    fn confirmed(&self, reply: &Reply) -> bool {
        match (&self.action, reply) {
            (Action::Polling(expected), Reply::Polling(pid, rules, message))
                if *pid == self.unit.pid && message.is_empty() =>
            {
                let slot = self.slot.as_ref().map_or(0, |s| s.id);
                let active = rules.iter().find(|s| s.slot == slot);
                match expected {
                    Some(rule) => active.is_some_and(|s| s.rule == *rule && s.rate.is_some()),
                    None => active.is_none(),
                }
            }
            (Action::Lighting(rule), Reply::LightingRule(pid, Ok(active))) => {
                *pid == self.unit.pid && *active == rule.is_some()
            }
            _ => false,
        }
    }
    fn save(self, book: &mut restore::Book) {
        let Some(saved) = restore::entry(book, self.unit, self.profile, self.slot) else {
            return;
        };
        match self.action {
            Action::Polling(rule) => {
                saved.polling = rule;
                if let (Some(rule), Some(key)) = (rule, self.polling_key) {
                    // Confirm only the unique polling setting, not any
                    // unrelated control from the product catalog.
                    saved.values.insert(
                        key,
                        restore::Target::Setting(crate::catalog::Value::Polling(rule.desktop)),
                    );
                }
            }
            Action::Lighting(rule) => saved.lighting = rule,
        }
    }
}
impl State {
    pub fn inventory(&mut self, scan: &crate::worker::Inventory) {
        let mut devices = scan.arrivals.clone();
        for (&pid, receiver) in &scan.radios {
            if let Some(&unit) = scan.arrivals.get(receiver) {
                devices.insert(pid, unit.endpoint(pid));
            }
        }
        self.observe(&devices);
    }
    pub fn selected(&mut self, pid: u16) {
        if let Some(watch) = self.watches.get_mut(&pid) {
            watch.due = true;
            watch.error = None;
            watch.rate_selection = None;
            watch.rate_done = false;
            watch.rate_switching = false;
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
    fn saved_settings(&self, unit: Unit) -> Option<&Saved> {
        let device = self.restore_settings().get(&unit.folder())?;
        if device.pid != unit.pid {
            return None;
        }
        device.profiles.get(self.restore_profile_name(unit.pid))
    }
    fn shared_settings(&self, unit: Unit) -> Option<&Saved> {
        self.restore_settings()
            .get(&unit.folder())
            .filter(|d| d.pid == unit.pid)?
            .shared
            .as_ref()
    }
    pub(super) fn rule_edit(&self, job: &Job) -> Option<RuleEdit> {
        let (pid, action) = match job {
            Job::Polling(rule) | Job::ReviseRate(_, rule) => {
                (rule.pid, Action::Polling(Some(*rule)))
            }
            Job::StopRate(pid, _) => (*pid, Action::Polling(None)),
            Job::LightingRule(r) => (
                r.pid,
                Action::Lighting(r.target.as_ref().map(|s| s.options)),
            ),
            _ => return None,
        };
        let unit = self.reconnect.watches.get(&pid)?.unit;
        let mut profile = self.restore_profile_name(pid).to_owned();
        let mut slot = if restore::multi_slot(pid) {
            Some(self.switching.identities.get(&pid)?.clone())
        } else {
            None
        };
        if let Job::LightingRule(r) = job {
            let active = r
                .target
                .as_ref()
                .or_else(|| self.hardware.lighting_rules.get(&pid))?;
            slot = active.slot.clone();
            profile = active.profile.clone();
        }
        if matches!(
            job,
            Job::Polling(_) | Job::ReviseRate(..) | Job::StopRate(..)
        ) && self.polling_preview(pid)
        {
            return None;
        }
        let expected_slot = slot.as_ref().map_or(0, |s| s.id);
        if matches!(job, Job::StopRate(_, id) if *id != expected_slot)
            || matches!(job, Job::ReviseRate(status, _) if status.slot != expected_slot)
        {
            return None;
        }
        let polling_key = if matches!(&action, Action::Polling(Some(_))) {
            let mut keys = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .filter(|c| c.switchable_polling(pid))
                .map(crate::catalog::saved::setting_key);
            let key = keys.next()?;
            if keys.any(|other| other != key) {
                return None;
            }
            Some(key)
        } else {
            None
        };
        Some(RuleEdit {
            unit,
            profile,
            slot,
            action,
            polling_key,
        })
    }
    pub(super) fn restore_button(&self, job: &Job) -> Option<ButtonEdit> {
        let Job::Button(target, Some(edit)) = job else {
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
            Job::Change(c) => std::slice::from_ref(c),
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
    // A click on the already verified rate can confirm a local profile
    // without sending a redundant SET. The same arrival, slot and
    // independent storage reading are mandatory as for an ordinary edit.
    pub(super) fn confirm_unchanged_polling(
        &mut self,
        pid: u16,
        control: crate::catalog::Control,
        hz: u16,
    ) {
        let Some(unit) = self.reconnect.watches.get(&pid).map(|w| w.unit) else {
            return;
        };
        let value = crate::catalog::Value::Polling(hz);
        let Some(edit) = Edit::new(
            unit,
            self.restore_profile_name(pid).into(),
            crate::catalog::Change {
                pid,
                control,
                previous: value,
                next: value,
            },
        )
        .and_then(|e| e.pin(self.switching.identities.get(&pid).cloned())) else {
            return;
        };
        if self.polling_preview(pid)
            || self.active_rate(pid).is_some()
            || !self
                .hardware
                .readings
                .iter()
                .any(|(c, v, _)| *c == control && *v == Ok(value))
            || control
                .saved_polling()
                .is_some_and(|(_, saved)| saved != hz)
        {
            return;
        }
        // The local write must have succeeded before granting a receipt.
        let key = crate::catalog::saved::setting_key(control);
        if self
            .library
            .products
            .get(&PRODUCTS[&pid].model)
            .and_then(|set| set.settings.get(&set.selected))
            .and_then(|fields| fields.get(&pid))
            .and_then(|fields| fields.get(&key))
            != Some(&value)
        {
            return;
        }
        self.save_restore_settings(|book| edit.confirm(&vec![(control, Ok(value))], book));
    }

    pub(super) fn confirm_restore_edits(&mut self, reply: &Reply) {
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
        if let Some(rule) = self.reconnect.rule.take()
            && rule.confirmed(reply)
            && self.reconnect.get(rule.unit).is_some()
        {
            let pid = rule.unit.pid;
            let current = self.restore_profile_name(pid) == rule.profile
                && rule
                    .slot
                    .as_ref()
                    .is_none_or(|slot| self.switching.identities.get(&pid) == Some(slot))
                && !self.polling_preview(pid);
            match &rule.action {
                Action::Polling(Some(rate)) if current => {
                    // Persist both targets as one confirmed profile edit.
                    // A temporary fullscreen override is never a saved rate.
                    let mut next = self.library.clone();
                    let set = next.products.entry(PRODUCTS[&pid].model).or_default();
                    let fields = set
                        .settings
                        .entry(rule.profile.clone())
                        .or_default()
                        .entry(pid)
                        .or_default();
                    if let Some(key) = &rule.polling_key {
                        fields.insert(key.clone(), crate::catalog::Value::Polling(rate.desktop));
                    }
                    set.preferences
                        .entry(rule.profile.clone())
                        .or_default()
                        .insert(
                            polling::preference(pid),
                            crate::product::Preference::Number(i32::from(rate.fullscreen)),
                        );
                    if next == self.library || self.update_library(next) {
                        self.save_restore_settings(|book| rule.save(book));
                    }
                }
                Action::Polling(None) if current => {
                    self.save_restore_settings(|book| rule.save(book));
                }
                Action::Lighting(_) => self.save_restore_settings(|book| rule.save(book)),
                _ => {}
            }
        }
        let edits = std::mem::take(&mut self.reconnect.edits);
        let Some(first) = edits.first() else { return };
        let unit = first.unit;
        if first.profile != self.restore_profile_name(unit.pid) {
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
        }
    }
    pub(super) fn follow_restore_settings(&mut self, model: u16, old: &str, new: Option<&str>) {
        if self.restore_settings().is_empty() {
            return;
        }
        self.save_restore_settings(|book| {
            book.retain(|_, d| {
                if PRODUCTS.get(&d.pid).is_some_and(|p| p.model == model)
                    && let Some(s) = d.profiles.remove(old)
                    && let Some(name) = new
                {
                    d.profiles.insert(name.into(), s);
                }
                !d.profiles.is_empty() || d.shared.is_some()
            })
        });
    }
    pub(super) fn polling_profile_pending(&self, pid: u16) -> bool {
        self.reconnect
            .watches
            .get(&pid)
            .is_some_and(|w| w.rate_selection.is_some() || w.rate_switching)
    }

    pub(super) fn polling_profile_selected(&mut self, pid: u16) {
        self.cancel_rate_edit(pid);
        self.reconnect.selected(pid);
        if !PRODUCTS.get(&pid).is_some_and(|p| p.switching())
            || self.game_owns_profile(pid)
            || self.polling_preview(pid)
        {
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
            w.rate_selection = Some((profile, slot));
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
            || self.writes.in_progress()
            || self.product.memory_busy()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return;
        }
        let now = Instant::now();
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
                continue;
            }
            // Only the explicitly selected profile may take over a running
            // rule, and only once for this exact connection and slot.
            if let Some((name, slot)) = w.rate_selection.clone() {
                let current = name == self.restore_profile_name(pid)
                    && !self.polling_preview(pid)
                    && !self.game_owns_profile(pid)
                    && slot.as_ref().is_none_or(|key| {
                        self.switching.identities.get(&pid) == Some(key)
                            && self.active_catalog_slot(pid) == Some(key.id)
                    });
                let request = current
                    .then(|| {
                        Request::polling_activation(
                            unit,
                            slot,
                            self.saved_settings(unit),
                            self.library.products.get(&PRODUCTS[&pid].model),
                        )
                    })
                    .flatten();
                let w = self.reconnect.get(unit).unwrap();
                w.rate_selection = None;
                if let Some(request) = request {
                    w.rate_done = true;
                    w.rate_switching = true;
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
                    self.send(Job::RestoreSettings(Box::new(request)));
                    if self.pending.is_none() {
                        if let Some(w) = self.reconnect.get(unit) {
                            w.rate_switching = false;
                        }
                    }
                    return;
                }
            }
            let rate_done = self
                .reconnect
                .watches
                .get(&pid)
                .is_some_and(|w| w.rate_done);
            let request = self.saved_settings(unit).and_then(|s| {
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
                .filter(|_| {
                    !(self.game_owns_profile(pid)
                        || self.product.opened(pid) && self.product.edit_locally
                        || restore::multi_slot(pid) && self.live_catalog_profile(pid)
                        || self.active_catalog_slot(pid).is_some()
                            && self.catalog_inactive(pid, false))
                });
            let shared = self
                .shared_settings(unit)
                .and_then(|s| Request::from_device(unit, s));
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
                if self.worker.submit(Job::HeadsetPresence(unit)).is_err() {
                    self.worker_stopped();
                    return;
                }
                w.checking = true;
                continue;
            }
            if probe && w.online != Some(true) {
                continue;
            }
            // A profile switch may rearm its own settings but never a
            // device-wide sensor or screen setting. Consume before sending.
            if std::mem::take(&mut w.device_due)
                && let Some(shared) = shared
            {
                self.send(Job::RestoreSettings(Box::new(shared)));
                return;
            }
            if std::mem::take(&mut w.due)
                && let Some(request) = request
            {
                self.send(Job::RestoreSettings(Box::new(request)));
                return;
            }
        }
    }

    pub(super) fn settings_restored(&mut self, unit: Unit, result: Result<usize, String>) {
        let Some(w) = self.reconnect.get(unit) else {
            return;
        };
        w.rate_switching = false;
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
            ui.colored_label(Color32::LIGHT_RED, e);
        }
        let mut shown = false;
        for (shared, label) in [
            (true, "Restore device settings on reconnect"),
            (false, "Restore profile settings on reconnect"),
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
                .map(|(c, _)| c.label().to_owned())
                .collect::<Vec<_>>();
            if !shared {
                for key in saved.values.keys() {
                    if let Some(n) = key.strip_prefix("zone-") {
                        fields.push(format!("Zone {n} brightness"));
                    } else if let Some(n) = key.strip_prefix("effect-") {
                        fields.push(format!("Zone {n} effect"));
                    }
                }
            }
            if saved.polling.is_some() {
                fields.push("Smart Polling".into());
            }
            if !saved.buttons.is_empty() {
                fields.push("Button assignments".into());
            }
            if saved.lighting.is_some() {
                fields.push("Lighting rules".into());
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
                "Confirmed settings can be restored when this device reconnects.",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

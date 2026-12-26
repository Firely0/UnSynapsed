//! Trailing, per-profile rate edits. Nothing is sent until a click burst has
//! settled; stale connection/slot authorizations are discarded, not rebased.
use super::*;
use crate::catalog::{
    Change, Control, PRODUCTS, Value,
    polling::{Rule, Status},
};
use crate::product::{Preference, Profiles};
use std::time::Instant;

pub(super) const DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pid: u16,
    profile: String,
    slot: Option<u8>,
    identity: Option<Slot>,
    unit: Option<crate::catalog::units::Unit>,
    radio: Option<u16>,
    limit: u16,
}

impl Target {
    fn verified_unit(&self) -> bool {
        self.unit.is_some_and(|unit| {
            !unit.bluetooth
                && unit.pid == self.radio.unwrap_or(self.pid)
                && self
                    .radio
                    .is_none_or(|master| crate::pairing::supports(master, self.pid))
        })
    }

    fn verified_slot(&self) -> bool {
        !crate::catalog::restore::multi_slot(self.pid)
            || self
                .identity
                .as_ref()
                .is_some_and(|key| Some(key.id) == self.slot)
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Manual { old: u16, next: u16 },
    Active { expected: Status, next: Rule },
}

#[derive(Clone)]
struct Draft {
    target: Target,
    control: Control,
    edit: Edit,
    due: Instant,
}

#[derive(Default)]
pub(super) struct Queue {
    waiting: Option<Draft>,
    sent: Option<Draft>,
    review: Option<(Target, Rule, bool)>,
}

impl App {
    // A pending click must drain before exit or changing workspaces, like
    // the dedicated editor queue. Do not use this inside the flush itself.
    pub(super) fn edits_pending(&self) -> bool {
        self.writes.in_progress() || self.polling_edits.waiting.is_some()
    }

    pub(super) fn review_rate(&mut self, rule: Rule) {
        let Some(target) = self.live_polling_target(rule.pid) else {
            return;
        };
        if !target.verified_slot() {
            self.info("Read the active profile before starting Smart Polling.");
            return;
        }
        let job = Job::Polling(rule, target.identity.clone());
        let remember = self.rule_edit(&job).is_some();
        self.polling_edits.review = Some((target, rule, remember));
        self.confirmation = Some(job);
    }
    pub(super) fn take_rate_review(&mut self, job: &Job) -> bool {
        let Some((target, rule, remember)) = self.polling_edits.review.take() else {
            return false;
        };
        let pid = rule.pid;
        matches!(job, Job::Polling(r, slot) if *r == rule && *slot == target.identity)
            && self.rule_edit(job).is_some() == remember
            && !self.closing
            && !self.stopped
            && !self.polling_preview(pid)
            && !self.polling_profile_pending(pid)
            && self.hardware.connected.contains(&pid)
            && self.hardware.selected == Some(pid)
            && !self.hardware.pending_read(pid)
            && self.active_rate(pid).is_none()
            && self.polling_target(pid) == target
    }

    pub(super) fn polling_preview(&self, pid: u16) -> bool {
        self.catalog_preview(pid) && !self.live_catalog_profile(pid)
    }

    fn polling_target(&self, pid: u16) -> Target {
        let model = PRODUCTS[&pid].model;
        // Inspecting onboard memory can report slot one even on devices
        // whose normal control session has no bank selector.
        let banked = crate::catalog::restore::multi_slot(pid);
        Target {
            pid,
            profile: self
                .library
                .products
                .get(&model)
                .map(|p| p.selected.clone())
                .unwrap_or_else(|| Profiles::default().selected),
            slot: self.active_catalog_slot(pid).filter(|_| banked),
            identity: self
                .switching
                .identities
                .get(&pid)
                .filter(|_| banked)
                .cloned(),
            // Only the USB arrival submitted to the worker counts. A
            // selected workspace can survive a disconnect or a failed read.
            unit: self.hardware.arrival(pid),
            radio: self.hardware.radios.get(&pid).copied(),
            limit: self.hardware.rate_limit(pid),
        }
    }

    fn live_polling_target(&mut self, pid: u16) -> Option<Target> {
        let target = self.polling_target(pid);
        if target.verified_unit() {
            return Some(target);
        }
        self.cancel_rate_edit(pid);
        self.hardware.message = "The device reconnected. Read the settings again.".into();
        None
    }

    pub(super) fn active_rate(&self, pid: u16) -> Option<Status> {
        let slot = self.active_catalog_slot(pid);
        let rows = self.hardware.polling.get(&pid)?;
        rows.iter()
            .find(|s| Some(s.slot) == slot || s.slot == 0)
            .or_else(|| {
                slot.is_none()
                    .then(|| rows.iter().find(|s| s.rate.is_some()))
                    .flatten()
            })
            .copied()
    }

    pub(super) fn shown_rule(&self, status: Status) -> Rule {
        self.polling_edits
            .waiting
            .as_ref()
            .or(self.polling_edits.sent.as_ref())
            .filter(|d| d.target == self.polling_target(status.rule.pid))
            .and_then(|d| match d.edit {
                Edit::Active { expected, next }
                    if expected.rule == status.rule && expected.slot == status.slot =>
                {
                    Some(next)
                }
                _ => None,
            })
            .unwrap_or(status.rule)
    }

    pub(super) fn shown_manual_rate(&self, pid: u16, c: Control, fallback: u16) -> u16 {
        self.polling_edits
            .waiting
            .as_ref()
            .or(self.polling_edits.sent.as_ref())
            .filter(|d| d.target == self.polling_target(pid) && d.control == c)
            .and_then(|d| match d.edit {
                Edit::Manual { next, .. } => Some(next),
                _ => None,
            })
            .unwrap_or(fallback)
    }

    pub(super) fn rate_queued(&self, pid: u16) -> bool {
        self.polling_edits
            .waiting
            .as_ref()
            .is_some_and(|d| d.target.pid == pid)
    }

    pub(super) fn queue_manual_rate(&mut self, pid: u16, c: Control, old: u16, next: u16) {
        let Some(target) = self.live_polling_target(pid) else {
            return;
        };
        self.polling_edits.waiting = Some(Draft {
            target,
            control: c,
            edit: Edit::Manual { old, next },
            due: Instant::now() + DELAY,
        });
    }

    pub(super) fn queue_active_rate(
        &mut self,
        c: Control,
        expected: Status,
        next: Rule,
        desktop_click: bool,
    ) {
        // Re-selecting the desktop button can explicitly fix a different
        // stored rate. Cancelling a full-screen edit must never do that.
        if next == expected.rule && !desktop_click {
            self.polling_edits.waiting = None;
            return;
        }
        let Some(target) = self.live_polling_target(expected.rule.pid) else {
            return;
        };
        self.polling_edits.waiting = Some(Draft {
            target,
            control: c,
            edit: Edit::Active { expected, next },
            due: Instant::now() + DELAY,
        });
    }

    pub(super) fn cancel_rate_edit(&mut self, pid: u16) {
        if self
            .polling_edits
            .review
            .as_ref()
            .is_some_and(|(t, _, _)| t.pid == pid)
        {
            self.polling_edits.review = None;
        }
        if self.rate_queued(pid) {
            self.polling_edits.waiting = None;
        }
        if self
            .polling_edits
            .sent
            .as_ref()
            .is_some_and(|d| d.target.pid == pid)
        {
            self.polling_edits.sent = None;
        }
    }

    fn rate_target_current(&self, d: &Draft) -> bool {
        let pid = d.target.pid;
        !self.stopped
            && !self.closing
            && self.hardware.selected == Some(pid)
            && self.hardware.connected.contains(&pid)
            && !self.polling_preview(pid)
            && !self.polling_profile_pending(pid)
            && self.polling_target(pid) == d.target
    }

    pub(super) fn flush_polling_edits(&mut self, ctx: &Context) {
        let Some(d) = self.polling_edits.waiting.as_ref() else {
            return;
        };
        if !self.rate_target_current(d) {
            self.polling_edits.waiting = None;
            return;
        }
        let delay = d.due.saturating_duration_since(Instant::now());
        if !self.exit_after_io && !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        if self.pending.is_some() || self.writes.in_progress() {
            ctx.request_repaint_after(DELAY);
            return;
        }
        if self.confirmation.is_some()
            || self.hardware.pending_read(d.target.pid)
            || self.switching_busy()
            || self.pair.busy()
        {
            // A new read, switch or confirmation cannot run during shutdown.
            // Its old reading cannot authorize a write either.
            if self.exit_after_io {
                self.polling_edits.waiting = None;
            } else {
                ctx.request_repaint_after(DELAY);
            }
            return;
        }
        let d = self.polling_edits.waiting.take().unwrap();
        let pid = d.target.pid;
        let valid = |hz| hz <= d.target.limit && d.control.rates_for(pid).contains(&hz);
        let job = match d.edit {
            Edit::Manual { old, next }
                if valid(next)
                    && (old != next
                        || d.control
                            .saved_polling()
                            .is_some_and(|(_, saved)| saved != next))
                    && self.active_rate(pid).is_none()
                    && self
                        .hardware
                        .readings
                        .iter()
                        .any(|(c, v, _)| *c == d.control && *v == Ok(Value::Polling(old))) =>
            {
                if !d.target.verified_slot() {
                    self.hardware.message =
                        "Read the active profile before changing the polling rate.".into();
                    return;
                }
                Job::ManualRate(
                    Change {
                        pid,
                        control: d.control,
                        previous: Value::Polling(old),
                        next: Value::Polling(next),
                    },
                    d.target.identity.clone(),
                )
            }
            Edit::Active { expected, next }
                if valid(next.desktop)
                    && valid(next.fullscreen)
                    && (next != expected.rule
                        || d.control
                            .saved_polling()
                            .is_some_and(|(_, saved)| saved != next.desktop))
                    && self.editing_rate_owner(expected)
                    && (expected.slot == 0 || Some(expected.slot) == d.target.slot)
                    && self.active_rate(pid).is_some_and(|s| {
                        s.rule == expected.rule && s.slot == expected.slot && s.rate.is_some()
                    }) =>
            {
                Job::ReviseRate(expected, next)
            }
            Edit::Manual { old, next } if old == next => {
                // Clicking the verified live value can intentionally replace
                // an unavailable saved preference without any hardware write.
                if valid(next)
                    && self.active_rate(pid).is_none()
                    && self
                        .hardware
                        .readings
                        .iter()
                        .any(|(c, v, _)| *c == d.control && *v == Ok(Value::Polling(old)))
                {
                    self.save_rate_draft(&d);
                }
                return;
            }
            Edit::Active { expected, next } if next == expected.rule => return,
            _ => {
                self.hardware.message = "Polling query changed. Read controls again".into();
                return;
            }
        };
        self.send(job);
        if self.pending.is_some() {
            self.polling_edits.sent = Some(d);
        }
    }

    fn save_rate_draft(&mut self, d: &Draft) {
        if !self.rate_target_current(d) {
            return;
        }
        let pid = d.target.pid;
        let mut next = self.library.clone();
        let set = next.products.entry(PRODUCTS[&pid].model).or_default();
        let name = d.target.profile.clone();
        let (desktop, fullscreen) = match d.edit {
            Edit::Manual { next, .. } => (Some(next), None),
            Edit::Active { expected, next } => (
                (expected.rule.desktop != next.desktop || expected.rule == next)
                    .then_some(next.desktop),
                (expected.rule.fullscreen != next.fullscreen).then_some(next.fullscreen),
            ),
        };
        if let Some(hz) = desktop {
            set.settings
                .entry(name.clone())
                .or_default()
                .entry(pid)
                .or_default()
                .insert(
                    crate::catalog::saved::setting_key(d.control),
                    Value::Polling(hz),
                );
        }
        if let Some(hz) = fullscreen {
            set.preferences.entry(name).or_default().insert(
                crate::catalog::polling::preference(pid),
                Preference::Number(i32::from(hz)),
            );
        }
        if next != self.library && !self.update_library(next) {
            self.hardware.message =
                "Polling changed on the device, but the local profile could not be saved.".into();
        }
    }

    pub(super) fn finish_rate_edit(&mut self, completed: bool, reply: &Reply) {
        if !completed {
            return;
        }
        let Some(d) = self.polling_edits.sent.take() else {
            return;
        };
        let pid = d.target.pid;
        let success = match (d.edit, reply) {
            (Edit::Manual { next, .. }, Reply::Controls(id, Ok(rows))) if *id == pid => {
                rows.iter().any(|(c, v)| {
                    *c == d.control.confirmed_desktop(next) && *v == Ok(Value::Polling(next))
                })
            }
            (Edit::Active { expected, next }, Reply::Polling(id, rules, message)) if *id == pid => {
                message.is_empty()
                    && rules
                        .iter()
                        .any(|s| s.slot == expected.slot && s.rule == next && s.rate.is_some())
            }
            _ => false,
        };
        if success && self.rate_target_current(&d) {
            if let Edit::Active { expected, next } = d.edit
                && (expected.rule.desktop != next.desktop || expected.rule == next)
            {
                for (control, _, _) in &mut self.hardware.readings {
                    if *control == d.control {
                        *control = control.confirmed_desktop(next.desktop);
                    }
                }
            }
            self.save_rate_draft(&d);
        }
    }

    // A live override is not a saved choice. Keep the displayed device reading
    // and the authorized edit buffer current, but save only explicit edits.
    pub(super) fn update_polling_rows(&mut self, pid: u16, rules: &[Status], message: &str) {
        if self.hardware.selected != Some(pid) {
            return;
        }
        let old = self.active_rate(pid);
        let slot = self.active_catalog_slot(pid);
        let current = rules
            .iter()
            .find(|s| Some(s.slot) == slot || s.slot == 0)
            .or_else(|| {
                slot.is_none()
                    .then(|| rules.iter().find(|s| s.rate.is_some()))
                    .flatten()
            })
            .copied();
        let rate = if message.is_empty() {
            current
                .and_then(|s| s.rate.map(|hz| (s.rule, hz)))
                .or_else(|| {
                    current
                        .is_none()
                        .then(|| {
                            old.filter(|s| s.rate.is_some())
                                .map(|s| (s.rule, s.rule.desktop))
                        })
                        .flatten()
                })
        } else {
            None
        };
        for (c, reading, edit) in &mut self.hardware.readings {
            if !c.polling_control() {
                continue;
            }
            if let Some((rule, hz)) = rate {
                if !matches!(reading, Ok(Value::Polling(_))) {
                    continue;
                }
                let value = Value::Polling(c.editor_rate(rule, hz));
                *reading = Ok(value);
                *edit = Some(value);
            } else if !message.is_empty() && old.is_some() {
                *reading = Err("Read the device to verify its current polling rate.".into());
                *edit = None;
            }
        }
        if !message.is_empty() && old.is_some() {
            self.hardware.queue_read(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::units::Unit;

    fn attach(app: &mut App, pid: u16) {
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"device", 1));
    }

    #[test]
    fn inspecting_single_slot_memory_cannot_change_the_polling_selector() {
        let mut app = App::workspace(&Context::default());
        let mut checked = 0;
        for p in PRODUCTS.values().filter(|p| {
            p.switching()
                && crate::catalog::onboard::spec(p.pid).is_some_and(|spec| spec.slots == 1)
                && !crate::catalog::restore::multi_slot(p.pid)
        }) {
            let pid = p.pid;
            let Some(c) = p
                .controls
                .iter()
                .copied()
                .find(|c| c.switchable_polling(pid))
            else {
                continue;
            };
            let [desktop, fullscreen, ..] = *c.rates_for(pid) else {
                continue;
            };
            attach(&mut app, pid);
            let before = app.polling_target(pid);
            app.switching.observed.insert(pid, 1);
            app.switching
                .identities
                .insert(pid, Slot::named(1, "Default"));
            assert_eq!(before, app.polling_target(pid));
            app.review_rate(Rule {
                pid,
                desktop,
                fullscreen,
            });
            assert!(
                matches!(app.confirmation.take(), Some(Job::Polling(_, None))),
                "{pid:04X}"
            );
            checked += 1;
        }
        assert!(checked >= 3);
    }

    #[test]
    fn polling_confirmation_cannot_follow_reconnect_rename_slot_or_new_startup_permission() {
        let pid = 0x2b4;
        let mut app = App::workspace(&Context::default());
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let unit = Unit::new(pid, b"keyboard", 1);
        app.hardware.arrivals.insert(pid, unit);
        app.switching.observed.insert(pid, 2);
        let key = Slot {
            id: 2,
            label: "Desk".into(),
            identity: Some([1; 16]),
        };
        app.switching.identities.insert(pid, key.clone());
        let review = |a: &mut App| {
            a.review_rate(rule);
            a.confirmation.take().unwrap()
        };
        let job = review(&mut app);
        assert!(app.take_rate_review(&job));
        assert!(!app.take_rate_review(&job));
        let job = review(&mut app);
        app.reconnect
            .observe(&std::collections::BTreeMap::from([(pid, unit)]));
        assert!(!app.take_rate_review(&job));
        let job = review(&mut app);
        app.switching.identities.get_mut(&pid).unwrap().identity = Some([2; 16]);
        assert!(!app.take_rate_review(&job));
        let job = review(&mut app);
        app.library
            .products
            .entry(PRODUCTS[&pid].model)
            .or_default()
            .selected = "Other".into();
        assert!(!app.take_rate_review(&job));
        let job = review(&mut app);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"keyboard", 2));
        assert!(!app.take_rate_review(&job));
        app.switching.identities.remove(&pid);
        app.review_rate(rule);
        assert!(app.confirmation.is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn pending_manual_and_active_edits_block_exit_and_workspace_switch_until_drained() {
        for active in [false, true] {
            let ctx = Context::default();
            let pid = 0x6e;
            let mut app = App::workspace(&ctx);
            attach(&mut app, pid);
            let c = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| c.switchable_polling(pid))
                .unwrap();
            let rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 500,
            };
            if active {
                let status = Status {
                    slot: 0,
                    rule,
                    rate: Some(1000),
                    live_selector: true,
                };
                app.hardware.polling.insert(pid, vec![status]);
                app.queue_active_rate(
                    c,
                    status,
                    Rule {
                        desktop: 500,
                        ..rule
                    },
                    true,
                );
            } else {
                app.queue_manual_rate(pid, c, 1000, 500);
            }
            assert!(app.edits_pending());
            app.change_device(units::Destination::Primary(None));
            assert!(!app.devices.returning_home());
            app.desk.message = None;
            app.close_window(&ctx);
            assert!(app.close_after_edits && !app.closing);
            app.request_exit(&ctx);
            assert!(app.exit_after_io && !app.closing);
            // The device vanishes before the deadline. No write should escape.
            app.hardware.connected.clear();
            let _ = ctx.run_logic(&RawInput::default(), |ctx| app.tick(ctx));
            assert!(app.closing && !app.edits_pending() && app.pending.is_none());
        }
    }

    #[test]
    fn tray_exit_drains_a_recent_click_without_starting_background_work() {
        for refresh in [false, true] {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.tray = Some(crate::tray::Tray::mock(&ctx, true, true));
            let pid = 0x02b4;
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| c.polling_control())
                .unwrap();
            attach(&mut app, pid);
            app.hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
            app.switching.observed.insert(pid, 2);
            app.queue_manual_rate(pid, control, 1000, 500);
            if refresh {
                app.hardware.queue_read(pid);
                assert!(app.hardware.pending_read(pid));
            }
            // Exit must run the same identity check as a normal edit, unless a
            // queued refresh has already invalidated the reading. Neither writes.
            let _ = ctx.run_logic(&RawInput::default(), |ctx| app.tick(ctx));
            assert!(app.closing && !app.edits_pending() && app.pending.is_none());
            assert_eq!(
                app.hardware.message.contains("Read the active profile"),
                !refresh
            );
        }
    }

    #[test]
    fn rapid_clicks_keep_one_draft_and_merge_both_active_targets() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x2b4;
        let c = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| c.switchable_polling(pid))
            .unwrap();
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let status = Status {
            rule,
            slot: 2,
            rate: Some(1000),
            live_selector: true,
        };
        attach(&mut app, pid);
        app.switching.observed.insert(pid, 2);
        app.hardware.polling.insert(pid, vec![status]);
        app.queue_active_rate(
            c,
            status,
            Rule {
                desktop: 500,
                ..rule
            },
            true,
        );
        let first_due = app.polling_edits.waiting.as_ref().unwrap().due;
        let first = app.shown_rule(status);
        assert_eq!(first.desktop, 500);
        app.queue_active_rate(
            c,
            status,
            Rule {
                fullscreen: 2000,
                ..first
            },
            false,
        );
        let final_rule = app.shown_rule(status);
        assert_eq!((final_rule.desktop, final_rule.fullscreen), (500, 2000));
        let waiting = app.polling_edits.waiting.as_ref().unwrap();
        assert!(waiting.due >= first_due);
        assert!(waiting.due.saturating_duration_since(Instant::now()) <= DELAY);
        assert!(app.pending.is_none());
        // Slot change cancels the queued command before any HID request.
        app.switching.observed.insert(pid, 1);
        app.flush_polling_edits(&ctx);
        assert!(app.polling_edits.waiting.is_none());
        assert!(app.pending.is_none());
    }

    #[test]
    fn manual_rate_requires_the_identity_of_the_selected_bank() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x02b4;
        let control = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| c.polling_control())
            .unwrap();
        attach(&mut app, pid);
        app.hardware
            .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
        app.switching.observed.insert(pid, 2);
        for key in [None, Some(Slot::named(1, "Elsewhere"))] {
            if let Some(key) = key {
                app.switching.identities.insert(pid, key);
            }
            app.queue_manual_rate(pid, control, 1000, 500);
            app.polling_edits.waiting.as_mut().unwrap().due = Instant::now();
            app.flush_polling_edits(&ctx);
            assert!(!app.rate_queued(pid) && app.pending.is_none());
            assert!(app.hardware.message.contains("Read the active profile"));
        }
    }

    #[test]
    fn a_selected_workspace_cannot_supply_a_missing_or_invalid_polling_arrival() {
        let pid = 0x6e;
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let c = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| c.switchable_polling(pid))
            .unwrap();
        let unit = Unit::new(pid, b"mouse", 1);
        crate::catalog::units::Scope::Device(unit).run(|| {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.hardware.select(pid);
            app.hardware.connected.push(pid);
            let status = Status {
                slot: 0,
                rule,
                rate: Some(1000),
                live_selector: true,
            };
            for arrival in [
                None,
                Some(Unit::paired(pid, b"paired")),
                Some(Unit::new(0x99, b"other", 1)),
            ] {
                app.hardware.arrivals = arrival.into_iter().map(|u| (pid, u)).collect();
                app.review_rate(rule);
                assert!(app.confirmation.is_none() && app.polling_edits.review.is_none());
                app.queue_manual_rate(pid, c, 1000, 500);
                assert!(!app.rate_queued(pid));
                app.queue_active_rate(
                    c,
                    status,
                    Rule {
                        desktop: 500,
                        ..rule
                    },
                    true,
                );
                assert!(!app.rate_queued(pid));
            }
            app.hardware.arrivals.insert(pid, unit);
            app.review_rate(rule);
            let review = app.confirmation.take().unwrap();
            app.queue_manual_rate(pid, c, 1000, 500);
            assert!(app.rate_queued(pid));
            app.hardware.arrivals.clear();
            assert!(!app.take_rate_review(&review));
            app.flush_polling_edits(&ctx);
            assert!(!app.rate_queued(pid) && app.pending.is_none());
        });
    }

    #[test]
    fn replugged_receiver_invalidates_a_queued_mouse_edit() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0xb7;
        let radio = crate::pairing::HYPERPOLLING;
        let c =
            crate::catalog::polling::paired_mouse(pid, radio, false, Some([2, 0, 2, 0])).unwrap();
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.hardware.radios.insert(pid, radio);
        app.hardware
            .arrivals
            .insert(radio, Unit::new(radio, b"receiver", 1));
        app.queue_manual_rate(pid, c, 1000, 4000);
        assert!(app.rate_queued(pid));
        let target = app.polling_target(pid);
        assert_eq!(target.unit, app.hardware.arrivals.get(&radio).copied());
        app.hardware
            .arrivals
            .insert(radio, Unit::new(radio, b"receiver", 2));
        assert_ne!(target, app.polling_target(pid));
        app.flush_polling_edits(&ctx);
        assert!(app.pending.is_none() && !app.rate_queued(pid));
    }

    #[test]
    fn verified_polling_status_updates_device_reading_without_saving_override() {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let pid = 0x2b4;
        let c = PRODUCTS[&pid]
            .controls
            .iter()
            .copied()
            .find(|c| c.switchable_polling(pid))
            .unwrap();
        let rule = Rule {
            pid,
            desktop: 1000,
            fullscreen: 4000,
        };
        let status = Status {
            rule,
            slot: 2,
            rate: Some(1000),
            live_selector: true,
        };
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.switching.observed.insert(pid, 2);
        app.hardware.polling.insert(pid, vec![status]);
        app.hardware
            .received(pid, Ok(vec![(c, Ok(Value::Polling(1000)))]));
        let original = app.library.clone();
        app.update_polling_rows(
            pid,
            &[Status {
                rate: Some(4000),
                ..status
            }],
            "",
        );
        // This keyboard editor authorizes its stored selector. The live
        // override is reported separately by Status.
        assert_eq!(app.hardware.readings[0].1, Ok(Value::Polling(1000)));
        assert_eq!(app.library, original);
        app.update_polling_rows(pid, &[], "");
        assert_eq!(app.hardware.readings[0].1, Ok(Value::Polling(1000)));
        assert_eq!(app.library, original);
    }
}

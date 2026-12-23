//! Trailing, per-profile rate edits. Nothing is sent until a click burst has
//! settled; stale connection/slot authorizations are discarded, not rebased.
use super::*;
use crate::catalog::{
    Change, Control, PRODUCTS, Value,
    polling::{Rule, Status},
};
use crate::product::{Preference, Profiles};
use std::time::Instant;

const DELAY: Duration = Duration::from_millis(300);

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
}

impl App {
    // Local playback may have been explicitly activated on a verified
    // hardware slot. Polling can follow it without enabling unrelated
    // stored-profile writes. Explicit editor previews never qualify.
    pub(super) fn polling_preview(&self, pid: u16) -> bool {
        self.catalog_preview(pid) && !self.live_catalog_profile(pid)
    }

    fn polling_target(&self, pid: u16) -> Target {
        let model = PRODUCTS[&pid].model;
        Target {
            pid,
            profile: self
                .library
                .products
                .get(&model)
                .map(|p| p.selected.clone())
                .unwrap_or_else(|| Profiles::default().selected),
            slot: self.active_catalog_slot(pid),
            identity: self.switching.identities.get(&pid).cloned(),
            unit: self
                .hardware
                .arrivals
                .get(&pid)
                .copied()
                .or_else(crate::catalog::units::selected),
            radio: self.hardware.radios.get(&pid).copied(),
            limit: self.hardware.rate_limit(pid),
        }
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
        let target = self.polling_target(pid);
        self.polling_edits.waiting = Some(Draft {
            target,
            control: c,
            edit: Edit::Manual { old, next },
            due: Instant::now() + DELAY,
        });
    }

    pub(super) fn queue_active_rate(&mut self, c: Control, expected: Status, next: Rule) {
        let target = self.polling_target(expected.rule.pid);
        self.polling_edits.waiting = Some(Draft {
            target,
            control: c,
            edit: Edit::Active { expected, next },
            due: Instant::now() + DELAY,
        });
    }

    pub(super) fn cancel_rate_edit(&mut self, pid: u16) {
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
        if !delay.is_zero() {
            ctx.request_repaint_after(delay);
            return;
        }
        if self.pending.is_some()
            || self.confirmation.is_some()
            || self.hardware.pending_read(d.target.pid)
            || self.switching_busy()
            || self.pair.busy()
            || self.writes.in_progress()
        {
            ctx.request_repaint_after(DELAY);
            return;
        }
        let d = self.polling_edits.waiting.take().unwrap();
        let pid = d.target.pid;
        let valid = |hz| hz <= d.target.limit && d.control.rates_for(pid).contains(&hz);
        let job = match d.edit {
            Edit::Manual { old, next }
                if valid(next)
                    && (old != next
                        || d.control.saved_polling().is_some_and(|(_, hz)| hz != next))
                    && self.active_rate(pid).is_none()
                    && self
                        .hardware
                        .readings
                        .iter()
                        .any(|(c, v, _)| *c == d.control && *v == Ok(Value::Polling(old))) =>
            {
                Job::Change(Change {
                    pid,
                    control: d.control,
                    previous: Value::Polling(old),
                    next: Value::Polling(next),
                })
            }
            Edit::Active { expected, next }
                if valid(next.desktop)
                    && valid(next.fullscreen)
                    && next != expected.rule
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
                    self.confirm_unchanged_polling(pid, d.control, next);
                }
                return;
            }
            Edit::Active { expected, next } if next == expected.rule => return,
            _ => {
                self.hardware.message =
                    "Polling settings changed. Read the device before trying again.".into();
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
                (expected.rule.desktop != next.desktop).then_some(next.desktop),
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
            (Edit::Manual { next, .. }, Reply::Controls(id, Ok(rows))) if *id == pid => rows
                .iter()
                .any(|(c, v)| c.polling_control() && *v == Ok(Value::Polling(next))),
            (Edit::Active { expected, next }, Reply::Polling(id, rules, message)) if *id == pid => {
                message.is_empty()
                    && rules
                        .iter()
                        .any(|s| s.slot == expected.slot && s.rule == next && s.rate.is_some())
            }
            _ => false,
        };
        if success {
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
                        .then(|| old.map(|s| (s.rule, s.rule.desktop)))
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
        };
        app.hardware.select(pid);
        app.hardware.connected.push(pid);
        app.switching.observed.insert(pid, 2);
        app.hardware.polling.insert(pid, vec![status]);
        app.queue_active_rate(
            c,
            status,
            Rule {
                desktop: 500,
                ..rule
            },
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
        assert_eq!(app.hardware.readings[0].1, Ok(Value::Polling(4000)));
        assert_eq!(app.library, original);
        app.update_polling_rows(pid, &[], "");
        assert_eq!(app.hardware.readings[0].1, Ok(Value::Polling(1000)));
        assert_eq!(app.library, original);
    }
}

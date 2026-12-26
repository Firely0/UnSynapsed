//! A live mouse binding may not have been written to onboard storage.
//! Do not restore a global trigger from a local preference alone.
use super::*;
use crate::catalog::units::Unit;

#[derive(Default)]
pub(in crate::ui::shortcuts) struct WheelReadings {
    checked: BTreeMap<Chord, (Link, Unit)>,
    pending: Option<(Link, Unit, bool)>,
}
impl WheelReadings {
    pub(in crate::ui::shortcuts) fn verified(&self, link: &Link, unit: Unit) -> bool {
        self.checked
            .get(&link.chord)
            .is_some_and(|(l, u)| l == link && *u == unit)
    }
    pub(in crate::ui::shortcuts) fn cancel_pending(&mut self) {
        self.pending = None;
    }
    pub(in crate::ui::shortcuts) fn retain_links(&mut self, next: &[Link]) {
        self.retain(|l, _| next.contains(l));
    }
    fn retain(&mut self, keep: impl Fn(&Link, Unit) -> bool) {
        self.checked.retain(|_, (l, u)| keep(l, *u));
        if self.pending.as_ref().is_some_and(|(l, u, _)| !keep(l, *u)) {
            self.cancel_pending();
        }
    }
}

impl WheelButton {
    pub(in crate::ui::shortcuts) fn review(&self, generation: u64) -> buttons::WheelReview {
        buttons::WheelReview {
            key: self.key.clone(),
            power_generation: generation,
        }
    }

    fn target(&self) -> buttons::Target {
        buttons::Target {
            pid: self.pid,
            id: self.id,
            shift: self.shift,
        }
    }
}

impl App {
    // Check each inventory, even if the next scan has already queued
    // behind it or an unrelated profile switch is pausing registrations.
    pub(in crate::ui) fn retain_wheel_sources(&mut self) {
        let hardware = &self.hardware;
        let live = |pid, unit: Unit| {
            !hardware.inventory_failed()
                && hardware.arrival(pid) == Some(unit)
                && !shared_wheel_source(
                    pid,
                    unit.pid,
                    hardware.shared_dock,
                    &hardware.radios,
                    hardware.receiver_slots.get(&unit.pid),
                )
        };
        let keep = |link: &Link, unit| !matches!(&link.action, Destination::WheelButton(b) if !live(b.pid, unit));
        self.shortcuts.wheel_readings.retain(keep);
        if let Some(pending) = &mut self.shortcuts.scroll
            && !keep(&pending.link, pending.unit)
        {
            pending.revoke();
        }
        self.shortcuts.sensitivity.retain(|_, r| {
            r.action != Adjustment::OnTheFly || live(r.scope.sensor.pid, r.scope.unit)
        });
        #[cfg(target_os = "macos")]
        self.shortcuts
            .wheel_access
            .0
            .retain(|_, (_, s)| live(s.sensor.pid, s.unit));
        #[cfg(any(windows, target_os = "macos"))]
        if self
            .shortcuts
            .fly
            .as_ref()
            .is_some_and(|g| !g.same_target(self))
        {
            self.stop_fly();
        }
    }

    fn wheel_button_arrival(&self, link: &Link) -> Option<Unit> {
        let Destination::WheelButton(button) = &link.action else {
            return None;
        };
        let scope = self.sensitivity_scope(self.shortcut_sensor(button.model)?)?;
        (link.enabled
            && !self.fly_shared_source(scope.sensor)
            && button.assigned(self, &scope, link.chord))
        .then_some(scope.unit)
    }

    pub(in crate::ui::shortcuts) fn refresh_wheel_readings(&mut self) {
        // Unrelated profile work temporarily pauses all registrations.
        // Revalidate once it settles without losing a confirmed button on
        // a mouse that did not participate in the switch.
        if self.switching_busy() {
            return;
        }
        let mut checked = std::mem::take(&mut self.shortcuts.wheel_readings.checked);
        checked.retain(|_, (l, u)| self.wheel_button_arrival(l) == Some(*u));
        self.shortcuts.wheel_readings.checked = checked;
    }

    pub(in crate::ui::shortcuts) fn begin_wheel_read(&mut self, job: &mut Job) {
        let Job::Button(target, edit, wheel) = job else {
            return;
        };
        let matches = |l: &Link| {
            matches!(&l.action,
            Destination::WheelButton(button) if button.target() == *target)
        };
        let readings = &mut self.shortcuts.wheel_readings;
        readings.cancel_pending();
        readings.checked.retain(|_, (l, _)| !matches(l));
        // A new shortcut proposed by Customize already carries its own
        // review. It is published separately, only after a verified save.
        if wheel.is_some() || self.hardware.selected != Some(target.pid) {
            return;
        }
        self.shortcuts.wheel_readings.pending = self.global_links().iter().find_map(|link| {
            if !matches(link)
                || edit
                    .as_ref()
                    .is_some_and(|e| e.binding != link.chord.binding())
            {
                return None;
            }
            let unit = self.wheel_button_arrival(link)?;
            let Destination::WheelButton(button) = &link.action else {
                return None;
            };
            *wheel = Some(button.review(self.input_generation()?));
            Some((link.clone(), unit, edit.is_some()))
        });
    }

    pub(in crate::ui) fn send_catalog_button(&mut self, mut job: Job) {
        if self.pending.is_none() {
            self.begin_wheel_read(&mut job);
        }
        self.send(job);
        if self.pending.is_none() {
            self.shortcuts.wheel_readings.cancel_pending();
        }
    }

    pub(in crate::ui::shortcuts) fn finish_wheel_read(&mut self, reply: &Reply) {
        if let Some((link, unit, write)) = self.shortcuts.wheel_readings.pending.take() {
            self.record_wheel_read(link, unit, write, reply);
        }
    }

    pub(in crate::ui::shortcuts) fn record_wheel_read(
        &mut self,
        link: Link,
        unit: Unit,
        write: bool,
        reply: &Reply,
    ) {
        let Reply::Button(target, Ok(report), written, _) = reply else {
            return;
        };
        let Destination::WheelButton(button) = &link.action else {
            return;
        };
        if *written != write
            || *target != button.target()
            || self.hardware.selected != Some(target.pid)
            || !self.global_links().contains(&link)
            || self.wheel_button_arrival(&link) != Some(unit)
        {
            return;
        }
        if link
            .chord
            .binding()
            .encode()
            .is_ok_and(|expected| key_action(*report) == key_action(expected))
        {
            self.shortcuts
                .wheel_readings
                .checked
                .insert(link.chord, (link, unit));
        } else if !write {
            self.info("The button no longer matches this shortcut. Assign it again in Customize.");
        }
    }

    pub(in crate::ui::shortcuts) fn wheel_read_option(&mut self, ui: &mut Ui, link: &Link) {
        let Destination::WheelButton(button) = &link.action else {
            return;
        };
        let Some(unit) = self.wheel_button_arrival(link) else {
            return;
        };
        if self.shortcuts.wheel_readings.verified(link, unit) {
            return;
        }
        caption(
            ui,
            tr(
                "Read the assigned button to verify this wheel shortcut after a restart or reconnect.",
            ),
        );
        let inspected = self.hardware.readings.iter().any(|(c, result, _)| {
            matches!(c, crate::catalog::Control::Dpi { .. })
                && matches!(result, Ok(crate::catalog::Value::Dpi(..)))
        });
        if primary(
            ui,
            tr("Read button"),
            self.scene_ready() && inspected && self.hardware.selected == Some(button.pid),
        ) {
            self.send_catalog_button(Job::Button(button.target(), None, None));
        }
    }
}

//! Keep catalog observations, editable controls and save feedback in sync.
//! A device can change slots or disappear while a request is in flight.
use super::*;
use crate::catalog::{Control, Readings, Value, buttons, quick_lighting};

impl App {
    pub(super) fn catalog_slot_received(&mut self, pid: u16, slot: u8, key: Option<Slot>) {
        // A replacement in the same slot invalidates playback, but only
        // a change in slot number establishes a physical switch.
        let previous = self.switching.observed.get(&pid).copied();
        let changed = previous.is_some_and(|old| old != slot);
        if previous != Some(slot) || self.switching.identities.get(&pid) != key.as_ref() {
            self.stop_playback(pid);
        }
        self.catalog_slot(pid, slot, key);
        self.observed_report_slot(pid);
        self.recheck_device_context();
        if changed && !self.hardware.inventory_failed() {
            self.interrupt_game_slot(pid);
            self.remember_physical(pid);
            self.polling_profile_selected(pid);
        }
    }

    pub(super) fn controls_received(&mut self, pid: u16, result: Result<Readings, String>) {
        self.verify_keyboard_blocks(pid, result.as_ref().ok());
        if crate::catalog::strips::spec(pid).is_some() {
            self.studio.refresh_panel(pid);
        } else if let Ok(rows) = &result
            && self.hardware.selected == Some(pid)
            && self.hardware.allows_lighting(pid)
        {
            self.studio.check_panel_effects(pid, rows);
        }
        self.profile_controls_received(pid, result, true);
    }

    pub(super) fn power_changed(&mut self, pid: u16, changes: Vec<(Control, Value)>) {
        if self.hardware.selected != Some(pid) {
            self.hardware.forget_reading(pid);
            return;
        }
        for (control, next) in changes {
            if let Some((_, read, edit)) = self
                .hardware
                .readings
                .iter_mut()
                .find(|(k, _, _)| *k == control)
            {
                *read = Ok(next);
                *edit = Some(next);
            }
        }
    }

    pub(super) fn cooling_stopped(
        &mut self,
        pid: u16,
        unit: Option<crate::catalog::units::Unit>,
        message: String,
    ) {
        let mut name = crate::catalog::PRODUCTS
            .get(&pid)
            .map_or_else(|| format!("{pid:04X}"), |p| p.name.to_owned());
        if let Some((_, number)) = self.devices.current.filter(|(u, _)| Some(*u) == unit) {
            name = format!("{name} ({number})");
        }
        self.desk
            .cooling_alerts
            .push_back(format!("{name}\n{message}"));

        // Neither the last live rule nor the earlier panel read confirms
        // what survived a failed tick and the attempt to return to Auto.
        if self.hardware.arrival(pid) != unit || !self.hardware.connected.contains(&pid) {
            return;
        }
        self.hardware.fan_rules.remove(&pid);
        self.hardware.forget_reading(pid);
        if self.hardware.selected == Some(pid) {
            for (control, read, draft) in &mut self.hardware.readings {
                if matches!(control, Control::PerformanceMode | Control::SystemFans) {
                    if read.is_ok() {
                        *read = Err("Read the current fan settings.".into());
                    }
                    *draft = None;
                }
            }
        }
    }

    pub(super) fn catalog_polling_received(
        &mut self,
        pid: u16,
        rules: Vec<crate::catalog::polling::Status>,
        status: String,
        completed: bool,
    ) {
        self.reconnect.rate_status(pid, &rules);
        self.update_polling_rows(pid, &rules, &status);
        if rules.is_empty() {
            self.hardware.polling.remove(&pid);
        } else {
            self.hardware.polling.insert(pid, rules);
        }
        if self.hardware.selected == Some(pid) && (completed || !status.is_empty()) {
            self.hardware.message = status;
        }
    }

    pub(super) fn boss_received(&mut self, outcome: Result<usize, String>) {
        let selected = self.hardware.selected == Some(crate::product::boss::MODEL);
        if selected {
            self.product.invalidate_boss();
        }
        match outcome {
            Ok(_) if selected => self.hardware.message = "Boss Key confirmed on the mouse.".into(),
            Ok(_) => {}
            Err(e) => {
                if selected {
                    self.hardware.message = "Saved locally. Check the mouse assignments.".into();
                }
                self.info(format!("Boss Key was saved locally. {e}"));
            }
        }
    }

    pub(super) fn stored_button_received(
        &mut self,
        target: buttons::Target,
        result: Result<u8, String>,
        expired: bool,
    ) {
        let message = match result {
            Ok(slot) => format!("Button verified in onboard slot {slot}."),
            Err(e) => {
                if !expired && self.hardware.selected == Some(target.pid) {
                    self.product.forget_button(target);
                }
                self.info(format!("Check the stored assignment before retrying. {e}"));
                "Review the button in Onboard profiles.".into()
            }
        };
        if self.hardware.selected == Some(target.pid) {
            self.hardware.message = message;
        } else {
            self.msg = message;
        }
    }

    pub(super) fn lighting_rule_received(&mut self, pid: u16, result: Result<bool, String>) {
        let msg = match result {
            Ok(true) => "Lighting rules active while UnSynapsed is running.".into(),
            Ok(false) => "Lighting rules stopped.".into(),
            Err(e) => format!("Couldn’t update lighting rules. {e}"),
        };
        if self.hardware.selected == Some(pid) {
            self.hardware.message = msg;
        } else {
            self.msg = msg;
        }
    }

    pub(super) fn static_color_reviewed(
        &mut self,
        pid: u16,
        result: Result<quick_lighting::Plan, String>,
    ) {
        if self.hardware.selected == Some(pid) && self.product.opened(pid) {
            match result {
                Ok(plan)
                    if self.confirmation.is_none()
                        && plan.storage().is_some()
                        && self.static_color_request(pid).as_ref() == plan.storage() =>
                {
                    self.confirmation = Some(Job::QuickLighting(plan));
                }
                Ok(_) => {
                    self.hardware.message =
                        "Review expired. Check the active profile and color.".into()
                }
                Err(e) => self.hardware.message = e,
            }
        }
    }

    pub(super) fn unverified_lighting_received(
        &mut self,
        pid: u16,
        slot: Option<u8>,
        result: Result<Readings, String>,
    ) {
        let ok = result.is_ok();
        if ok && slot.is_none() {
            self.studio.retry_failed_panel(pid);
        }
        self.profile_controls_received(pid, result, false);
        if ok && self.hardware.selected == Some(pid) {
            self.hardware.message = if slot.is_some() {
                "The mouse acknowledged the command. With UnSynapsed closed, turn the mouse off and on to check the color."
            } else {
                "Lighting command acknowledged. Check the device for the result."
            }.into();
        }
    }

    pub(super) fn quick_lighting_received(
        &mut self,
        pid: u16,
        slot: Option<u8>,
        result: Result<Readings, String>,
        save: save_feedback::Disposition,
    ) {
        use save_feedback::Disposition::*;
        let ok = result.is_ok();
        if ok && matches!(save, Matched | Stored | Ordinary) {
            self.studio.retry_failed_panel(pid);
        }
        self.profile_controls_received(pid, result, true);
        if ok && self.hardware.selected == Some(pid) {
            self.hardware.message = match (save, slot) {
                (Different, _) => "The device reported a different value.".into(),
                (Unavailable, _) => "Sent to the device. Could not confirm the value.".into(),
                (_, Some(slot)) => {
                    format!("Static color verified in onboard slot {slot}.")
                }
                (Matched, None) => self
                    .last_save_summary(pid, None)
                    .unwrap_or_else(|| "Device confirmed the change.".into()),
                _ => "Device confirmed the change.".into(),
            };
        }
    }

    pub(super) fn screen_status_received(
        &mut self,
        pid: u16,
        value: Result<Box<crate::catalog::system::screen::View>, String>,
    ) {
        if self.hardware.selected == Some(pid) {
            self.hardware.screen = Some(value);
            if self.hardware.message == "Waiting for the device…" {
                self.hardware.message.clear();
            }
        } else if let Err(message) = value {
            self.msg = message;
        }
    }

    pub(super) fn freyja_received(&mut self, result: Result<&'static str, String>) {
        if matches!(result, Ok(crate::catalog::freyja::IMPACT_ENABLED))
            && self.freyja.impact_active().is_none()
        {
            if self.hardware.message == "Waiting for the device…" {
                self.hardware.message = "Audio pulses stopped.".into();
            }
        } else {
            self.hardware.message = result.map(String::from).unwrap_or_else(|e| e);
        }
    }

    pub(super) fn switchblade_received(
        &mut self,
        unit: crate::catalog::units::Unit,
        result: Result<usize, String>,
    ) {
        let message = match result {
            Ok(1) => "Sent one image. This display has no read-back.".into(),
            Ok(count) => format!("Sent {count} images. This display has no read-back."),
            Err(error) => error,
        };
        if self.hardware.selected == Some(unit.pid)
            && self.hardware.arrivals.get(&unit.pid) == Some(&unit)
        {
            self.hardware.message = message;
        } else {
            self.info(message);
        }
    }

    pub(super) fn emote_received(
        &mut self,
        result: Result<std::sync::Weak<crate::chroma::GameLink>, String>,
    ) {
        self.hardware.message = match result {
            Ok(stream) => {
                self.emote_stream = stream;
                if self.emote_stream.upgrade().is_some() {
                    "Playing on the microphone while UnSynapsed is running.".into()
                } else {
                    "Display updated. The microphone has no read-back.".into()
                }
            }
            Err(e) => {
                self.emote_stream = Default::default();
                e
            }
        };
    }

    pub(super) fn usb_mode_received(&mut self, pid: u16, mode: crate::catalog::gamepad::UsbMode) {
        self.profile_controls_received(pid, Ok(vec![]), false);
        if self.hardware.selected == Some(pid) {
            self.hardware.message = format!(
                "{} mode requested. Refresh controls when your controller reconnects.",
                mode.label()
            );
        }
    }

    pub(super) fn stream_level_received(
        &mut self,
        pid: u16,
        n: u8,
        result: Result<Readings, String>,
    ) {
        let ok = result.is_ok();
        self.profile_controls_received(pid, result, false);
        if ok && self.hardware.selected == Some(pid) {
            self.hardware.message =
                format!("Controller acknowledged brightness {n}/10. Check the display to confirm.");
        }
    }
}

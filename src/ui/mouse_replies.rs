//! Apply live mouse observations and verified settings without replacing a
//! newer draft or attributing a previous save to the current request.
use super::*;
use crate::worker::KeyRead;

impl App {
    pub(super) fn mouse_updated(
        &mut self,
        mut snapshot: Snapshot,
        msg: String,
        uploaded: Option<(u16, u16)>,
        keys: KeyRead,
        dedicated_edit: bool,
        dock_write: Option<Box<Profile>>,
    ) {
        let result = snapshot.save;
        let failed = result.is_some_and(crate::device::SaveResult::failed);
        if !failed
            && !self.desk.assignment
            && let Some((key, id)) = uploaded
            && key == u16::from(self.selected) + 256 * u16::from(self.shift)
            && self.action.kind.is_macro()
            && snapshot.ids.contains(&id)
        {
            self.action.value = id;
        }
        snapshot.previous_names =
            Library::remember_labels(route(self.pid).model, &snapshot.names).unwrap_or_default();
        self.refresh_settings(snapshot, keys);
        let mut message = if dedicated_edit
            && self.writes.in_progress()
            && !failed
            && self.snap.unavailable.is_empty()
            && !msg.ends_with(crate::worker::POLLING_STOPPED)
        {
            // The named draft already contains newer edits. Do not
            // announce a verification against those newer values.
            String::new()
        } else if dedicated_edit || failed {
            self.saved_message(msg, result)
        } else {
            msg
        };
        if !self.snap.unavailable.is_empty() {
            message = format!("{} • Could not read {}", message, self.snap.missing_text());
        }
        if failed {
            self.writes = Default::default();
            self.info(&message);
        } else if let Some(profile) = dock_write {
            self.dock_activated(*profile);
        }
        self.msg = message;
    }

    pub(super) fn mouse_slot_changed(&mut self, snapshot: Snapshot) {
        let previous = self.current_mouse_slot();
        let changed = previous.is_some() && previous != snapshot.active_key();
        self.slot_changed(snapshot);
        self.refresh_shortcut_inputs();
        self.recheck_device_context();
        if changed {
            self.remember_physical(self.pid);
        }
        self.follow_mouse_rules();
    }

    pub(super) fn sensitivity_received(
        &mut self,
        result: Result<crate::catalog::sensitivity::Change, String>,
    ) {
        let change = match result {
            Ok(change) => change,
            Err(e) => {
                self.stop_fly();
                self.msg = e;
                return;
            }
        };
        self.notify_dpi(change.pid, change.slot, change.dpi);
        if self.online && self.pid == change.pid && self.snap.slot == change.slot {
            self.snap.dpi = change.dpi;
            return;
        }
        if self.hardware.selected != Some(change.pid) {
            self.hardware.forget_reading(change.pid);
            return;
        }
        if !self.fly_controls_pid(change.pid) {
            self.hardware.queue_read(change.pid);
            return;
        }

        // Show confirmed live DPI without touching the stored stage table
        // or replacing an edit that differs from the previous reading.
        let value = crate::catalog::Value::Dpi(change.dpi[0], change.dpi[1]);
        for (control, reading, edit) in &mut self.hardware.readings {
            if matches!(control, crate::catalog::Control::Dpi { .. }) {
                if edit
                    .as_ref()
                    .is_some_and(|v| reading.as_ref().ok() == Some(v))
                {
                    *edit = Some(value);
                }
                *reading = Ok(value);
            }
        }
    }

    pub(super) fn tracking_received(&mut self, now: Tracking) {
        self.msg = format!("Current tracking · {}", now.label());
        if self.p.tracking == self.snap.profile.tracking && self.p.name == "On mouse" {
            self.p.tracking = now.clone();
            self.p.has_tracking = true;
        }
        self.snap.profile.has_tracking = true;
        self.snap.profile.tracking = now.clone();
        self.snap.tracking = Some(now);
    }

    pub(super) fn mouse_rate_stopped(&mut self, msg: String, dedicated_edit: bool) {
        self.snap.profile.smart = false;
        self.snap.profile.eco = false;
        self.snap.cap_threshold = None;
        self.snap.update_polling(None);
        let msg = if dedicated_edit {
            self.saved_message(msg, None)
        } else {
            msg
        };
        self.info(&msg);
        self.msg = msg;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::sensitivity::Change;

    #[test]
    fn sensitivity_updates_only_the_active_slot_and_rechecks_the_selected_catalog_mouse() {
        let (mut app, worker) = App::scripted(&Context::default());
        app.pid = WIRED;
        app.online = true;
        app.snap.slot = 2;
        let catalog = 0x00a8;
        app.hardware.selected = Some(catalog);
        app.hardware.connected.push(catalog);
        let change = |pid, slot, dpi| Reply::Sensitivity(Ok(Change { pid, slot, dpi }));

        worker.deliver(None, change(WIRED, 2, [1200, 1400]));
        worker.deliver(None, change(WIRED, 1, [800; 2]));
        app.replies();
        assert_eq!(app.snap.dpi, [1200, 1400]);
        assert!(!app.hardware.pending_read(catalog));

        worker.deliver(None, change(catalog, 2, [1600; 2]));
        app.replies();
        assert_eq!(app.snap.dpi, [1200, 1400]);
        assert!(app.hardware.pending_read(catalog));
    }
}

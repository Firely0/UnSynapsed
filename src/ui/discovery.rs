//! Reconcile device arrivals and pairing against the previous inventory before
//! replacing it. A failed scan cannot establish a physical disconnection.
use super::*;
use crate::{catalog::units::Unit, worker::Inventory};

impl App {
    pub(super) fn products_received(
        &mut self,
        result: Result<Inventory, String>,
        explicit: bool,
        paired_scan: bool,
    ) {
        self.pair
            .retain_review(&self.hardware, result.as_ref().ok());
        let paired_scan = paired_scan && explicit;
        match &result {
            Ok(scan) => self.reconcile_arrivals(scan, paired_scan),
            Err(_) => self.devices.paired_checks.clear(),
        }

        // A background inventory must leave Auto detect armed. Compare the
        // selected connection before refresh replaces the old arrival IDs.
        let detect = explicit && std::mem::take(&mut self.connect_after_scan);
        let reconnect = self.hardware.selected.filter(|pid| {
            self.page == Screen::Product
                && (!self.hardware.connected.contains(pid)
                    || result
                        .as_ref()
                        .is_ok_and(|r| !self.hardware.same_connection(*pid, r)))
        });

        self.hardware.refresh(result, detect);
        if paired_scan && self.hardware.inventory_failed() {
            // Keep the actionable error with its scan button. A retry
            // must also clear it if the inventory stays unchanged.
            self.devices.paired_error = Some(std::mem::take(&mut self.hardware.message));
        }
        self.refresh_shortcut_inputs();
        self.recheck_device_context();
        self.retain_wheel_sources();
        if self.online {
            self.hardware.arriving = None;
        }
        self.retain_firmware_target();
        if let Some(pid) = reconnect {
            self.hardware.queue_read(pid);
        }
        // A failed enumeration cannot establish a disconnect.
        // Keep the comparison baseline for physical slot changes.
        if !self.hardware.inventory_failed() {
            self.switching
                .observed
                .retain(|pid, _| self.hardware.connected.contains(pid));
        }
        if detect && self.pending.is_none() {
            self.open_detected_mouse();
        }
    }

    fn reconcile_arrivals(&mut self, scan: &Inventory, paired_scan: bool) {
        self.devices.bluetooth_unavailable = scan.bluetooth_unavailable;
        if scan.bluetooth_unavailable {
            self.devices.paired_checks.clear();
            if let Some(warning) = &scan.headset_warning {
                self.info(warning);
            }
            if paired_scan {
                self.devices.paired_error = Some("Bluetooth service unavailable".into());
            }
        } else if paired_scan {
            self.devices.paired_checks = scan
                .units
                .iter()
                .copied()
                .filter(|unit| unit.bluetooth)
                .collect();
        }

        #[cfg(windows)]
        for (&pid, &owner) in &scan.owners {
            if self.hardware.connected.contains(&pid)
                && self.hardware.owners.get(&pid) != Some(&owner)
                && self.hardware.same_connection(pid, scan)
            {
                self.lighting_controller_changed(pid, owner);
            }
        }

        self.retain_dock_light(scan);
        for pid in self.hardware.lost_connections(scan) {
            self.disconnect_catalog(pid);
            if self.online && route(self.pid).pid == pid {
                self.disconnect_mouse();
            }
        }
        let starts = self.reconnect.inventory(scan);
        self.queue_catalog_resume(scan, &starts);
        if self.online
            && ((!scan.usb.contains(&route(self.pid).pid) && !scan.radios.contains_key(&self.pid))
                || (self.pid == DOCK && scan.standalone_dock()))
        {
            self.disconnect_mouse();
        }
    }

    fn open_detected_mouse(&mut self) {
        if let Some(r) = self.hardware.editor_route() {
            self.hardware.arriving = None;
            self.send(Job::Open(r.id));
        } else {
            self.msg = if !self.hardware.message.is_empty() {
                self.hardware.message.clone()
            } else if self.hardware.connected.is_empty() && self.hardware.units.is_empty() {
                "No devices detected. Browse Devices & Modules to work offline.".into()
            } else {
                "Device list refreshed.".into()
            };
            self.desk.last_status.clone_from(&self.msg);
        }
    }

    pub(super) fn mouse_connected(&mut self, pid: u16, mut snapshot: Snapshot) {
        let arrived = !self.online || self.pid != pid;
        self.hardware.arriving = None;
        if route(pid).paired().is_some() {
            self.dock_light = None;
            self.hardware.paired_routes.insert(pid);
        }
        let model = route(pid).model;
        snapshot.previous_names =
            Library::remember_labels(model, &snapshot.names).unwrap_or_default();
        self.connect_editor(pid, snapshot, Library::load(model));
        if arrived
            && self.load_error.is_none()
            && self
                .reconnect
                .mouse_arrived(pid, self.hardware.arrival(pid))
        {
            self.queue_mouse_resume();
            self.queue_settings(Target::Mouse);
            self.queue_settings(Target::Dock);
        }
        self.notice.clear();
        self.msg = if self.snap.unavailable.is_empty() {
            // A routine refresh updates the status line without raising a toast.
            let status = String::from("Settings read from device.");
            self.desk.last_status.clone_from(&status);
            self.desk.until = 0.;
            status
        } else {
            format!("Could not read {}", self.snap.missing_text())
        };
    }

    pub(super) fn connect_editor(
        &mut self,
        pid: u16,
        snapshot: Snapshot,
        library: anyhow::Result<Library>,
    ) {
        self.switching.local.remove(&WIRED);
        self.switching.local.remove(&DOCK);
        self.clear_onboard();
        self.writes = Default::default();
        let model = route(pid).model;
        // The dashboard becomes interactive before the connection finishes.
        // A late read or transport change must not undo the user's view.
        let same_model = route(self.pid).model.key == model.key;
        if same_model {
            self.pin_mouse_draft();
        }
        if !same_model || self.plate > model.plates.len() {
            self.plate = model.plates.len();
        }
        if !same_model || !model.has_key(self.selected) {
            self.selected = 2;
            self.shift = false;
        }
        self.pid = pid;
        self.online = true;
        self.refresh_shortcut_inputs();
        self.snap = snapshot;
        self.remember_mouse_read();
        self.set_library(library);
        self.show_device_settings();
        self.select_after_read();
        self.zone = model.zones.first().map_or(4, |v| v.0);
    }

    pub(super) fn disconnect_mouse(&mut self) {
        self.remembered = Default::default();
        self.disconnect_linked_inputs(self.pid);
        self.studio.switching(WIRED, self.pid);
        self.resume.disconnect(self.pid);
        self.switching.local.remove(&WIRED);
        self.notices.disconnected(self.pid);
        self.clear_onboard();
        self.switching.disconnect(self.pid);
        self.games.disconnected(self.pid);
        self.online = false;
        self.snap.battery = None;
        self.snap.charging = crate::catalog::Charge::Unavailable;
        self.snap.shared_hz = None;
        self.snap.shared_2k_peer = None;
        self.snap.rules.clear();
        self.writes = Default::default();
        if matches!(
            self.confirmation.as_ref(),
            Some(
                Job::Assign(..)
                    | Job::Activate(..)
                    | Job::Tracking(..)
                    | Job::Apply(..)
                    | Job::Upload(..)
                    | Job::Delete(..)
                    | Job::StoreOnboard(..)
            )
        ) {
            self.confirmation = None;
        }
        self.msg = "Disconnected. Reconnect and refresh to read the mouse.".into();
    }

    pub(super) fn disconnect_catalog(&mut self, pid: u16) {
        #[cfg(windows)]
        self.disconnect_hybrid(pid);
        self.disconnect_linked_inputs(pid);
        self.resume.disconnect(pid);
        self.mixer.clear(pid);
        self.hardware.mixer.disconnected(pid);
        if pid == crate::catalog::emote::PID {
            self.emote_stream = Default::default();
        }
        for session in self.app_audio.values().filter(|s| s.route.pid == pid) {
            session.stop();
        }
        self.notices.disconnected(pid);
        self.studio.disconnected(pid);
        self.disconnect_stand(pid);
        self.disconnect_pad_shortcut(pid);
        if let Some(session) = &self.surround
            && session.route.pid == pid
        {
            session.stop();
        }
        self.stop_playback(pid);
        self.playback_errors.remove(&pid);
        self.product.disconnected(pid);
        self.switching.disconnect(pid);
        self.games.disconnected(pid);
        if self.wheel_monitor == Some(pid) {
            self.wheel_monitor = None;
            self.product.wheel_stopped();
        }
        self.cancel_rate_edit(pid);
        self.reconnect.disconnected(pid);
        self.hardware.polling.remove(&pid);
        let confirmed = match self.confirmation.as_ref() {
            Some(Job::Change(c)) => Some(c.pid),
            Some(Job::PowerLight(r)) => Some(r.pid),
            Some(Job::Cooling(r)) => Some(r.pid),
            Some(Job::Fans(r)) => Some(r.pid),
            Some(Job::Screen(r)) => Some(r.before.pid),
            Some(Job::Oled(r)) => Some(r.pid),
            Some(Job::SampleRate(r, _)) => Some(r.pid),
            Some(Job::Button(t, ..)) => Some(t.pid),
            Some(Job::StoreButton(plan)) => Some(plan.target().pid),
            Some(Job::LiveButtons(r)) => Some(r.plan.pid),
            Some(Job::ActivateButtons(r)) => Some(r.plan().pid),
            Some(Job::Polling(r, _)) => Some(r.pid),
            Some(Job::Memory(r)) => Some(r.pid()),
            Some(Job::Wheel(id, ..)) => Some(*id),
            Some(Job::ControllerLed(r)) => Some(r.unit().pid),
            Some(Job::ReturnXbox(r)) => Some(r.unit().pid),
            Some(Job::PlayFire(review, _)) => Some(review.unit().pid),
            Some(Job::QuickLighting(v)) => Some(v.pid),
            _ => None,
        };
        if confirmed == Some(pid) {
            self.confirmation = None;
            self.info("The device connection changed. Review the setting again.");
        }
    }

    pub(super) fn receiver_paired(&mut self, result: Result<u16, String>) {
        let matched = result
            .as_ref()
            .ok()
            .and_then(|mouse| crate::routes::paired_route(self.pair.receiver, *mouse));
        self.hardware.receiver_slots.remove(&self.pair.receiver);
        self.pair.finished(result);
        if !self.exit_after_io {
            self.discover();
            if let Some(r) = matched {
                self.send(Job::Open(r.id));
            }
        }
    }

    pub(super) fn receiver_unpaired(&mut self, result: Result<crate::pairing::Inventory, String>) {
        // The receiver can stay connected after its child is gone.
        // An ambiguous unpair also requires a fresh read.
        if let Some(pid) = self.pair.removing() {
            if self.online
                && (crate::routes::paired_route(self.pair.receiver, pid)
                    .is_some_and(|r| r.id == self.pid)
                    || (self.pid == pid
                        && self.hardware.radios.get(&pid) == Some(&self.pair.receiver)))
            {
                self.disconnect_mouse();
            }
            if self.hardware.radios.get(&pid) == Some(&self.pair.receiver) {
                self.disconnect_catalog(pid);
            }
        }
        self.hardware.receiver_slots.remove(&self.pair.receiver);
        self.pair.unpaired(result);
        if self.online {
            self.discover();
        } else {
            self.detect_devices();
        }
    }

    pub(super) fn dock_light_received(
        &mut self,
        unit: Unit,
        write: bool,
        result: Result<crate::device::DockLight, String>,
    ) {
        if self.hardware.arrival(DOCK) == Some(unit)
            && self.hardware.allows_lighting(DOCK)
            && !(self.online && self.pid == DOCK)
        {
            match result {
                Ok(light) => {
                    self.dock_light = Some((unit, light, light.light));
                    self.msg = if write {
                        "Setting updated and verified"
                    } else {
                        "Settings read from device."
                    }
                    .into();
                }
                Err(e) => {
                    self.dock_light = None;
                    self.info(e);
                }
            }
        }
    }

    #[cfg(windows)]
    pub(super) fn lighting_owner_received(
        &mut self,
        pid: u16,
        result: Result<crate::catalog::dynamic_lighting::Owner, String>,
    ) {
        use crate::catalog::dynamic_lighting::Owner;
        let mode = result.as_ref().copied().unwrap_or(Owner::Unverified);
        self.hardware.owners.insert(pid, mode);
        self.lighting_controller_changed(pid, mode);
        self.msg = match result {
            Ok(Owner::Windows) => {
                "Device released to Windows. Enable Dynamic Lighting in Windows Settings.".into()
            }
            Ok(Owner::App) => "UnSynapsed can control this device’s lighting again.".into(),
            Ok(Owner::Unverified) => {
                "Could not verify the lighting controller. Refresh the device.".into()
            }
            Err(error) => error,
        };
    }

    // A controller switch can change both the current effect and its mask.
    // Invalidate the previous review even if the USB attachment stayed put.
    #[cfg(windows)]
    fn lighting_controller_changed(
        &mut self,
        pid: u16,
        owner: crate::catalog::dynamic_lighting::Owner,
    ) {
        self.studio.refresh_panel(pid);
        let review = match self.confirmation.as_ref() {
            Some(Job::Change(c)) if c.control.device_lighting() => Some(c.pid),
            Some(Job::ControllerLed(r)) => Some(r.unit().pid),
            Some(Job::PlayFire(review, _)) => Some(review.unit().pid),
            Some(Job::QuickLighting(plan)) => Some(plan.pid),
            Some(Job::PowerLight(request)) => Some(request.pid),
            _ => None,
        };
        if review == Some(pid) {
            self.confirmation = None;
            self.info("The device connection changed. Review the setting again.");
        }
        if owner == crate::catalog::dynamic_lighting::Owner::App
            && !self.hardware.lighting_paused(pid)
        {
            self.hardware.queue_read(pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_inventory_leaves_auto_detect_for_the_explicit_scan() {
        let (mut app, worker) = App::scripted(&Context::default());
        app.detect_devices();
        let Some((scan, Job::Discover, _)) = worker.next_request() else {
            panic!("Expected an explicit inventory request")
        };
        let inventory = |unit| Inventory {
            usb: vec![WIRED],
            arrivals: [(WIRED, unit)].into(),
            ..Default::default()
        };
        let first = Unit::new(WIRED, b"cable", 1);
        worker.deliver(None, Reply::Products(Ok(inventory(first)), false));
        app.replies();
        assert_eq!(app.scan, Some(scan));
        assert!(app.connect_after_scan && worker.next_request().is_none());

        let current = Unit::new(WIRED, b"cable", 2);
        worker.deliver(Some(scan), Reply::Products(Ok(inventory(current)), true));
        app.replies();
        let Some((open, Job::Open(WIRED), arrival)) = worker.next_request() else {
            panic!("Expected the mouse on the current connection")
        };
        assert_eq!(arrival, Some(current));
        assert_eq!(app.pending, Some(open));
        assert!(app.scan.is_none() && !app.connect_after_scan);
        assert!(worker.next_request().is_none());
    }
}

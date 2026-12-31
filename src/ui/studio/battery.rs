//! Battery Level follows live mouse telemetry. A saved name or an imported
//! profile alone must never grant permission to start an output on boot.
use super::*;
use crate::catalog::{presets, restore, scenes::dock};
use crate::product::{Preference, preference_key};

#[derive(Default)]
pub(super) struct Resume {
    // Only explicit starts on the Lighting page can grant permission.
    pending: Option<(Unit, String)>,
    // No retry loop if a frame fails or another controller takes over.
    tried: BTreeMap<u16, (Unit, String)>,
}

impl Resume {
    pub(super) fn disconnected(&mut self, pid: u16) {
        self.tried.remove(&pid);
        if self.pending.as_ref().is_some_and(|(u, _)| u.pid == pid) {
            self.pending = None;
        }
    }
}

impl App {
    fn battery_profile(&self, unit: Unit) -> Option<&str> {
        let pid = unit.pid;
        if !dock::supported(pid)
            || self.hardware.arrival(pid) != Some(unit)
            || self.hardware.profile_connection(pid) != Some(pid)
            || self.hardware.units.iter().any(|u| u.pid == pid)
        {
            return None;
        }
        let set = self.library.products.get(&pid)?;
        let prefs = set.preferences.get(&set.selected)?;
        let key = preference_key("Lighting", "Effects", "Quick Effect");
        (set.entries.contains_key(&set.selected)
            && matches!(prefs.get(&key), Some(Preference::Choice(name)) if name == "Battery Level")
            && presets::together(pid, false, |k| prefs.get(k)))
        .then_some(&set.selected)
    }

    pub(in crate::ui) fn start_dock_battery(&mut self, pid: u16, program: Program) {
        if !self.scene_ready() {
            return;
        }
        let target = Output::Product(pid);
        self.run_port_lighting(target, program);
        if let Some(Pending::Start(_, run)) = &self.studio.pending
            && !run.game
            && matches!(run.targets.get(&target), Some(Program::Catalog(p)) if p.follows_battery())
            && let Some(&(_, unit)) = run.routes.get(&target)
            && let Some(name) = self.battery_profile(unit).map(str::to_owned)
        {
            self.studio.battery.pending = Some((unit, name));
        }
    }

    pub(super) fn battery_result(&mut self, started: bool) {
        let Some((unit, name)) = self.studio.battery.pending.take() else {
            return;
        };
        if !started || self.battery_profile(unit) != Some(name.as_str()) {
            return;
        }
        self.studio
            .battery
            .tried
            .insert(unit.pid, (unit, name.clone()));
        self.save_restore_settings(|book| {
            if let Some(saved) = restore::entry(book, unit, name, None) {
                saved.dock_battery = true;
                saved.values.retain(|key, _| !key.starts_with("effect-"));
            }
        });
    }

    // Revoke on explicit Stop even if the worker has already dropped the
    // output token. Automatic teardown at shutdown must preserve the choice.
    pub(super) fn stop_battery_resume(&mut self, token: u64, only: Option<Output>) {
        let Some(run) = self.studio.current.get(&token).filter(|r| !r.game) else {
            return;
        };
        let Some((unit, name)) = run.targets.iter().find_map(|(&target, program)| {
            if only.is_some_and(|t| t != target)
                || !matches!(program, Program::Catalog(p) if p.follows_battery())
            {
                return None;
            }
            let &(pid, unit) = run.routes.get(&target)?;
            let (original, name) = self.studio.battery.tried.get(&pid)?;
            (*original == unit).then(|| (unit, name.clone()))
        }) else {
            return;
        };
        self.save_restore_settings(|book| {
            if let Some(saved) = book
                .get_mut(&unit.folder())
                .filter(|d| d.pid == unit.pid)
                .and_then(|d| d.profiles.get_mut(&name))
            {
                saved.dock_battery = false;
            }
        });
    }

    pub(in crate::ui) fn approved_dock_battery(&self, pid: u16) -> Option<(Unit, &str)> {
        if !dock::supported(pid) {
            return None;
        }
        let unit = self.hardware.arrival(pid)?;
        if unit.pid != pid
            || self.devices.reset_lighting.contains(&(pid, unit))
            || self.load_error.is_some()
            || !self.hardware.allows_lighting(pid)
            || self.catalog_preview(pid)
            || self.game_owns_profile(pid)
            || !self.hardware.dock_battery_available(pid)
            || !self
                .saved_settings(unit)
                .is_some_and(|s| s.dock_battery && !s.paused && s.slot.is_none())
        {
            return None;
        }
        Some((unit, self.battery_profile(unit)?))
    }

    pub(super) fn battery_due(&self, pid: u16) -> Option<(Unit, String)> {
        let (unit, name) = self.approved_dock_battery(pid)?;
        if self.import_modal() || self.edits_pending() || self.playing_on(Output::Product(pid)) {
            return None;
        }
        if self
            .studio
            .battery
            .tried
            .get(&pid)
            .is_some_and(|(u, n)| *u == unit && n == name)
        {
            return None;
        }
        Some((unit, name.to_owned()))
    }

    pub(super) fn resume_battery(&mut self, unit: Unit, name: String) {
        let pid = unit.pid;
        self.studio.battery.tried.insert(pid, (unit, name));
        // Restore only the live effect. Any brightness edit has its own
        // verified receipt and must not be inferred from this profile.
        if let Some(program) = self.dock_battery_program(pid, None) {
            self.run_port_lighting(Output::Product(pid), program);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::DOCK_PRO;
    use crate::worker::Inventory;
    const CHROMA: u16 = 0x7e;
    fn scan(dock: Unit) -> Inventory {
        let mut scan = Inventory {
            arrivals: [(dock.pid, dock)].into(),
            usb: vec![dock.pid],
            ..Default::default()
        };
        let mouse = if dock.pid == CHROMA {
            let mouse = Unit::new(0x7b, b"Viper Ultimate", 1);
            scan.arrivals.insert(mouse.pid, mouse);
            scan.usb.push(mouse.pid);
            mouse.pid
        } else {
            scan.radios.insert(0xab, dock.pid);
            0xab
        };
        scan.battery
            .insert(mouse, (72, crate::catalog::Charge::Known(false)));
        scan
    }
    fn selected(dock: Unit, dir: &tempfile::TempDir) -> App {
        let mut app = App::workspace(&Context::default());
        app.test_desktop(dir);
        let set = app.library.products.entry(dock.pid).or_default();
        let prefs = set.preferences.entry(set.selected.clone()).or_default();
        prefs.insert(
            preference_key("Lighting", "Effects", "Quick Effect"),
            Preference::Choice("Battery Level".into()),
        );
        app.hardware.refresh(Ok(scan(dock)), false);
        app
    }
    #[test]
    fn chroma_mouse_battery_age_follows_the_current_inventory_only() {
        let mut app = App::workspace(&Context::default());
        let dock = Unit::new(CHROMA, b"dock", 0);
        app.hardware.refresh(Ok(scan(dock)), true);
        assert!(app.hardware.battery_age(0x7b).is_some());
        assert!(app.hardware.dock_battery_available(CHROMA));
        let mut lost = scan(dock);
        lost.battery.clear();
        app.hardware.refresh(Ok(lost), false);
        assert!(app.hardware.battery_age(0x7b).is_none());
        assert!(!app.hardware.dock_battery_available(CHROMA));
        app.hardware.refresh(Ok(scan(dock)), false);
        app.hardware.refresh(Err("gone".into()), false);
        assert!(app.hardware.battery_age(0x7b).is_none());
        assert!(!app.hardware.dock_battery_available(CHROMA));
    }
    #[test]
    fn dock_battery_after_restart_requires_a_successful_start_on_this_port_and_profile() {
        for pid in [CHROMA, DOCK_PRO] {
            let dir = tempfile::tempdir().unwrap();
            let dock = Unit::new(pid, b"Original", 1);
            let mut app = selected(dock, &dir);
            assert_eq!(app.battery_profile(dock), Some("Default"), "{pid:04x}");
            assert!(app.battery_due(pid).is_none());
            let pending = Some((dock, String::from("Default")));
            app.studio.battery.pending = pending.clone();
            app.battery_result(false);
            assert!(app.saved_settings(dock).is_none());
            app.studio.battery.pending = pending.clone();
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"Other", 2));
            app.battery_result(true);
            assert!(app.saved_settings(dock).is_none());
            app.hardware.arrivals.insert(pid, dock);
            app.studio.battery.pending = pending;
            app.battery_result(true);
            assert!(app.saved_settings(dock).unwrap().dock_battery);
            assert!(app.battery_due(pid).is_none());
            let new = Unit::new(pid, b"Original", 3);
            let mut app = selected(new, &dir);
            assert_eq!(app.battery_due(pid), Some((new, "Default".into())));
            assert!(
                selected(Unit::new(pid, b"Other", 4), &dir)
                    .battery_due(pid)
                    .is_none()
            );
            app.hardware.lighting_disabled = true;
            assert!(app.battery_due(pid).is_none());
            app.hardware.lighting_disabled = false;
            let mut sleeping = scan(new);
            sleeping.battery.clear();
            app.hardware.refresh(Ok(sleeping), false);
            assert!(app.battery_due(pid).is_none());
            app.hardware.refresh(Ok(scan(new)), false);
            app.library.products.get_mut(&pid).unwrap().selected = "Other".into();
            assert!(app.battery_due(pid).is_none());
            app.library.products.get_mut(&pid).unwrap().selected = "Default".into();
            let (u, name) = app.battery_due(pid).unwrap();
            app.resume_battery(u, name);
            assert!(
                app.battery_due(pid).is_none(),
                "failed start must not busy loop"
            );
            app.studio.disconnected(pid);
            assert!(app.battery_due(pid).is_some());
            app.save_restore_settings(|book| {
                restore::entry(book, new, "Default".into(), None)
                    .unwrap()
                    .paused = true;
            });
            assert!(app.battery_due(pid).is_none());
        }
    }

    #[test]
    fn battery_approval_does_not_follow_ambiguous_devices_or_edited_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let dock = Unit::new(CHROMA, b"Dock", 1);
        let mut app = selected(dock, &dir);
        app.save_restore_settings(|book| {
            restore::entry(book, dock, "Default".into(), None)
                .unwrap()
                .dock_battery = true;
        });
        assert!(app.battery_due(CHROMA).is_some());
        let mut ambiguous = scan(dock);
        ambiguous
            .arrivals
            .insert(0x90, Unit::new(0x90, b"Another", 1));
        app.hardware.refresh(Ok(ambiguous), false);
        assert!(app.battery_due(CHROMA).is_none());
        app.hardware.refresh(Ok(scan(dock)), false);
        app.library
            .products
            .get_mut(&CHROMA)
            .unwrap()
            .preferences
            .clear();
        assert!(app.battery_due(CHROMA).is_none());
    }
}

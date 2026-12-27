//! Native tray entries use the same profile actions and device checks as the header.
use super::*;

impl App {
    pub(in crate::ui) fn tray_items(&self) -> Vec<crate::tray::Item> {
        use crate::tray::{Action, Item};
        let mut items = vec![];
        let choices = self.stored_choices();
        for pid in desktop::device_pids(&self.hardware) {
            let Some(p) = PRODUCTS.get(&pid) else {
                continue;
            };
            let mouse = matches!(pid, WIRED | DONGLE) && self.online;
            let charge = if mouse {
                self.snap.battery.map(|n| (n, self.snap.charging))
            } else {
                self.hardware.catalog_charge(pid)
            };
            let mut device = p.name.to_string();
            if let Some((_, number)) = self.devices.current {
                device.push_str(&format!(" ({number})"));
            }
            if let Some((level, charging)) = charge {
                device.push_str(&format!(" · {level}%"));
                if charging {
                    device.push_str(" · ");
                    device.push_str(tr("Charging"));
                }
            }
            let connection = if mouse {
                self.pid
            } else {
                self.hardware.radios.get(&pid).copied().unwrap_or(pid)
            };
            let row = Item {
                pid,
                connection,
                unit: self.devices.current.map(|(u, _)| u),
                device,
                title: tr("Open device").into(),
                checked: false,
                action: Action::Open,
            };
            items.push(row.clone());
            let live = self.switching.local.get(&if mouse { WIRED } else { pid });
            let active = if mouse {
                self.current_mouse_slot()
            } else {
                self.switching.identities.get(&pid).cloned()
            };
            for s in choices.iter().filter(|s| {
                s.pid == if mouse { self.pid } else { pid } && (s.model == WIRED) == mouse
            }) {
                items.push(Item {
                    title: s.name.clone(),
                    action: Action::Stored(s.slot.clone()),
                    checked: live.is_none()
                        && active.as_ref().is_some_and(|slot| s.slot.matches(slot)),
                    ..row.clone()
                });
            }
            let mut local = |name: &String| {
                items.push(Item {
                    title: trf!("{0} · Local", name),
                    action: Action::Local(name.clone()),
                    checked: live == Some(name),
                    ..row.clone()
                });
            };
            if mouse
                || (pid == DOCK
                    && self.online
                    && route(self.pid).paired().is_some()
                    && self.snap.complete(Section::Lights)
                    && !self.hardware.lighting_paused(route(self.pid).pid))
            {
                let target = if mouse { Target::Mouse } else { Target::Dock };
                for profile in self.library.profiles.iter().filter(|v| {
                    v.target == target
                        && !Profile::reserved_name(&v.name)
                        && (mouse || !v.lights.is_empty())
                        && (!mouse || !self.library.onboard.values().any(|s| s == &v.name))
                }) {
                    local(&profile.name);
                }
            } else if !p.dedicated()
                && self.local_controls(p)
                && let Some(set) = self.library.products.get(&p.model)
            {
                for name in set
                    .entries
                    .keys()
                    .filter(|n| self.catalog_selection(p, n).is_none())
                {
                    local(name);
                }
            }
        }
        items
    }

    pub(in crate::ui) fn show_tray_prompt(&self) {
        if (self.navigation_blocked()
            || self.confirmation.is_some()
            || self.desk.message.is_some()
            || self.assignment_pending())
            && let Some(tray) = &self.tray
        {
            tray.show();
        }
    }

    pub(in crate::ui) fn choose_tray_item(&mut self, choice: crate::tray::Item) {
        use crate::tray::Action;
        // Rebuild against the current workspace. Battery text and check marks
        // can change while the native menu is open. Identity must not.
        if !self
            .tray_items()
            .iter()
            .any(|r| r.same_device(&choice) && r.action == choice.action && r.title == choice.title)
        {
            self.info("The device or profile changed. Reopen the tray menu.");
            return;
        }
        let pid = choice.pid;
        if choice.action == Action::Open {
            match pid {
                WIRED | DONGLE => self.go(Screen::Customize),
                DOCK => self.go(Screen::Pairing),
                _ => self.open_product(pid),
            }
            return;
        }
        if self.pending.is_some()
            || self.edits_pending()
            || self.switching_busy()
            || self.assignment_pending()
            || self.confirmation.is_some()
            || self.onboard.is_some()
            || self.macro_update_open()
            || self.import_modal()
            || self.recorder.is_some()
            || self.profile_removal.is_some()
            || self.profile_name.is_some()
            || self.pair.busy()
            || self.updates.modal()
            || self.welcome.is_some()
            || self.load_error.is_some()
            || self.closing
            || self.exit_after_io
        {
            self.info("Finish the current edit or device operation before switching profiles.");
            return;
        }
        match choice.action {
            Action::Stored(key) => {
                let mouse = matches!(pid, WIRED | DONGLE);
                if let Some(s) = self.stored_choices().into_iter().find(|s| {
                    s.pid == if mouse { self.pid } else { pid }
                        && (s.model == WIRED) == mouse
                        && s.slot == key
                        && s.name == choice.title
                }) {
                    self.games.manual(s.model);
                    self.begin_switch(s);
                }
            }
            Action::Local(name) if matches!(pid, WIRED | DONGLE | DOCK) => {
                let target = if pid == DOCK {
                    Target::Dock
                } else {
                    Target::Mouse
                };
                if let Some(i) = self
                    .library
                    .profiles
                    .iter()
                    .position(|p| p.target == target && p.name == name)
                {
                    self.choose_profile_item(target, Some(i), false);
                }
            }
            Action::Local(name) => self.select_catalog_profile(&PRODUCTS[&pid], &name),
            Action::Open => unreachable!(),
        }
        self.switching.tray_request = self.pending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::Action;

    fn dock_with_local_mouse() -> App {
        let mut a = App::workspace(&Context::default());
        a.online = true;
        a.pid = DOCK;
        a.snap.slot = 1;
        a.hardware.connected.push(DOCK);
        a.hardware.paired_routes.insert(DOCK);
        a.library.profiles = vec![
            Profile {
                name: "Work".into(),
                ..Default::default()
            },
            Profile {
                name: "Play".into(),
                ..Default::default()
            },
            Profile {
                name: "Work".into(),
                target: Target::Dock,
                lights: [(DOCK_ZONE, Light::default())].into(),
                ..Default::default()
            },
        ];
        a.library.selected.insert(Target::Mouse, "Work".into());
        a.library.onboard.insert(1, "Play".into());
        a
    }
    #[test]
    fn tray_uses_the_paired_device_and_marks_a_local_selection_only_after_confirmation() {
        let mut app = dock_with_local_mouse();
        let items = app.tray_items();
        let mouse = items
            .iter()
            .find(|i| i.pid == WIRED && i.action == Action::Local("Work".into()))
            .unwrap();
        let dock = items
            .iter()
            .find(|i| i.pid == DOCK && i.action == mouse.action)
            .unwrap();
        assert_eq!(mouse.connection, DOCK);
        assert!(!dock.same_device(mouse));
        assert!(
            items
                .iter()
                .any(|i| i.checked && i.title == "Play" && matches!(i.action, Action::Stored(_)))
        );
        assert!(
            !items
                .iter()
                .any(|i| i.action == Action::Local("Play".into()))
        );
        let page = app.page;
        app.choose_profile_item(Target::Mouse, Some(0), true);
        assert!(app.preview_mouse && app.pending.is_none());
        let request = app.local_mouse_request("Work").unwrap();
        app.snap.battery = Some(74);
        app.choose_tray_item(mouse.clone());
        assert!(app.pending.is_some() && app.pending == app.switching.tray_request);
        assert!(app.confirmation.is_none() && !app.live_mouse());
        app.activated_mouse(request, app.snap.clone(), crate::worker::KeyRead::Unchanged);
        assert!(app.page == page && app.live_mouse());
        assert!(
            app.tray_items()
                .iter()
                .filter(|i| i.checked)
                .map(|i| (&i.action, i.pid))
                .eq([(&mouse.action, WIRED)])
        );
    }
    #[test]
    fn tray_skips_local_profiles_when_selection_can_only_load_an_editor() {
        let mut app = App::workspace(&Context::default());
        let p = &PRODUCTS[&0x203];
        app.hardware.discovered(Ok(vec![p.pid]));
        let name = app
            .library
            .products
            .entry(p.model)
            .or_default()
            .selected
            .clone();
        app.select_catalog_profile(p, &name);
        assert!(!app.live_catalog_profile(p.pid));
        assert!(
            app.tray_items()
                .iter()
                .any(|item| item.pid == p.pid && item.action == Action::Open)
        );
        assert!(
            !app.tray_items()
                .iter()
                .any(|item| matches!(item.action, Action::Local(_)))
        );
    }
    #[test]
    fn stale_menu_or_changed_keys_cannot_authorize_a_switch() {
        let mut app = dock_with_local_mouse();
        let mouse = app
            .tray_items()
            .into_iter()
            .find(|i| i.pid == WIRED && matches!(i.action, Action::Local(_)))
            .unwrap();
        let ticket = app.local_mouse_request("Work").unwrap();
        app.library.profiles[0]
            .maps
            .insert(52, Binding::new(ActionKind::DoubleClick));
        app.send(Job::Activate(Box::new(ticket), true));
        assert!(app.pending.is_none() && app.desk.message.is_some());
        app.desk.message = None;
        app.pid = WIRED;
        app.choose_tray_item(mouse);
        assert!(app.pending.is_none() && app.desk.message.is_some());
    }
}

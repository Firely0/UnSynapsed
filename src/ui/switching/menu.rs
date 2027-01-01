//! Native tray entries use the same profile actions and device checks as the header.
use super::*;

impl App {
    pub(in crate::ui) fn tray_items(&self) -> Vec<crate::tray::Item> {
        use crate::tray::{Action, Item};
        let mut items = vec![];
        if self
            .app_audio
            .contains_key(&crate::catalog::levels::Flow::Capture)
        {
            items.push(Item {
                device: String::new(),
                pid: 0,
                connection: 0,
                unit: None,
                arrival: None,
                child: None,
                generation: 0,
                title: tr("Stop app mic").into(),
                checked: false,
                action: Action::StopAppMic,
            });
        }
        if self.stopped || self.hardware.inventory_failed() {
            return items;
        }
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
                if let Some(label) = charging.label() {
                    device.push_str(" · ");
                    device.push_str(tr(label));
                }
            }
            let (connection, radio) = if mouse {
                let route = route(self.pid);
                if route.paired().is_some() && !self.hardware.paired_routes.contains(&route.id) {
                    continue;
                }
                (route.pid, route.paired())
            } else if let Some(route) = self.hardware.dock_route(pid) {
                (route.pid, route.paired())
            } else {
                (pid, None)
            };
            let receiver = self.hardware.radios.get(&connection).copied();
            let port = receiver.unwrap_or(connection);
            let Some(&arrival) = self.hardware.arrivals.get(&port) else {
                continue;
            };
            let unit = self.devices.current.map(|(u, _)| u);
            if arrival.pid != port || unit.is_some_and(|u| u != arrival) {
                continue;
            }
            let child = if let Some(id) = radio.or(receiver.map(|_| connection)) {
                let Some(&slots) = self.hardware.receiver_slots.get(&port) else {
                    continue;
                };
                if slots.receiver != port || slots.status(id) != crate::pairing::Status::Awake {
                    continue;
                }
                Some((id, slots))
            } else {
                None
            };
            let row = Item {
                pid,
                connection,
                unit,
                arrival: Some(arrival),
                child,
                generation: self.hardware.tray_generation,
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
                    title: s.stored_label(),
                    action: Action::Stored(s.slot.clone()),
                    checked: live.is_none()
                        && active.as_ref().is_some_and(|slot| s.slot.matches(slot)),
                    ..row.clone()
                });
            }
            // A native popup keeps its own copy while the editor and
            // library can change. Pin the row to the profile it displayed,
            // including the cached revisions of its referenced macros.
            let mut local = |name: &String, revision: Option<[u8; 32]>| {
                let Some(revision) = revision else { return };
                items.push(Item {
                    title: trf!("{0} · Local", name),
                    action: Action::Local {
                        name: name.clone(),
                        revision,
                    },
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
                    let macros: Vec<_> = profile
                        .local_names()
                        .map(|name| self.tray_macro_revision(name))
                        .collect();
                    local(&profile.name, resume::stamp(&(profile, &active, macros)));
                }
            } else if !p.dedicated()
                && self.local_controls(p)
                && let Some(set) = self.library.products.get(&p.model)
            {
                for (name, layers) in &set.entries {
                    if self.catalog_selection(p, name).is_some() {
                        continue;
                    }
                    let macros: Vec<_> = layers
                        .iter()
                        .flat_map(|layer| layer.values())
                        .filter(|a| a.binding.kind.is_macro())
                        .filter_map(|a| a.name.as_ref())
                        .map(|name| self.tray_macro_revision(name))
                        .collect();
                    local(
                        name,
                        resume::stamp(&(
                            layers,
                            set.preferences.get(name),
                            set.settings.get(name),
                            set.stage_options.get(name),
                            self.local_approvals().get(&pid),
                            self.hardware.plates.get(&pid),
                            self.active_catalog_slot(pid),
                            &active,
                            macros,
                        )),
                    );
                }
            }
        }
        items
    }

    pub(in crate::ui) fn show_tray_prompt(&self) {
        if (self.modal_input_blocked() || self.assignment_pending())
            && let Some(tray) = &self.tray
        {
            tray.show();
        }
    }

    pub(in crate::ui) fn current_tray_item(&self, choice: &crate::tray::Item) -> bool {
        self.tray_items().iter().any(|r| r.same_choice(choice))
    }

    pub(in crate::ui) fn choose_tray_item(&mut self, choice: crate::tray::Item) {
        use crate::tray::Action;
        if choice.action == Action::StopAppMic {
            self.close_app_mic(false);
            return;
        }
        if self.modal_input_blocked() {
            return;
        }
        if !self.current_tray_item(&choice) {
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
            || self.pair.busy()
            || self.load_error.is_some()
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
                        && s.stored_label() == choice.title
                }) {
                    self.games.manual(s.model);
                    self.begin_switch(s);
                }
            }
            Action::Local { name, .. } if matches!(pid, WIRED | DONGLE | DOCK) => {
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
            Action::Local { name, .. } => self.select_catalog_profile(&PRODUCTS[&pid], &name),
            Action::Open | Action::StopAppMic => unreachable!(),
        }
        self.switching.tray_request = self.pending;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::Action;

    fn dock_with_local_mouse() -> (App, crate::worker::script::Script) {
        let (mut a, script) = App::scripted(&Context::default());
        a.online = true;
        a.pid = DOCK;
        a.snap.slot = 1;
        a.hardware.connected.push(DOCK);
        a.hardware
            .arrivals
            .insert(DOCK, crate::catalog::units::Unit::new(DOCK, b"dock", 1));
        let mut dock = unsynapsed_engine::simulation::dock([2, 1, 0, DONGLE as u8, 0, 255, 255]);
        a.hardware
            .receiver_slots
            .insert(DOCK, crate::pairing::Inventory::read(&mut dock).unwrap());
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
        (a, script)
    }
    #[test]
    fn tray_uses_the_paired_device_and_marks_a_local_selection_only_after_confirmation() {
        let (mut app, _script) = dock_with_local_mouse();
        let items = app.tray_items();
        let mouse = items
            .iter()
            .find(|i| {
                i.pid == WIRED && matches!(&i.action, Action::Local { name, .. } if name == "Work")
            })
            .unwrap();
        let dock = items
            .iter()
            .find(|i| {
                i.pid == DOCK && matches!(&i.action, Action::Local { name, .. } if name == "Work")
            })
            .unwrap();
        assert_eq!(mouse.connection, DOCK);
        assert!(!dock.same_device(mouse));
        assert!(items.iter().any(|i| i.checked
            && i.title == trf!("Slot {0} · {1}", 1, "Play")
            && matches!(i.action, Action::Stored(_))));
        assert!(
            !items
                .iter()
                .any(|i| matches!(&i.action, Action::Local { name, .. } if name == "Play"))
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
        let (mut app, _script) = App::scripted(&Context::default());
        let p = &PRODUCTS[&0x203];
        app.hardware.discovered(Ok(vec![p.pid]));
        app.hardware.arrivals.insert(
            p.pid,
            crate::catalog::units::Unit::new(p.pid, b"keyboard", 1),
        );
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
                .any(|item| matches!(item.action, Action::Local { .. }))
        );
    }
    #[test]
    fn stale_menu_or_changed_keys_cannot_authorize_a_switch() {
        let (mut app, script) = dock_with_local_mouse();
        let mouse = app
            .tray_items()
            .into_iter()
            .find(|i| i.pid == WIRED && matches!(i.action, Action::Local { .. }))
            .unwrap();
        let ticket = app.local_mouse_request("Work").unwrap();
        app.library.profiles[0]
            .maps
            .insert(52, Binding::new(ActionKind::DoubleClick));
        app.send(Job::Activate(Box::new(ticket), true));
        assert!(app.pending.is_none() && app.desk.message.is_some());
        app.desk.message = None;
        app.choose_tray_item(mouse.clone());
        assert!(app.pending.is_none() && app.desk.message.is_some());
        assert!(script.next_request().is_none());
        app.desk.message = None;
        app.library.profiles[0].maps.clear();
        assert!(app.current_tray_item(&mouse));
        app.pid = WIRED;
        app.choose_tray_item(mouse);
        assert!(app.pending.is_none() && app.desk.message.is_some());
    }

    #[test]
    fn tray_mouse_rows_follow_nested_onboard_only_macros() {
        let (mut app, script) = dock_with_local_mouse();
        let work = &mut app.library.profiles[0];
        work.maps.insert(
            52,
            Binding {
                value: 0,
                ..Binding::new(ActionKind::MacroRepeat)
            },
        );
        work.macro_names.insert(52, "Move".into());
        app.library.macros = vec![
            Sequence {
                name: "Move".into(),
                steps: vec![Step::Macro("Delta".into())],
            },
            Sequence {
                name: "Delta".into(),
                steps: vec![Step::MouseDelta(100, 0)],
            },
        ];
        let ticket = app.local_mouse_request("Work").unwrap();
        let row = app
            .tray_items()
            .into_iter()
            .find(|i| i.pid == WIRED && matches!(i.action, Action::Local { .. }))
            .unwrap();
        assert!(app.current_tray_item(&row));
        assert!(!app.allows_desktop_macro("Move"));
        app.library.macros.push(Sequence {
            name: "Unrelated".into(),
            steps: vec![Step::MouseDelta(5, 0)],
        });
        app.macro_library_changed();
        assert!(app.current_tray_item(&row));
        app.library.macros[1].steps = vec![Step::MouseDelta(200, 0)];
        app.macro_library_changed();
        assert!(app.local_mouse_request("Work").is_ok());
        assert!(!app.current_activation(&ticket));
        assert!(!app.current_tray_item(&row));
        app.choose_tray_item(row);
        assert!(script.next_request().is_none());
    }

    #[test]
    fn a_tray_row_expires_when_the_catalog_profile_macro_changes() {
        let (mut app, _script) = App::scripted(&Context::default());
        let p = &PRODUCTS[&0xc4];
        app.hardware.discovered(Ok(vec![p.pid]));
        app.hardware
            .arrivals
            .insert(p.pid, crate::catalog::units::Unit::new(p.pid, b"mouse", 1));
        app.library.macros.push(Sequence {
            name: "Tap".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
        let set = app.library.products.entry(p.model).or_default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            "Button4".into(),
            crate::product::Assignment {
                binding: Binding {
                    value: 0,
                    ..Binding::new(ActionKind::MacroRepeat)
                },
                name: Some("Tap".into()),
            },
        );
        let row = app
            .tray_items()
            .into_iter()
            .find(|i| matches!(i.action, Action::Local { .. }))
            .unwrap();
        assert!(app.current_tray_item(&row));
        app.library.macros[0].steps = vec![Step::Down(5), Step::Up(5)];
        app.macro_library_changed();
        assert!(!app.current_tray_item(&row));
    }

    #[test]
    fn an_observed_disconnect_expires_a_tray_item_even_with_a_stable_paired_id() {
        use crate::catalog::units::Unit;
        let pid = NAGA_BLE;
        let (mut app, _script) = App::scripted(&Context::default());
        let scan = crate::worker::Inventory {
            usb: vec![pid],
            arrivals: [(pid, Unit::paired(pid, b"paired"))].into(),
            ..Default::default()
        };
        app.hardware.refresh(Ok(scan.clone()), false);
        let item = app
            .tray_items()
            .into_iter()
            .find(|r| r.action == Action::Open)
            .unwrap();
        app.hardware.refresh(Ok(scan.clone()), false);
        assert!(app.current_tray_item(&item));
        app.hardware.refresh(Ok(Default::default()), false);
        app.hardware.refresh(Ok(scan), false);
        assert!(!app.current_tray_item(&item));
    }

    #[test]
    fn tray_requires_the_original_receiver_and_awake_child_in_the_same_slot() {
        let (mut app, script) = dock_with_local_mouse();
        let mouse = app
            .tray_items()
            .into_iter()
            .find(|i| {
                i.pid == WIRED && matches!(&i.action, Action::Local { name, .. } if name == "Work")
            })
            .unwrap();
        assert_eq!(mouse.child.unwrap().0, DONGLE);
        for slots in [
            [2, 0, 0, 0xe8, 0, 255, 255],
            [2, 0, 255, 255, 1, 0, 0xe8],
            [2, 1, 0, 0xe3, 0, 255, 255],
        ] {
            let mut dock = unsynapsed_engine::simulation::dock(slots);
            app.hardware
                .receiver_slots
                .insert(DOCK, crate::pairing::Inventory::read(&mut dock).unwrap());
            app.choose_tray_item(mouse.clone());
            assert_eq!(
                app.desk.message.take().as_deref(),
                Some("The device or profile changed. Reopen the tray menu.")
            );
            assert!(script.next_request().is_none());
        }
        app.hardware.receiver_slots.clear();
        assert!(!app.current_tray_item(&mouse));
    }
}

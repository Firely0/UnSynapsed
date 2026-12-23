//! A dial preset is part of an onboard save. Software playback is a
//! separate session. Saving starts replacement, with a manual diagnostic mode.
mod automatic;
use super::*;
use crate::catalog::onboard::{Request, cooling, joystick, local, pod};
use inputs::Route;

pub(super) fn windows_filter_hint(ui: &mut Ui, route: Route, pid: u16) {
    if cfg!(windows) && route.windows_filter(pid) {
        caption(
            ui,
            "Replacing the original action needs a device filter. See Local playback → Check Windows support.",
        );
    }
}

impl App {
    pub(super) fn edit_special(&mut self, ctx: &Context, p: &Product, b: &Input) {
        let Some(route) = inputs::route(p, b) else {
            self.product.editing = None;
            return;
        };
        let set = self.library.products.get(&p.model);
        let original_mode = self.local_stick_mode(p);
        let mut eight = original_mode;
        let mut direction = None;
        let layer = self.product.layer;
        let old = set.and_then(|s| s.entries[&s.selected][layer].get(&b.id));
        let current = set.and_then(|s| inputs::preset(p, s));
        let draft = self.product.dial_draft.get_or_insert(current);
        let mut save = false;
        let mut clear = false;
        let model = knob::model(p.model).filter(|_| route == Route::Paired);
        let dialog = Modal::new(Id::new("special-input")).show(ctx, |ui| {
            ui.set_width(420.);
            heading(ui, if model.is_some() { "Command dial" } else { &b.label });
            ui.label(route.description());
            windows_filter_hint(ui, route, p.pid);
            if route == Route::StickGroup {
                direction_choice(ui, &mut eight);
                for (i, key) in p.layout().buttons.iter().enumerate() {
                    if inputs::route(p, key) != Some(Route::Stick(eight)) || !key.assignment_allowed(p) {
                        continue;
                    }
                    let current = set.and_then(|s| s.entries[&s.selected][0].get(&key.id));
                    if ui.button(current.map_or_else(|| key.label.clone(), |a| format!("{} → {}", key.label, a.label()))).clicked() {
                        direction = Some((i, current.cloned().unwrap_or_default()));
                    }
                }
            }
            if route.local() {
                caption(ui, "Switch to Standard to assign this control for local playback.");
            }
            if let Some(m) = model {
                caption(ui, "This preset covers both layers. Use Onboard profiles to save it to the device.");
                ui.radio_value(draft, None, "Keep the device's current mode");
                for (i, &name) in m.modes.iter().enumerate() {
                    ui.radio_value(draft, Some(i as u8), name);
                }
                save = primary(ui, "Save locally", *draft != current);
            }
            if let Some(a) = old {
                ui.separator();
                caption(ui, format!("Previous local assignment · {} → {}. Excluded from storage.", b.label, a.label()));
                clear = ui.button("Clear local assignment").clicked();
            }
            ui.separator();
            command(ui, "Close").clicked()
        });
        if let Some((index, assignment)) = direction {
            self.product.layer = 0;
            self.product.start_assignment(index);
            self.product.draft = assignment;
        } else if clear || save {
            let mut next = self.library.clone();
            let set = next.products.entry(p.model).or_default();
            if clear {
                set.entries.get_mut(&set.selected).unwrap()[layer].remove(&b.id);
            } else if let Some(m) = model {
                inputs::set_preset(set, draft.map(|i| m.modes[i as usize]));
            }
            if self.update_library(next) {
                self.product.editing = None;
            }
        } else if eight != original_mode {
            self.save_stick_mode(p, eight);
        } else if dialog.inner || dialog.should_close() {
            self.product.editing = None;
        }
    }

    pub(in crate::ui) fn stop_playback(&mut self, pid: u16) -> bool {
        if let Some(mut session) = self.playback.remove(&pid)
            && let Err(e) = session.stop()
        {
            self.playback_failed(pid, format!("{e:#}"));
            self.info(format!("{} · {e:#}", PRODUCTS[&pid].name));
            return false;
        }
        true
    }

    pub(in crate::ui) fn poll_playback(&mut self, ctx: &Context) {
        if self.playback.is_empty() && self.local_approvals().is_empty() {
            return;
        }
        let mut errors = Vec::new();
        let mut failures = Vec::new();
        let mut sessions = std::mem::take(&mut self.playback);
        sessions.retain(|pid, session| {
            if self.closing
                || self.stopped
                || self.recorder.is_some()
                || !session.current(&self.library)
                || (session.automatic()
                    && (self.editor.game_take.is_some()
                        || self.catalog_inactive(*pid, false)
                        || self.foreground_inputs(*pid)
                        || self.local_approvals().get(pid).is_none_or(|a| a.paused)))
                || !self.hardware.connected.contains(pid)
                || self.hardware.radios.contains_key(pid)
            {
                if let Err(e) = session.stop() {
                    failures.push((*pid, format!("{e:#}")));
                    errors.push(format!("{} · {e:#}", PRODUCTS[pid].name));
                }
                return false;
            }
            if let Some(e) = session.error() {
                if session.automatic() {
                    failures.push((*pid, e.clone()));
                    errors.push(format!(
                        "{} · Assignments saved. Local playback stopped. {e}",
                        PRODUCTS[pid].name
                    ));
                } else {
                    errors.push(format!("{} · {e}", PRODUCTS[pid].name));
                }
                return false;
            }
            true
        });
        self.playback = sessions;
        for (pid, msg) in failures {
            self.playback_failed(pid, msg);
        }
        self.restore_playback(&mut errors);
        if !errors.is_empty() {
            self.info(errors.join("\n"));
        }
        if !self.playback.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(180));
        }
    }

    pub(super) fn special_inputs(&mut self, ui: &mut Ui, p: &Product) {
        let buttons = &p.layout().buttons;
        if !buttons
            .iter()
            .any(|b| inputs::route(p, b).is_some_and(Route::local))
        {
            return;
        }
        ui.add_space(8.);
        let mut content = |ui: &mut Ui| {
            if let Some(ids) = inputs::volume_wheel(p) {
                let custom = self.library.products.get(&p.model).is_some_and(|set| {
                    ids.iter()
                        .any(|&id| set.entries[&set.selected][0].contains_key(id))
                });
                let inspect = crate::catalog::onboard::spec(p.pid).is_some_and(|s| s.slots > 1)
                    && self.hardware.connected.contains(&p.pid);
                ui.horizontal_wrapped(|ui| {
                    overline(ui, "Volume wheel");
                    if custom {
                        if ui.add_enabled(self.pending.is_none(), Button::new("Restore volume"))
                            .on_hover_text("Clear both Standard wheel directions in this profile. Keep the center click and other assignments.")
                            .clicked()
                        {
                            let mut next = self.library.clone();
                            clear_wheel(next.products.get_mut(&p.model).unwrap(), ids);
                            if self.update_library(next) {
                                self.saved_local_inputs(p, &ids);
                            }
                        }
                    } else {
                        caption(ui, "No local overrides");
                    }
                    if inspect && ui.add_enabled(
                        !self.stopped && self.pending.is_none() && !self.playback.contains_key(&p.pid),
                        Button::new("Check keyboard mode"),
                    ).on_hover_text("If the wheel scrolls instead of adjusting volume, close Synapse and check the active onboard profile.").clicked() {
                        self.open_catalog_memory(p);
                    }
                });
                ui.separator();
            }
            if let Some(m) = knob::model(p.model) {
                let mode = self
                    .library
                    .products
                    .get(&p.model)
                    .and_then(|s| inputs::preset(p, s));
                let label = mode.map_or("Keep current mode", |id| m.modes[id as usize]);
                ui.horizontal_wrapped(|ui| {
                    overline(ui, "Command dial");
                    if ui.button(label).clicked()
                        && let Some(index) = buttons.iter().position(|b| b.id == m.inputs[0])
                    {
                        self.product.start_assignment(index);
                    }
                    caption(ui, "Both directions · Onboard profiles");
                });
                ui.separator();
            }
            let running = self.playback.contains_key(&p.pid);
            let title = match self.playback.get(&p.pid) {
                Some(s) if s.playing() => "Local playback · On",
                Some(s) if s.identifying() => "Local playback · Turn the wheel once",
                Some(s) if s.automatic() || s.armed() != 0 => "Local playback · Starting",
                Some(s) if s.replacing() != 0 => "Local playback · Testing replacement",
                Some(_) => "Local playback · Testing inputs",
                None if self.playback_error(p).is_some() => "Local playback · Inactive",
                None if self.local_approvals().get(&p.pid).is_some_and(|a| a.paused) => {
                    "Local playback · Paused"
                }
                None => "Local playback",
            };
            let panel = CollapsingHeader::new(title)
                .id_salt(("local-inputs", p.pid, running))
                .default_open(running);
            panel.show(ui, |ui| self.playback_panel(ui, p));
        };
        if p.model == 0x02B3 {
            content(ui);
        } else {
            card(ui, content);
        }
    }

    fn playback_panel(&mut self, ui: &mut Ui, p: &Product) {
        // A shared receiver identifies the child for control requests but
        // its mouse input collection may belong to an entirely different
        // device. Never capture it as the keyboard's physical wheel.
        if self.hardware.radios.contains_key(&p.pid) {
            caption(
                ui,
                "Native controls work through the shared receiver. For local playback, use a USB cable or the device’s original receiver.",
            );
            return;
        }
        let session = self.playback.get(&p.pid);
        if session.is_none_or(|s| s.automatic())
            && !self.foreground_inputs(p.pid)
            && has_cardinal_stick(p)
        {
            caption(
                ui,
                "4-way holds two direction keys together on diagonals. 8-way assigns each diagonal separately.",
            );
            let mut apply = false;
            ui.menu_button("Set up WASD…", |ui| {
                ui.set_max_width(330.);
                ui.label("Replace the four Standard thumbstick directions in this profile and use 4-way mode? Your separate 8-way assignments stay saved.");
                ui.label("Up → W   Left → A   Down → S   Right → D");
                caption(ui, "Up + Right holds W + D. Keep UnSynapsed running for local playback.");
                if ui.button("Save WASD locally").clicked() {
                    apply = true;
                    ui.close();
                }
            });
            if apply {
                let mut next = self.library.clone();
                assign_wasd(next.products.entry(p.model).or_default());
                if self.update_library(next) {
                    self.saved_local_inputs(p, &WASD.map(|(id, _)| id));
                }
                return;
            }
        }
        if self.playback.get(&p.pid).is_some_and(|s| s.automatic()) {
            self.local_assignment_picker(ui, p, self.local_stick_mode(p));
        }
        if self.automatic_panel(ui, p) {
            return;
        }
        if !self.playback.contains_key(&p.pid) && self.foreground_inputs(p.pid) {
            caption(
                ui,
                "The active game is using these inputs. Automatic playback resumes when it releases them.",
            );
            return;
        }
        caption(
            ui,
            "Save a Standard assignment to start playback automatically. Test inputs is optional and only applies to the current session.",
        );
        if let Some(s) = self.playback.get_mut(&p.pid) {
            let mut stop = false;
            let armed = s.armed();
            let replacing = s.replacing();
            let wheels = s.wheels();
            let keyed = s.checked & !wheels != 0;
            if armed == 0 && replacing == 0 {
                ui.label(if p.pid == pod::PID {
                    "Testing switches the entire pod to local playback. All listed gestures must pass together. Wait for the test before using them."
                } else if wheels == 0 {
                    "Choose the controls to replace. Wait for the replacement test before pressing them."
                } else if wheels.count_ones() as usize == s.rules.len() {
                    "Turn each direction once to identify it, then select the ones to replace. Normal actions still work during this first test."
                } else {
                    "Select special keys without pressing them. Turn a wheel direction once to identify it before selecting it."
                });
            } else if armed == 0 && s.isolated() {
                ui.label(if p.pid == pod::PID {
                    "Try each gesture within one minute. Volume, mute and track playback should stay unchanged during this test."
                } else if p.family == "Keypad" {
                    "Test each selected control. Release buttons and center the stick. Check that the original actions have stopped. The test lasts one minute."
                } else if keyed {
                    "Press and release each selected key and turn any selected wheel directions. Check for unwanted actions. The test lasts one minute."
                } else {
                    "Turn each selected direction again. Check that volume and scrolling stay put. The test lasts one minute."
                });
            } else if armed == 0 {
                caption(ui, "Setting up replacement…");
            }
            if p.family == "Keypad" {
                caption(
                    ui,
                    if s.eight {
                        "8-way thumbstick"
                    } else {
                        "4-way thumbstick"
                    },
                );
            }
            let seen = s.seen();
            if armed == 0
                && replacing == 0
                && s.defaults != 0
                && !s.keep_native
                && p.pid != pod::PID
            {
                caption(
                    ui,
                    "Default directions send navigation keys. Uncheck a direction to leave it inactive.",
                );
            }
            for (i, rule) in s.rules.iter().enumerate() {
                let bit = 1 << i;
                if s.keep_native && s.defaults & bit != 0 {
                    continue;
                }
                if armed == 0 && replacing == 0 {
                    ui.horizontal_wrapped(|ui| {
                        let detected = seen & bit != 0;
                        let ready = detected || wheels & bit == 0;
                        let mut selected = s.checked & bit != 0;
                        if ui
                            .add_enabled(
                                ready && p.pid != pod::PID,
                                Checkbox::new(&mut selected, &rule.label),
                            )
                            .changed()
                        {
                            s.checked ^= bit;
                        }
                        if detected {
                            ui.colored_label(GREEN, "Detected");
                        } else if !ready || s.keep_native {
                            caption(ui, "Waiting for input");
                        }
                    });
                } else if armed == 0 && replacing & bit != 0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&rule.label);
                        if s.verified() & bit != 0 {
                            ui.colored_label(
                                GREEN,
                                if wheels & bit != 0 {
                                    "Intercepted"
                                } else {
                                    "Signal verified"
                                },
                            );
                        } else {
                            caption(
                                ui,
                                if p.pid == pod::PID {
                                    "Waiting for gesture"
                                } else if wheels & bit != 0 {
                                    "Waiting for turn"
                                } else {
                                    "Waiting for press and release"
                                },
                            );
                        }
                    });
                } else if armed & bit != 0 || (armed == 0 && s.checked & bit != 0) {
                    ui.colored_label(GREEN, &rule.label);
                }
            }
            if armed == 0 && replacing == 0 && s.checked != 0 {
                if s.permits_native() {
                    if ui
                        .checkbox(&mut s.keep_native, "Keep original actions too")
                        .changed()
                        && s.keep_native
                    {
                        s.checked &= !s.defaults;
                    }
                } else {
                    s.keep_native = false;
                }
                if s.keep_native {
                    caption(
                        ui,
                        "Press and release each selected control to test it. Its normal action can also run during playback.",
                    );
                } else if p.pid == joystick::PID {
                    caption(
                        ui,
                        "Testing temporarily replaces analog joystick output with digital directions. Cancel or stop to restore the previous mode.",
                    );
                } else if p.family == "Keypad" {
                    caption(
                        ui,
                        "Release all keypad buttons and center the thumbstick. Selecting a direction replaces the entire stick.",
                    );
                } else if crate::catalog::onboard::keypad::side(p.pid) {
                    caption(
                        ui,
                        "Release the side buttons first. During the test, the selected buttons should no longer type numbers or symbols.",
                    );
                } else if p.pid == pod::PID {
                    caption(
                        ui,
                        "Source gestures run only if assigned. Stop playback to restore the previous mode.",
                    );
                } else if p.pid == cooling::PID {
                    caption(
                        ui,
                        "Tap each selected button. Only short presses are remapped. Stop playback to restore the original button modes.",
                    );
                } else if s.needs_mode() {
                    caption(
                        ui,
                        if p.family == "Laptop" {
                            "Testing temporarily puts the built-in keyboard in software mode. Check the other function keys too. Cancel or stop playback to restore the original mode."
                        } else if matches!(p.pid, 0x0f59 | 0x0f5c) {
                            "This button sends the same press for a tap and a hold. The assignment replaces both while playback is active."
                        } else {
                            "Testing uses software mode on this device. Other onboard assignments may pause until you cancel or stop playback."
                        },
                    );
                }
            } else if armed == 0 && keyed && replacing != 0 && s.verified() == replacing {
                ui.checkbox(
                    &mut s.checked_native,
                    "I checked that the original actions stayed off",
                );
            } else if s.playing() {
                caption(
                    ui,
                    if s.keep_native {
                        "Original actions can still run."
                    } else {
                        "Replacing selected controls on this device."
                    },
                );
            }
            ui.horizontal_wrapped(|ui| {
                if armed == 0 {
                    if replacing == 0 && !s.keep_native {
                        if primary(
                            ui,
                            "Test replacement",
                            self.pending.is_none() && s.ready_to_test(),
                        ) {
                            s.test_replacement();
                        }
                    } else if primary(ui, "Enable selected", s.ready_to_enable()) {
                        s.enable(s.checked);
                    }
                }
                stop = ui
                    .button(if armed == 0 {
                        "Cancel test"
                    } else {
                        "Stop playback"
                    })
                    .clicked();
            });
            if stop {
                self.stop_playback(p.pid);
            }
            return;
        }
        if p.pid == joystick::PID {
            self.stick_controls(ui, p);
        }
        let saved = self.local_stick_mode(p);
        let mut eight = saved;
        if p.family == "Keypad" {
            direction_choice(ui, &mut eight);
            if eight != saved && !self.save_stick_mode(p, eight) {
                eight = saved;
            }
        }
        let ready =
            local::supported(p.pid) && !self.stopped && self.hardware.connected.contains(&p.pid);
        #[cfg(windows)]
        if ready
            && p.layout()
                .buttons
                .iter()
                .any(|b| inputs::route(p, b).is_some_and(|r| r.windows_filter(p.pid)))
            && ui
                .add_enabled(self.pending.is_none(), Button::new("Check Windows support"))
                .clicked()
        {
            self.send(Job::InputSupport(p.pid));
        }
        self.local_assignment_picker(ui, p, eight);
        let (rules, warnings, _) = local::playback_rules(p, &self.library, eight);
        for rule in &rules {
            ui.label(&rule.label);
        }
        for msg in warnings {
            caption(ui, msg);
        }
        if rules.is_empty() {
            caption(
                ui,
                "Choose a control above and save a local assignment first.",
            );
            return;
        }
        if !ready {
            caption(
                ui,
                if p.pid == pod::PID {
                    "Connect the Pod in system settings and scan paired Bluetooth devices to test."
                } else {
                    "Connect the device by USB or its receiver to test."
                },
            );
        }
        if primary(ui, "Test inputs", ready) {
            match local::Session::start(p.pid, &self.library, eight, self.worker.input_mode()) {
                Ok(s) => {
                    self.playback.insert(p.pid, s);
                }
                Err(e) => self.info(format!("{e:#}")),
            }
        }
    }

    fn local_assignment_picker(&mut self, ui: &mut Ui, p: &Product, eight: bool) {
        let entries = self
            .library
            .products
            .get(&p.model)
            .map(|s| &s.entries[&s.selected][0]);
        ComboBox::from_id_salt(("local-assign", p.pid))
            .selected_text("Assign a control…")
            .width(300.)
            .show_ui(ui, |ui| {
                for (index, b) in p.layout().buttons.iter().enumerate() {
                    let Some(route) = inputs::route(p, b).filter(|r| r.local()) else {
                        continue;
                    };
                    if !b.assignment_allowed(p)
                        || matches!(route, Route::Stick(mode) if mode != eight)
                    {
                        continue;
                    }
                    let current = entries.and_then(|map| map.get(&b.id));
                    let pad = super::analog::saved(&self.library, p, b);
                    if ui
                        .selectable_label(current.is_some() || pad.is_some(), &b.label)
                        .clicked()
                    {
                        self.product.layer = 0;
                        self.product.start_assignment(index);
                        self.product.draft = current.cloned().unwrap_or_default();
                        self.product.pad = pad;
                    }
                }
            });
    }

    fn local_stick_mode(&self, p: &Product) -> bool {
        self.library
            .products
            .get(&p.model)
            .and_then(|s| inputs::stick_preference(p, s))
            .unwrap_or_else(|| self.product.joystick.is_some_and(|s| s.mode() == Some(2)))
    }

    fn save_stick_mode(&mut self, p: &Product, eight: bool) -> bool {
        let mut next = self.library.clone();
        inputs::set_stick_preference(next.products.entry(p.model).or_default(), eight);
        self.update_library(next)
    }

    fn stick_controls(&mut self, ui: &mut Ui, p: &Product) {
        let ready =
            self.hardware.connected.contains(&p.pid) && !self.stopped && self.pending.is_none();
        ui.horizontal_wrapped(|ui| {
            overline(ui, "Thumbstick");
            if ui
                .add_enabled(ready, Button::new("Read device mode"))
                .clicked()
            {
                self.product.joystick = None;
                self.send(Job::Memory(Request::Thumbstick(p.pid, None)));
            }
            if let Some(state) = self.product.joystick {
                ui.label(format!("Device · {}", state.label()));
            }
        });
        if let Some(state) = self.product.joystick {
            ui.horizontal_wrapped(|ui| {
                for (i, name) in ["Analog", "4-way", "8-way"].iter().enumerate() {
                    ui.radio_value(&mut self.product.joystick_mode, Some(i as u8), *name);
                }
            });
            if let Some(mode) = self.product.joystick_mode
                && state.mode() != Some(mode)
            {
                caption(
                    ui,
                    "Changes the keypad's report mode and runtime mapping in profile 1. Digital directions require local playback. Select Analog to restore joystick output.",
                );
                if primary(ui, "Change device mode", ready) {
                    self.product.joystick = None;
                    self.send(Job::Memory(Request::Thumbstick(p.pid, Some((state, mode)))));
                }
            }
        }
    }
}

fn direction_choice(ui: &mut Ui, eight: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Thumbstick directions");
        ui.radio_value(eight, false, "4-way");
        ui.radio_value(eight, true, "8-way");
    });
}

// USB keyboard usages. The normal four-way decoder holds both axes and
// releases only the one that returned to center.
const WASD: [(&str, u16); 4] = [
    ("KEY_UP_ARROW", 0x1a),
    ("KEY_LEFT_ARROW", 0x04),
    ("KEY_DOWN_ARROW", 0x16),
    ("KEY_RIGHT_ARROW", 0x07),
];

fn has_cardinal_stick(p: &Product) -> bool {
    p.family == "Keypad"
        && WASD.iter().all(|&(id, _)| {
            p.layout().buttons.iter().any(|b| {
                b.id == id
                    && inputs::route(p, b) == Some(Route::Stick(false))
                    && b.assignment_allowed(p)
            })
        })
}

fn clear_wheel(set: &mut Profiles, ids: [&str; 2]) {
    for id in ids {
        strokes::replace(set, id, None);
        shortcuts::combined::forget(set, id, false);
        crate::catalog::turn::Game::save(set, id, false, None);
        set.entries.get_mut(&set.selected).unwrap()[0].remove(id);
    }
}

fn assign_wasd(set: &mut Profiles) {
    inputs::set_stick_preference(set, false);
    for (id, usage) in WASD {
        strokes::replace(set, id, None);
        shortcuts::combined::forget(set, id, false);
        crate::catalog::turn::Game::save(set, id, false, None);
        let mut assignment = Assignment::default();
        assignment.binding.value = usage;
        set.entries.get_mut(&set.selected).unwrap()[0].insert(id.to_owned(), assignment);
    }
}

#[test]
fn restore_volume_preserves_other_assignments_profiles_and_layers() {
    for pid in [0x2d7, 0x2d5] {
        let p = &PRODUCTS[&pid];
        let ids = inputs::volume_wheel(p).unwrap();
        let mut set = Profiles::default();
        let layers = set.entries.get_mut(&set.selected).unwrap();
        for id in ids {
            layers[0].insert(id.into(), Assignment::default());
        }
        layers[0].insert("KEY_A".into(), Assignment::default());
        layers[1].insert(ids[0].into(), Assignment::default());
        let other = layers.clone();
        set.entries.insert("Other".into(), other.clone());
        clear_wheel(&mut set, ids);
        let after = &set.entries[&set.selected];
        assert_eq!(after[0].len(), 1);
        assert!(after[0].contains_key("KEY_A"));
        assert_eq!(after[1], other[1]);
        assert_eq!(set.entries["Other"], other);
    }
}

#[test]
fn wasd_selects_paired_axes_without_replacing_other_layers_or_diagonals() {
    for pid in [0x22b, 0x244, 0x2eb] {
        let p = &PRODUCTS[&pid];
        assert!(has_cardinal_stick(p));
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        inputs::set_stick_preference(set, true);
        let layers = set.entries.get_mut(&set.selected).unwrap();
        layers[1].insert("KEY_UP_ARROW".into(), Assignment::default());
        layers[0].insert("KEY_UP_RIGHT_ARROW".into(), Assignment::default());
        assign_wasd(set);
        assert_eq!(inputs::stick_preference(p, set), Some(false));
        let layers = &set.entries[&set.selected];
        assert_eq!(layers[1]["KEY_UP_ARROW"], Assignment::default());
        assert_eq!(layers[0]["KEY_UP_RIGHT_ARROW"], Assignment::default());
        for ((id, _), key) in WASD.into_iter().zip(["W", "A", "S", "D"]) {
            assert_eq!(
                layers[0][id].binding.value,
                u16::from(crate::bindings::key_id(key).unwrap())
            );
        }
        let (rules, warnings, defaults) = local::playback_rules(p, &lib, false);
        assert_eq!(rules.len(), 4, "{warnings:?}");
        assert!(warnings.is_empty());
        assert_eq!(defaults, 0);
    }
}

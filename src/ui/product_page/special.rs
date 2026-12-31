//! A dial preset is part of an onboard save. Software playback is a
//! separate session. Saving starts replacement, with a manual diagnostic mode.
mod automatic;
mod mouse_shift;
use super::*;
use crate::catalog::onboard::{Request, cooling, joystick, local, pod};
use inputs::Route;
pub(in crate::ui) use mouse_shift::MouseShifts;

fn playback_caption(p: &Product, input: &str, caption: &local::Caption) -> String {
    use local::Caption;
    match caption {
        Caption::Travel(detail, output) => {
            let action = crate::ui::game_keys::labels::travel_detail(detail);
            output.as_ref().map_or_else(
                || format!("{input} → {action}"),
                |target| format!("{} · {action}", playback_caption(p, input, target)),
            )
        }
        Caption::Assignment(a) => format!("{input} → {}", assignment_text(a, p)),
        Caption::Pad(target) => format!(
            "{input} → {} · {}",
            tr(target.port().title()),
            notice(target.name())
        ),
        Caption::Default(Some(key)) => format!("{input} → {} · {}", key_name(*key), tr("Default")),
        Caption::Default(None) => format!("{input} · {}", tr("Default")),
        Caption::Layers(layers) => format!(
            "{} · {}\nHypershift · {}",
            tr("Standard"),
            playback_caption(p, input, &layers[0]),
            playback_caption(p, input, &layers[1]),
        ),
        Caption::Bank(maps) => maps
            .iter()
            .map(|(id, target)| format!("{id} · {}", playback_caption(p, input, target)))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn playback_label(p: &Product, rule: &local::Rule) -> String {
    playback_caption(p, &input_caption(rule.input), &rule.caption)
}

impl crate::ui::hardware::Browser {
    pub(super) fn windows_filter_hint(&self, ui: &mut Ui, route: Route, pid: u16) {
        if cfg!(windows) && route.windows_filter(pid) {
            #[cfg(windows)]
            if let Some(status) = self
                .input_check(pid)
                .and_then(|check| check.for_input(route))
            {
                caption(ui, trf!("Last Windows check · {0}", notice(status)));
                return;
            }
            caption(
                ui,
                tr(
                    "Replacing the original action needs a device filter. See Local playback → Check Windows support.",
                ),
            );
        }
    }
}
impl App {
    #[cfg(windows)]
    fn input_support_unavailable(&self, pid: u16) -> Option<&'static str> {
        if self.hardware.radios.contains_key(&pid) {
            Some("For custom playback, connect the device by USB or use its original receiver.")
        } else if self.stopped || !self.hardware.connected.contains(&pid) {
            Some("Connect the device by USB or its receiver to test.")
        } else if self.pending.is_some() {
            Some("Another device operation is in progress. Try again after it finishes.")
        } else {
            None
        }
    }

    #[cfg(windows)]
    pub(in crate::ui) fn windows_support_button(&mut self, ui: &mut Ui, pid: u16) {
        let unavailable = self.input_support_unavailable(pid);
        let check = ui.add_enabled(
            unavailable.is_none(),
            Button::new(tr("Check Windows support")),
        );
        if let Some(message) = unavailable {
            check.on_disabled_hover_text(tr(message));
        } else if check.clicked() {
            self.send(Job::InputSupport(pid));
        }
    }

    #[cfg(windows)]
    pub(super) fn windows_support_row(&mut self, ui: &mut Ui, p: &Product) {
        if !p
            .layout()
            .buttons
            .iter()
            .any(|b| inputs::route(p, b).is_some_and(|r| r.windows_filter(p.pid)))
        {
            return;
        }
        // Keep the read-only diagnostic visible before any assignment and
        // while the playback panel is collapsed, running or showing a failure.
        ui.add_space(8.);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(16.);
            overline(ui, tr("Local playback"));
            self.windows_support_button(ui, p.pid);
            if self.pending.is_none()
                && let Some(message) = self.input_support_unavailable(p.pid)
            {
                caption(ui, tr(message));
            }
        });
    }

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
        let shift_hint =
            (route == Route::StickGroup && layer == 1).then(|| self.keypad_shift_hint(p));
        let old = set.and_then(|s| s.entries[&s.selected][layer].get(&b.id));
        let current = set.and_then(|s| inputs::preset(p, s));
        let draft = self.product.dial_draft.get_or_insert(current);
        let mut save = false;
        let mut clear = false;
        let model = knob::model(p.model).filter(|_| route == Route::Paired);
        let dialog = Modal::new(Id::new("special-input")).show(ctx, |ui| {
            ui.set_width(420.);
            if model.is_some() {
                heading(ui, tr("Command dial"));
            } else {
                heading(ui, &input_caption(&b.label));
            }
            if let Some(hint) = shift_hint {
                ui.label(tr(hint));
            } else {
                ui.label(tr(route.description()));
            }
            self.hardware.windows_filter_hint(ui, route, p.pid);
            if route == Route::StickGroup {
                direction_choice(ui, &mut eight);
                for (i, key) in p.layout().buttons.iter().enumerate() {
                    if inputs::route(p, key) != Some(Route::Stick(eight)) || !key.assignment_allowed(p) {
                        continue;
                    }
                    if layer == 1 && set.and_then(|s| s.entries[&s.selected][0].get(&key.id))
                        .is_some_and(|a| a.binding.kind == ActionKind::HyperShift) {
                        continue;
                    }
                    let current = set.and_then(|s| s.entries[&s.selected][layer].get(&key.id));
                    let input = input_caption(&key.label);
                    let label = match current {
                        Some(a) => format!("{input} → {}", assignment_text(a, p)),
                        None => input,
                    };
                    if ui.button(label).clicked() {
                        direction = Some((i, current.cloned().unwrap_or_default()));
                    }
                }
            }
            if route.local() {
                caption(ui, tr("Switch to Standard to assign this control for local playback."));
            }
            if let Some(m) = model {
                caption(ui, tr("This preset covers both layers. Use Onboard profiles to save it to the device."));
                radio_value(ui, draft, None, tr("Keep the device's current mode"));
                for (i, &name) in m.modes.iter().enumerate() {
                    radio_value(ui, draft, Some(i as u8), tr(name));
                }
                save = primary(ui, tr("Save locally"), *draft != current);
            }
            if let Some(a) = old {
                ui.separator();
                caption(ui, trf!(
                    "Previous local assignment · {0} → {1}. Excluded from storage.",
                    input_caption(&b.label),
                    assignment_text(a, p),
                ));
                clear = ui.button(tr("Clear local assignment")).clicked();
            }
            ui.separator();
            command(ui, tr("Close")).clicked()
        });
        if let Some((index, assignment)) = direction {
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
        self.poll_mouse_shifts(ctx);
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
                || !session.keymap_unit_current(self.keypad_arrival(*pid))
                || (session.automatic()
                    && (self.editor.game_take.is_some()
                        || self.local_playback_inactive(*pid)
                        || self.foreground_inputs(*pid)
                        || !session.links_current(
                            &self.shift_shortcuts(*pid),
                            self.mouse_hold(*pid).as_ref(),
                        )
                        || self
                            .local_approvals()
                            .get(pid)
                            .is_none_or(|a| !session.still_approved(a))))
                || !self.hardware.connected.contains(pid)
                || self.hardware.radios.contains_key(pid)
            {
                if let Err(e) = session.stop() {
                    failures.push((*pid, format!("{e:#}")));
                    errors.push(format!("{} · {e:#}", PRODUCTS[pid].name));
                }
                return false;
            }
            let Some(result) = session.completed() else {
                return true;
            };
            if let Err(e) = result {
                failures.push((*pid, format!("{e:#}")));
                errors.push(if session.automatic() {
                    format!(
                        "{} · Assignments saved. Local playback stopped. {e:#}",
                        PRODUCTS[pid].name
                    )
                } else {
                    format!("{} · {e:#}", PRODUCTS[pid].name)
                });
            }
            false
        });
        self.playback = sessions;
        for (pid, msg) in failures {
            self.playback_failed(pid, msg);
        }
        self.restore_playback(ctx, &mut errors);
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
                    overline(ui, tr("Volume wheel"));
                    if custom {
                        if ui.add_enabled(self.pending.is_none(), Button::new(tr("Restore volume")))
                            .on_hover_text(tr("Clear both Standard wheel directions in this profile. Keep the center click and other assignments."))
                            .clicked()
                        {
                            let mut next = self.library.clone();
                            clear_wheel(next.products.get_mut(&p.model).unwrap(), ids);
                            if self.update_library(next) {
                                self.saved_local_inputs(p, &ids);
                            }
                        }
                    } else {
                        caption(ui, tr("No local overrides"));
                    }
                    if inspect && ui.add_enabled(
                        !self.stopped && self.pending.is_none() && !self.playback.contains_key(&p.pid),
                        Button::new(tr("Check keyboard mode")),
                    ).on_hover_text(tr("If the wheel scrolls instead of adjusting volume, close Synapse and check the active onboard profile.")).clicked() {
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
                    overline(ui, tr("Command dial"));
                    if ui.button(tr(label)).clicked()
                        && let Some(index) = buttons.iter().position(|b| b.id == m.inputs[0])
                    {
                        self.product.start_assignment(index);
                    }
                    caption(ui, tr("Both directions · Onboard profiles"));
                });
                ui.separator();
            }
            if matches!(p.pid, 0x0f59 | 0x0f5c) {
                // Both Synapse profiles have a hold default. Only the stand
                // guide describes a timed hold without the software.
                let native = if p.pid == 0x0f59 {
                    tr(
                        "With lighting apps closed, tap to turn on the stand lights or change effects. Hold for 3 seconds to turn them off.",
                    )
                } else {
                    tr(
                        "With lighting apps closed, tap to change the dock’s lighting effect. The hold action is unconfirmed.",
                    )
                };
                caption(ui, native);
                caption(
                    ui,
                    tr("One assignment covers taps and holds while local playback is on."),
                );
            }
            let running = self.playback.contains_key(&p.pid);
            let title = match self.playback.get(&p.pid) {
                Some(s) if s.identifying() => "Local playback · Turn the wheel once",
                Some(s) if !s.inactive().is_empty() => "Local playback · Some controls inactive",
                Some(s) if s.playing() => "Local playback · On",
                Some(s) if s.automatic() || s.armed() != 0 => "Local playback · Starting",
                Some(s) if s.replacing() != 0 => "Local playback · Testing replacement",
                Some(_) => "Local playback · Testing inputs",
                None if self.playback_error(p).is_some() => "Local playback · Inactive",
                None if self.local_approvals().get(&p.pid).is_some_and(|a| a.paused) => {
                    "Local playback · Paused"
                }
                None => "Local playback",
            };
            let panel = CollapsingHeader::new(tr(title))
                .id_salt(("local-inputs", p.pid, running))
                .default_open(running);
            panel.show(ui, |ui| self.playback_panel(ui, p));
        };
        if super::oled_keyboard(p) {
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
                tr(
                    "Native controls work through the shared receiver. For local playback, use a USB cable or the device’s original receiver.",
                ),
            );
            return;
        }
        self.mouse_shift_panel(ui, p);
        #[cfg(windows)]
        if let Some(check) = self.hardware.input_check(p.pid) {
            caption(
                ui,
                trf!("Last Windows check · {0}", notice(check.summary())),
            );
        }
        let session = self.playback.get(&p.pid);
        if session.is_none_or(|s| s.automatic())
            && !self.foreground_inputs(p.pid)
            && has_cardinal_stick(p)
        {
            caption(
                ui,
                tr(
                    "4-way holds two direction keys together on diagonals. 8-way assigns each diagonal separately.",
                ),
            );
            let mut apply = false;
            ui.menu_button(tr("Set up WASD…"), |ui| {
                ui.set_max_width(330.);
                ui.label(tr("Replace the four Standard thumbstick directions in this profile and use 4-way mode? Your separate 8-way assignments stay saved."));
                ui.label(tr("Up → W   Left → A   Down → S   Right → D"));
                caption(ui, tr("Up + Right holds W + D. Keep UnSynapsed running for local playback."));
                if ui.button(tr("Save WASD locally")).clicked() {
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
                tr(
                    "The active game is using these inputs. Automatic playback resumes when it releases them.",
                ),
            );
            return;
        }
        if let Some(s) = self.playback.get_mut(&p.pid) {
            let mut stop = false;
            let armed = s.armed();
            let replacing = s.replacing();
            let wheels = s.wheels();
            let keyed = s.checked & !wheels != 0;
            if armed == 0 && replacing == 0 {
                ui.label(if p.pid == pod::PID {
                    tr("Testing switches the entire pod to local playback. All listed gestures must pass together. Wait for the test before using them.")
                } else if wheels == 0 {
                    tr("Choose the controls to replace. Wait for the replacement test before pressing them.")
                } else if wheels.count_ones() as usize == s.rules.len() {
                    tr("Turn each direction once to identify it, then select the ones to replace. Normal actions still work during this first test.")
                } else {
                    tr("Select special keys without pressing them. Turn a wheel direction once to identify it before selecting it.")
                });
            } else if armed == 0 && s.isolated() {
                ui.label(if p.pid == pod::PID {
                    tr("Try each gesture within one minute. Volume, mute and track playback should stay unchanged during this test.")
                } else if p.family == "Keypad" {
                    tr("Test each selected control. Release buttons and center the stick. Check that the original actions have stopped. The test lasts one minute.")
                } else if keyed {
                    tr("Press and release each selected key and turn any selected wheel directions. Check for unwanted actions. The test lasts one minute.")
                } else {
                    tr("Turn each selected direction again. Check that volume and scrolling stay put. The test lasts one minute.")
                });
            } else if armed == 0 {
                caption(ui, tr("Setting up replacement…"));
            }
            if p.family == "Keypad" {
                caption(
                    ui,
                    if s.eight {
                        tr("8-way thumbstick")
                    } else {
                        tr("4-way thumbstick")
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
                    tr(
                        "Default directions send navigation keys. Uncheck a direction to leave it inactive.",
                    ),
                );
            }
            let travel = s.required_travel();
            if travel != 0 {
                crate::ui::game_keys::keypad_travel_warning(ui);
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
                            .add_enabled_ui(ready && p.pid != pod::PID && travel & bit == 0, |ui| {
                                check_option(ui, &mut selected, playback_label(p, rule))
                            })
                            .inner
                            .changed()
                        {
                            s.checked ^= bit;
                        }
                        if detected {
                            ui.colored_label(GREEN, tr("Detected"));
                        } else if !ready || s.keep_native {
                            caption(ui, tr("Waiting for input"));
                        }
                    });
                } else if armed == 0 && replacing & bit != 0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(playback_label(p, rule));
                        if s.verified() & bit != 0 {
                            ui.colored_label(
                                GREEN,
                                if wheels & bit != 0 {
                                    tr("Intercepted")
                                } else {
                                    tr("Signal verified")
                                },
                            );
                        } else {
                            caption(
                                ui,
                                if p.pid == pod::PID {
                                    tr("Waiting for gesture")
                                } else if wheels & bit != 0 {
                                    tr("Waiting for turn")
                                } else {
                                    tr("Waiting for press and release")
                                },
                            );
                        }
                    });
                } else if armed & bit != 0 || (armed == 0 && s.checked & bit != 0) {
                    ui.colored_label(GREEN, playback_label(p, rule));
                }
            }
            if armed == 0 && replacing == 0 && s.checked != 0 {
                if s.missing_modifier() {
                    caption(
                        ui,
                        tr(
                            "Select a Hypershift key for each keymap with a selected secondary action.",
                        ),
                    );
                }
                if s.permits_native() {
                    if check_option(ui, &mut s.keep_native, tr("Keep original actions too"))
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
                        tr(
                            "Press and release each selected control to test it. Its normal action can also run during playback.",
                        ),
                    );
                } else if p.pid == joystick::PID {
                    caption(
                        ui,
                        tr(
                            "Testing temporarily replaces analog joystick output with digital directions. Cancel or stop to restore the previous mode.",
                        ),
                    );
                } else if p.family == "Keypad" {
                    caption(
                        ui,
                        tr(
                            "Release all keypad buttons and center the thumbstick. Selecting a direction replaces the entire stick.",
                        ),
                    );
                } else if crate::catalog::onboard::keypad::side(p.pid) {
                    caption(
                        ui,
                        tr(
                            "Release the side buttons first. During the test, the selected buttons should no longer type numbers or symbols.",
                        ),
                    );
                } else if p.pid == pod::PID {
                    caption(
                        ui,
                        tr(
                            "Source gestures run only if assigned. Stop playback to restore the previous mode.",
                        ),
                    );
                } else if p.pid == cooling::PID {
                    caption(
                        ui,
                        tr(
                            "Tap each selected button. Only short presses are remapped. Stop playback to restore the original button modes.",
                        ),
                    );
                } else if s.needs_mode() {
                    caption(
                        ui,
                        if p.family == "Laptop" {
                            tr(
                                "Testing temporarily puts the built-in keyboard in software mode. Check the other function keys too. Cancel or stop playback to restore the original mode.",
                            )
                        } else {
                            tr(
                                "Testing uses software mode on this device. Other onboard assignments may pause until you cancel or stop playback.",
                            )
                        },
                    );
                }
            } else if armed == 0 && keyed && replacing != 0 && s.verified() == replacing {
                check_option(
                    ui,
                    &mut s.checked_native,
                    tr("I checked that the original actions stayed off"),
                );
            } else if s.playing() {
                caption(
                    ui,
                    if s.keep_native {
                        tr("Original actions can still run.")
                    } else {
                        tr("Replacing selected controls on this device.")
                    },
                );
            }
            ui.horizontal_wrapped(|ui| {
                if armed == 0 {
                    if replacing == 0 && !s.keep_native {
                        if primary(
                            ui,
                            tr("Test replacement"),
                            self.pending.is_none() && s.ready_to_test(),
                        ) {
                            s.test_replacement();
                        }
                    } else if primary(ui, tr("Enable selected"), s.ready_to_enable()) {
                        s.enable(s.checked);
                    }
                }
                stop = ui
                    .button(if armed == 0 {
                        tr("Cancel test")
                    } else {
                        tr("Stop playback")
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
        self.local_assignment_picker(ui, p, eight);
        let (rules, warnings, _) = local::playback_rules(p, &self.library, eight);
        if rules.iter().any(local::Rule::uses_travel) {
            caption(
                ui,
                tr("Test all maps in Local playback before enabling switch travel."),
            );
            crate::ui::game_keys::keypad_travel_warning(ui);
        } else {
            caption(
                ui,
                tr(
                    "Save a Standard assignment to start playback automatically. Test inputs is optional and only applies to the current session.",
                ),
            );
        }
        for rule in &rules {
            ui.label(playback_label(p, rule));
        }
        for msg in warnings {
            caption(ui, notice(msg));
        }
        if rules.is_empty() {
            caption(
                ui,
                tr("Choose a control above and save a local assignment first."),
            );
            return;
        }
        if !ready {
            caption(
                ui,
                if p.pid == pod::PID {
                    tr(
                        "Connect the Pod in system settings and scan paired Bluetooth devices to test.",
                    )
                } else {
                    tr("Connect the device by USB or its receiver to test.")
                },
            );
        }
        if primary(ui, tr("Test inputs"), ready) {
            match local::Session::start(
                p.pid,
                &self.library,
                eight,
                self.worker.input_mode(),
                self.keypad_arrival(p.pid),
            ) {
                Ok(s) => {
                    self.worker.follow_keymap(&s);
                    self.playback.insert(p.pid, s);
                }
                Err(e) => self.info(format!("{e:#}")),
            }
        }
    }

    fn local_assignment_picker(&mut self, ui: &mut Ui, p: &Product, eight: bool) {
        let shift = self.product.layer == 1 && inputs::layer_target(p.model);
        let entries = self
            .library
            .products
            .get(&p.model)
            .map(|s| &s.entries[&s.selected][usize::from(shift)]);
        let mut selected = None;
        ComboBox::from_id_salt(("local-assign", p.pid))
            .selected_text(tr("Assign a control…"))
            .width(300.)
            .show_ui(ui, |ui| {
                for (index, b) in p.layout().buttons.iter().enumerate() {
                    let Some(route) = inputs::route(p, b).filter(|r| r.local()) else {
                        continue;
                    };
                    if !b.assignment_allowed(p)
                        || (shift && !route.local_layers(p.model))
                        || self.shift_key_at(p, b, shift, None)
                        || matches!(route, Route::Stick(mode) if mode != eight)
                    {
                        continue;
                    }
                    let custom = entries.is_some_and(|map| map.contains_key(&b.id))
                        || !shift && super::analog::saved(&self.library, p, b).is_some();
                    let mut label = hand::caption(p, b);
                    if custom && matches!(route, Route::Special(_)) {
                        let (output, _, _) = self.action_at(p, b, shift, None);
                        let status = if self.inactive_special(p, b, shift, None) {
                            trf!("Saved, inactive · {0}", output)
                        } else {
                            output
                        };
                        label = format!("{label} → {status}");
                    }
                    if ui.selectable_label(custom, label).clicked() {
                        selected = Some(index);
                    }
                }
            });
        if let Some(index) = selected
            && self.product.editing != Some(index)
        {
            self.edit_product_button(index);
        }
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
            overline(ui, tr("Thumbstick"));
            if ui
                .add_enabled(ready, Button::new(tr("Read device mode")))
                .clicked()
            {
                self.product.joystick = None;
                self.send(Job::Memory(Request::Thumbstick(p.pid, None)));
            }
            if let Some(state) = self.product.joystick {
                ui.label(trf!("Device · {0}", notice(state.label())));
            }
        });
        if let Some(state) = self.product.joystick {
            ui.horizontal_wrapped(|ui| {
                for (i, name) in ["Analog", "4-way", "8-way"].iter().enumerate() {
                    radio_value(ui, &mut self.product.joystick_mode, Some(i as u8), tr(name));
                }
            });
            if let Some(mode) = self.product.joystick_mode
                && state.mode() != Some(mode)
            {
                caption(
                    ui,
                    tr(
                        "Changes the keypad's report mode and runtime mapping in profile 1. Digital directions require local playback. Select Analog to restore joystick output.",
                    ),
                );
                if primary(ui, tr("Change device mode"), ready) {
                    self.product.joystick = None;
                    self.send(Job::Memory(Request::Thumbstick(p.pid, Some((state, mode)))));
                }
            }
        }
    }
}

fn direction_choice(ui: &mut Ui, eight: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Thumbstick directions"));
        radio_value(ui, eight, false, tr("4-way"));
        radio_value(ui, eight, true, tr("8-way"));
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
fn special_picker_keeps_saved_actions_visible_and_respects_a_dirty_drawer() {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::workspace(&ctx);
    let dir = tempfile::tempdir().unwrap();
    app.test_desktop(&dir);
    app.page = Screen::Product;
    let mute = crate::catalog::levels::MicAction::Toggle;
    let chord = crate::hotkeys::Chord {
        usage: 104,
        mods: 0,
    };
    let link = serde_json::from_value(serde_json::json!({
        "chord": chord, "action": shortcuts::Destination::Mic(mute), "enabled": true,
    }))
    .unwrap();
    assert!(app.save_global_links(vec![link]));
    let ctrl_f20 = crate::hotkeys::Chord {
        usage: 111,
        mods: 1,
    }
    .binding();
    for pid in [0x005c, 0x0046] {
        let p = &PRODUCTS[&pid];
        app.hardware.select(pid);
        app.product.select(p);
        let set = app.library.products.entry(p.model).or_default();
        let standard = &mut set.entries.get_mut(&set.selected).unwrap()[0];
        for (id, binding) in [
            ("DKM_M_01", chord.binding()),
            ("DKM_M_02", ctrl_f20.clone()),
        ] {
            standard.insert(
                id.into(),
                Assignment {
                    binding,
                    name: None,
                },
            );
        }
        for lang in [Language::English, Language::German, Language::Japanese] {
            lang.activate();
            let rows = app.product_list_rows(p);
            for (label, output) in [("DPI up", tr(mute.name())), ("DPI down", "F20")] {
                let row = rows
                    .iter()
                    .find(|r| r.input == input_caption(label))
                    .unwrap();
                assert!(
                    row.custom && row.inactive && row.output.contains(output),
                    "{:?}",
                    row.output
                );
                assert_eq!(row.category, "Local playback · Inactive");
            }
        }
        Language::English.activate();
        let click = |app: &mut App, label: &str| {
            let mut frame = |events| {
                crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(550., 600.))),
                        events,
                        ..Default::default()
                    },
                    |ui| app.local_assignment_picker(ui, p, false),
                )
            };
            frame(vec![]);
            let pos = frame(vec![])
                .shapes
                .into_iter()
                .find_map(|s| match s.shape {
                    Shape::Text(t) if t.galley.text().contains(label) => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing picker row {label}"));
            let event = |pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), event(true)]);
            frame(vec![event(false)]);
        };
        // The local picker follows the active layer. An edit on one
        // layer must never replace the saved assignment on the other.
        let alt = crate::hotkeys::Chord {
            usage: 110,
            mods: 1,
        }
        .binding();
        let set = app.library.products.get_mut(&p.model).unwrap();
        set.entries.get_mut(&set.selected).unwrap()[1].insert(
            "DKM_M_02".into(),
            Assignment {
                binding: alt.clone(),
                name: None,
            },
        );
        app.product.layer = 1;
        click(&mut app, "Assign a control");
        click(&mut app, "F19");
        assert_eq!(app.product.layer, 1);
        assert_eq!(app.product.draft.binding, alt);
        app.close_binding();
        app.product.layer = 0;
        click(&mut app, "Assign a control");
        click(&mut app, "F20");
        assert_eq!(app.product.layer, 0);
        assert_eq!(app.product.draft.binding, ctrl_f20);
        let original = app.product.editing.unwrap();
        app.desk.changes.begin(Id::new("test"), &ctrl_f20, None);
        app.product.draft.binding.value = 4;
        app.desk
            .changes
            .note(&app.product.draft.binding, None, false, true);
        click(&mut app, "Assign a control");
        click(&mut app, mute.name());
        assert!(app.desk.changes.asking());
        assert_eq!(app.product.editing, Some(original));
        assert_eq!(app.product.draft.binding.value, 4);
        assert!(app.pending.is_none() && app.playback.is_empty());
        app.close_binding();
    }
}

#[test]
fn playback_review_translates_functions_but_preserves_macro_names_and_key_legends() {
    use crate::game_keys::pad::Destination;
    use local::Caption;

    let p = &PRODUCTS[&0x244];
    let mut disabled = Assignment::default();
    disabled.binding.kind = ActionKind::Disabled;
    let mut named = Assignment::default();
    named.binding.kind = ActionKind::MacroRepeat;
    named.name = Some("Delete → Disabled · Default".into());
    let bank = Caption::Bank(vec![
        (1, Caption::Assignment(named)),
        (2, Caption::Assignment(disabled)),
        (
            3,
            Caption::Default(Some(crate::bindings::key_id("Delete").unwrap())),
        ),
        (4, Caption::Pad(Destination::Button(1))),
    ]);
    Language::Japanese.activate();
    let rows = playback_caption(p, "F1", &bank);
    assert_eq!(
        rows,
        format!(
            "1 · F1 → Delete → Disabled · Default\n2 · F1 → {}\n3 · F1 → Delete · {}\n4 · F1 → {} · {}",
            tr("Disabled"),
            tr("Default"),
            tr("Joystick"),
            trf!("Button {0}", "01"),
        )
    );
    assert!(!rows.lines().nth(1).unwrap().ends_with("Disabled"));
    Language::English.activate();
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
fn stands_describe_one_button_before_enabling_local_playback() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    let before = Language::current();
    for &lang in Language::ALL {
        lang.activate();
        crate::ui::configure_fonts(&ctx);
        for scale in [1., 2.] {
            ctx.set_pixels_per_point(scale);
            for pid in [0x0f59, 0x0f5c] {
                let p = &PRODUCTS[&pid];
                app.product.select(p);
                let output = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                    ui.set_width(320.);
                    app.special_inputs(ui, p);
                });
                let visible = |note: &str| {
                    output.shapes.iter().any(|s| {
                        if let Shape::Text(t) = &s.shape
                            && t.galley.text() == note
                        {
                            assert!(
                                t.galley.size().x <= 322.,
                                "{lang:?} {pid:04X} {scale} {note}"
                            );
                            return true;
                        }
                        false
                    })
                };
                assert!(
                    visible(tr(
                        "One assignment covers taps and holds while local playback is on."
                    )),
                    "{lang:?} {pid:04X}"
                );
                assert_eq!(
                    visible(tr(
                        "With lighting apps closed, tap to turn on the stand lights or change effects. Hold for 3 seconds to turn them off."
                    )),
                    pid == 0x0f59,
                    "{lang:?} {pid:04X}"
                );
                assert_eq!(
                    visible(tr(
                        "With lighting apps closed, tap to change the dock’s lighting effect. The hold action is unconfirmed."
                    )),
                    pid == 0x0f5c,
                    "{lang:?} {pid:04X}"
                );
                assert!(
                    app.playback.is_empty() && app.pending.is_none() && app.confirmation.is_none()
                );
            }
        }
    }
    before.activate();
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

#[cfg(windows)]
#[test]
fn windows_input_results_follow_the_arrival_and_control_and_never_authorize_playback() {
    use crate::catalog::units::Unit;
    use local::WindowsSupport;
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::workspace(&ctx);
    let pid = 0x022b;
    let h = &mut app.hardware;
    let unit = Unit::new(pid, b"Tartarus", 1);
    h.connected.push(pid);
    h.arrivals.insert(pid, unit);
    h.record_input_check(
        pid,
        Ok(WindowsSupport::Separate {
            keypad: Ok("Razer filter detected. Synapse can stay closed."),
            wheel: Err("No compatible filter".into()),
        }),
    );
    let result = h.input_check(pid).unwrap();
    let p = &PRODUCTS[&pid];
    let wheel = p
        .layout()
        .buttons
        .iter()
        .find(|b| b.id == "ScrollUp")
        .and_then(|b| inputs::route(p, b))
        .unwrap();
    assert_eq!(result.for_input(wheel), Some("No compatible filter"));
    assert!(
        result
            .for_input(Route::Stick(true))
            .unwrap()
            .starts_with("Razer")
    );
    h.arrivals.insert(pid, Unit::new(pid, b"Tartarus", 2));
    assert!(h.input_check(pid).is_none());
    h.discovered(Err("inventory unavailable".into()));
    h.connected.push(pid);
    h.arrivals.insert(pid, unit);
    assert!(h.input_check(pid).is_none());
    assert!(app.playback.is_empty());
    assert!(app.local_approvals().is_empty());
}

#[cfg(windows)]
#[test]
fn windows_support_is_visible_above_customize_before_assignment_and_after_failure() {
    let ctx = Context::default();
    configure(&ctx);
    let mut app = App::workspace(&ctx);
    let p = &PRODUCTS[&0x022b];
    app.hardware.selected = Some(p.pid);
    app.product.select(p);
    app.product
        .switch(p.tabs().iter().position(|&t| t == "Customize").unwrap());
    app.library.products.entry(p.model).or_default();
    for connected in [false, true] {
        if connected {
            app.hardware.connected.push(p.pid);
        }
        for failed in [false, true] {
            if failed {
                app.playback_failed(p.pid, "Lost the keypad filter".into());
            }
            for language in [Language::English, Language::German, Language::Japanese] {
                language.activate();
                configure_fonts(&ctx);
                let output = crate::ui::offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120., 800.))),
                        ..Default::default()
                    },
                    |ui| app.product_page(ui),
                );
                let mut checks = output.shapes.iter().filter_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text() == tr("Check Windows support") => {
                        Some(t.visual_bounding_rect())
                    }
                    _ => None,
                });
                let bounds = checks.next().expect("missing Windows support check");
                assert!(checks.next().is_none());
                assert!(bounds.top() >= 0. && bounds.bottom() < 70.);
                assert_eq!(app.input_support_unavailable(p.pid).is_none(), connected);
                assert!(app.pending.is_none() && app.playback.is_empty());
            }
            app.playback_errors.clear();
        }
    }
    Language::English.activate();
}

#[cfg(windows)]
#[test]
fn windows_support_follows_the_filter_route_and_disables_shared_receivers() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    for pid in [0x022b, 0x0244, 0x0050, 0x0053, 0x02d7, 0x02eb] {
        let p = &PRODUCTS[&pid];
        let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            app.windows_support_row(ui, p)
        });
        assert_eq!(
            frame.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == tr("Check Windows support"))),
            pid != 0x02eb, "{pid:04X}"
        );
    }
    app.hardware.connected.push(0x02d7);
    assert!(app.input_support_unavailable(0x02d7).is_none());
    app.hardware.radios.insert(0x02d7, 0x00a6);
    assert!(app.input_support_unavailable(0x02d7).is_some());
}

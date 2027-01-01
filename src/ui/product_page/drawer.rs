//! Product assignment drawer. A fresh button read can enable a device
//! save. Edits made offline or while previewing a profile stay local.
use super::*;

// An unapproved macro stores the inert assignment, never the proposed
// shortcut. Only a device save can carry a hardware edit out of the UI.
enum Save {
    Clear,
    Draft(Assignment),
    Local,
    Device(buttons::Target, buttons::Edit),
}

// The drawer may request an initial read or a manual refresh. Keep the
// inspected state and the matching live report from this frame together.
struct ButtonState {
    connected: bool,
    inspected: bool,
    ready: bool,
    baseline: Option<(buttons::Target, [u8; 7])>,
    read: Option<Job>,
}

impl ButtonState {
    fn capture(app: &mut App, pid: u16, target: Option<buttons::Target>) -> Self {
        let connected = app.hardware.selected == Some(pid) && app.hardware.connected.contains(&pid);
        let inspected = app.hardware.readings.iter().any(|(c, result, _)| {
            matches!(c, crate::catalog::Control::Dpi { .. })
                && matches!(result, Ok(crate::catalog::Value::Dpi(..)))
        });
        let ready = connected && app.pending.is_none();
        let mut read = None;
        if let Some(t) = target
            && ready
        {
            read = app
                .product
                .next_read(t, inspected, app.hardware.readings.is_empty());
        }
        let baseline = app
            .product
            .live
            .filter(|(t, _)| inspected && connected && Some(*t) == target);
        Self {
            connected,
            inspected,
            ready,
            baseline,
            read,
        }
    }

    fn busy(&self, app: &App) -> bool {
        self.connected && (app.pending.is_some() || self.read.is_some())
    }

    fn status(
        &mut self,
        app: &mut App,
        ui: &mut Ui,
        t: buttons::Target,
        kind: assignment::SaveKind,
        preview: bool,
        needs_button: bool,
    ) {
        let busy = self.busy(app);
        if let Some((_, bytes)) = self.baseline {
            ui.label(trf!(
                "Current  ·  {0}",
                action_text(&bytes, |n| trf!("Onboard slot {0}", n))
            ));
        }
        if kind == assignment::SaveKind::Draft {
            caption(ui, tr("The current mouse button will stay unchanged."));
        } else if kind == assignment::SaveKind::Device {
            caption(
                ui,
                tr("Save updates this profile and assigns the button on the mouse."),
            );
        } else if preview && !needs_button {
            caption(
                ui,
                tr(
                    "Save Locally keeps this edit on your computer. Select the active profile to update the mouse.",
                ),
            );
        } else if !needs_button && !busy && self.baseline.is_none() {
            caption(
                ui,
                if self.connected {
                    tr(
                        "Save Locally leaves the mouse unchanged. Read the button first to enable Save.",
                    )
                } else {
                    tr(
                        "Save Locally leaves the mouse unchanged. Connect the mouse to assign this button.",
                    )
                },
            );
        }
        if !self.inspected {
            if primary(ui, tr("Read controls"), self.ready && !busy) {
                app.product.button_read = ButtonRead::Assignment;
                self.read = Some(Job::Inspect(t.pid));
            }
        } else if primary(ui, tr("Read button"), self.ready && !busy) {
            app.product.button_read = ButtonRead::Idle;
            self.read = Some(Job::Button(t, None, None));
        }
        if !app.hardware.message.is_empty() {
            caption(ui, notice(&app.hardware.message));
        }
        if (preview || needs_button)
            && linked_wheel(t)
            && !app.hardware.message.contains(WHEEL_LINK)
        {
            caption(ui, tr(WHEEL_LINK));
        }
    }
}

impl App {
    fn edit_headset_input(&mut self, ctx: &Context, p: &Product, s: headset::Setting) {
        let dialog = Modal::new(Id::new("headset-function")).show(ctx, |ui| {
            ui.set_width(414.);
            heading(ui, tr(s.group()));
            if p.controls.contains(&crate::catalog::Control::Headset(s)) {
                if self.hardware.connected.contains(&p.pid)
                    && self.hardware.readings.is_empty()
                    && primary(ui, tr("Read controls"), self.pending.is_none())
                {
                    self.send(Job::Inspect(p.pid));
                }
                ScrollArea::vertical().max_height(420.).show(ui, |ui| {
                    self.product_controls(ui, p.pid, Some((s.tab(), s.group())));
                });
            } else if s == headset::Setting::Dial {
                caption(
                    ui,
                    tr("Connect the OLED receiver to configure the control knob."),
                );
            } else {
                caption(
                    ui,
                    tr("Connect the headset by USB or its receiver to change this assignment."),
                );
            }
            command(ui, tr("Close")).clicked()
        });
        if dialog.inner || dialog.should_close() {
            self.product.editing = None;
        }
    }

    fn valid_input_action(
        p: &Product,
        input: &Input,
        layer: usize,
        route: Option<inputs::Route>,
        kinds: &[ActionKind],
        action: &Binding,
        has_sequence: bool,
    ) -> bool {
        if action.kind == ActionKind::MacroQueue {
            has_sequence
                && (route.is_some_and(inputs::Route::local)
                    || crate::game_keys::assignments::available(p, input))
        } else if action.kind == ActionKind::LocalKeymap {
            layer == 0
                && kinds.contains(&ActionKind::LocalKeymap)
                && crate::bindings::keymaps::Action::from_binding(action).is_some()
        } else if action.kind.is_macro() {
            has_sequence && !input.requires_macro_shortcut(p)
        } else {
            !(action.kind.is_turbo() && Self::pulse_input(p, input, route))
                && action.encode().is_ok()
                && defaults::allows_extra(p, &input.id, layer == 1, action)
        }
    }

    fn local_input_notice(
        &mut self,
        ui: &mut Ui,
        p: &Product,
        input: &Input,
        layer: usize,
        route: Option<inputs::Route>,
        preview: bool,
    ) {
        let disabled_wheel = layer == 0
            && crate::game_keys::mouse_ports::model(p)
            && matches!(input.id.as_str(), "ScrollUp" | "ScrollDown")
            && self.product.draft.binding.kind == ActionKind::Disabled;
        if let Some(route) = route {
            let native = route.native_volume(&self.product.draft.binding);
            caption(ui, tr(route.description()));
            if layer == 1 {
                caption(ui, tr(self.keypad_shift_hint(p)));
            }
            caption(
                ui,
                if native {
                    tr("Save clears this local override and leaves volume to the keyboard.")
                } else if preview {
                    tr(
                        "Preview only. Select the active profile before saving to enable local playback.",
                    )
                } else if self.hardware.radios.contains_key(&p.pid) {
                    tr(
                        "For custom playback, connect the device by USB or use its original receiver.",
                    )
                } else {
                    tr(
                        "Save starts local playback for this control while UnSynapsed runs. Release the control before saving.",
                    )
                },
            );
            if !native && !self.hardware.radios.contains_key(&p.pid) {
                self.hardware.windows_filter_hint(ui, route, p.pid);
                #[cfg(windows)]
                if route.windows_filter(p.pid) {
                    self.windows_support_button(ui, p.pid);
                }
            }
            if crate::game_keys::assignments::available(p, input) {
                caption(
                    ui,
                    tr(
                        "Local button playback can also remap the matching keyboard key in one game without a device filter.",
                    ),
                );
            }
        } else if !disabled_wheel && crate::game_keys::mouse_ports::physical_only(p, input) {
            if Self::physical_button_notice(ui, p.pid) {
                if crate::game_keys::mouse_ports::tilt_input(p.pid, &input.id) {
                    caption(ui, tr(game_keys::TILT_SIGNAL));
                }
                caption(ui, tr("Open Buttons on this mouse in Customize."));
            }
        } else if crate::game_keys::assignments::available(p, input) {
            if disabled_wheel && !crate::game_input::device_scoped() {
                caption(ui, tr(game_keys::WHEEL_SCOPE));
            }
            if crate::game_keys::assignments::legacy_macro_key(p.model, &input.id).is_some() {
                caption(ui, tr(game_keys::LEGACY_MACRO_HINT));
            }
            caption(
                ui,
                if p.family == "Mouse" {
                    tr(
                        "Save here, then enable Local button playback in Customize for the selected game.",
                    )
                } else {
                    tr(
                        "Save here, then enable Local key playback in Customize for the selected game.",
                    )
                },
            );
            if layer == 1 {
                caption(
                    ui,
                    tr("Hold a Standard key mapped to Hypershift to use this layer."),
                );
            }
        } else if buttons::stored_address(p, input).is_some() {
            caption(
                ui,
                tr("Save locally, then use Onboard profiles to review and store this assignment."),
            );
        } else {
            caption(
                ui,
                tr("Local profile only. This input has no verified hardware mapping."),
            );
        }
    }

    fn open_stroke_editor(&mut self, ui: &mut Ui, p: &Product, input: &Input, depth: bool) -> bool {
        let saved = strokes::existing(&self.library, p, input);
        let edit = if saved
            .and_then(crate::game_keys::depth::Action::stages)
            .is_some()
            || !crate::game_keys::depth::available(p, input)
        {
            tr(crate::game_keys::depth::stages::TITLE)
        } else if saved.is_some() {
            tr("Edit Dynamic Keystroke")
        } else {
            tr(crate::game_keys::depth::TITLE)
        };
        if depth || command(ui, edit).clicked() {
            self.product.depth = Some(strokes::Editor::new(p, input, saved));
            self.reset_assignment_link();
            self.product.initial_read = false;
            return true;
        }
        if let Some(rule) = saved {
            ui.colored_label(GREEN, crate::ui::game_keys::labels::summary(rule));
            caption(
                ui,
                tr("Saving another assignment here will replace this local action."),
            );
        }
        ui.separator();
        false
    }

    fn commit_input(
        &mut self,
        p: &Product,
        input: &Input,
        layer: usize,
        route: Option<inputs::Route>,
        replace_stroke: bool,
        save: Save,
    ) {
        let (set, inactive, mut write) = match save {
            Save::Clear => (false, None, None),
            Save::Draft(draft) => (true, Some(draft), None),
            Save::Local => (true, None, None),
            Save::Device(target, edit) => (true, None, Some(Job::Button(target, Some(edit), None))),
        };
        let draft = inactive.as_ref().unwrap_or(&self.product.draft);
        let set = set && !route.is_some_and(|r| r.native_volume(&draft.binding));
        let mut next = self.library.clone();
        let profiles = next.products.entry(p.model).or_default();
        if replace_stroke {
            strokes::replace(profiles, &input.id, None);
        }
        let game = if set && draft.binding.kind == ActionKind::Perfect180 {
            self.product.turn.take().map(|mut g| {
                g.approved_for = None;
                g
            })
        } else {
            None
        };
        if p.model == crate::product::boss::MODEL
            && layer == 1
            && let Some(prefs) = profiles.preferences.get_mut(&profiles.selected)
        {
            prefs.remove(&crate::product::boss::marker(&input.id));
        }
        shortcuts::combined::forget(profiles, &input.id, layer == 1);
        crate::catalog::turn::Game::save(profiles, &input.id, layer == 1, game);
        let assignments = &mut profiles.entries.get_mut(&profiles.selected).unwrap()[layer];
        if set {
            assignments.insert(input.id.clone(), draft.clone());
            if let Some(inputs::Route::Stick(eight)) = route {
                inputs::set_stick_preference(profiles, eight);
            }
        } else {
            assignments.remove(&input.id);
        }
        let stored = set.then(|| draft.binding.clone());
        let revision = match &write {
            Some(Job::Button(t, Some(_), ..)) => self.active_revision(p, &next, Some(*t)),
            _ => None,
        };
        let scroll = p.family == "Mouse"
            && stored
                .as_ref()
                .is_some_and(|b| self.shortcuts.proposed_scroll(b));
        let saved = if scroll {
            self.start_scroll_save(write.take(), next, &input.id)
        } else {
            self.commit_button_link(stored.as_ref(), Some(next))
        };
        if saved {
            self.desk.changes.saved = true;
            self.product.editing = None;
            if scroll {
                self.product.live = None;
                self.resume.revision = revision;
            } else if let Some(job) = write {
                self.product.live = None;
                let pending = if let Job::Button(t, Some(edit), ..) = &job
                    && edit.binding.kind == ActionKind::Perfect180
                {
                    self.library
                        .products
                        .get(&p.model)
                        .and_then(|s| crate::catalog::turn::Pending::stage(*t, &input.id, s))
                } else {
                    None
                };
                let idle = self.pending.is_none();
                self.send_catalog_button(job);
                if idle && self.pending.is_some() {
                    self.pending_turn = pending;
                    self.resume.revision = revision;
                }
            } else if inactive.is_some() {
                self.hardware.message =
                    "Draft saved. Reopen the button and approve the shortcut to start playback."
                        .into();
            } else if route.is_some_and(inputs::Route::local) {
                self.saved_input_layer(p, &[&input.id], layer == 1);
            } else {
                self.hardware.message = "Local profile saved. Device unchanged.".into();
                if set && route.is_none() && crate::game_keys::assignments::available(p, input) {
                    let panel = if crate::game_keys::mouse_ports::physical_only(p, input)
                        && !crate::game_keys::mouse_ports::disabled_wheel(
                            p.pid,
                            &input.id,
                            &self.product.draft,
                        ) {
                        "Buttons on this mouse"
                    } else if p.family == "Mouse" {
                        "Local button playback"
                    } else {
                        "Local key playback"
                    };
                    self.saved_input_draft(p.pid, panel);
                }
            }
        }
    }

    pub(super) fn edit_input(&mut self, ctx: &Context, p: &Product, input: &Input) {
        if let Some(s) = headset::input(p, &input.id) {
            self.edit_headset_input(ctx, p, s);
            return;
        }
        let route = inputs::route(p, input);
        if !input.assignment_allowed(p)
            || self.product.layer != 0 && route.is_some_and(|r| !r.local_layers(p.model))
        {
            self.edit_special(ctx, p, input);
            return;
        }
        let layer = self.product.layer;
        let dynamic = layer == 0
            && (crate::game_keys::depth::editable(p, input)
                || crate::game_keys::depth::stages::available(p, input));
        use crate::game_keys::pad::Port;
        let ports = [Port::Controller, Port::Joystick]
            .map(|port| (layer == 0 && port.editable(p, input)).then_some(port));
        if dynamic && self.product.depth.is_some() {
            self.edit_strokes(ctx, p, input);
            return;
        }
        let target = buttons::physical(p, &input.input, &input.view)
            .filter(|_| route.is_none())
            .map(|id| buttons::Target {
                pid: p.pid,
                id,
                shift: layer == 1,
            });
        let current = self.library.products.get(&p.model).is_some_and(|profiles| {
            profiles.entries[&profiles.selected][layer].contains_key(&input.id)
        });
        let mut button = ButtonState::capture(self, p.pid, target);
        let mut save = None;
        let local_profile = self.live_catalog_profile(p.pid);
        let preview = self.catalog_preview(p.pid) && !local_profile;
        if current || preview || target.is_none() {
            self.product.initial_read = false;
        }
        if let Some((_, report)) = button.baseline
            && std::mem::take(&mut self.product.initial_read)
            && let Some(binding) = Binding::from_report(&report)
            && !binding.kind.is_macro()
            && defaults::allows_extra(p, &input.id, layer == 1, &binding)
        {
            self.desk.changes = Default::default();
            self.product.draft = Assignment {
                binding,
                name: None,
            };
        }
        let wheel = (layer == 0)
            .then(|| shortcuts::dials::Wheel::detect(p, input))
            .flatten();
        let mut kinds = Self::layer_kinds(p, input, route, layer == 1);
        let protected = crate::game_keys::assignments::protected(p, input);
        // A protected host source can still be remapped by the keyboard.
        // Keep any such editor, and always allow removing an old local edit.
        let reserved = protected
            && crate::game_keys::assignments::board(p)
            && target.is_none()
            && buttons::stored_address(p, input).is_none()
            && !dynamic
            && !ports.iter().any(Option::is_some)
            && wheel.is_none();
        if reserved {
            kinds.clear();
        }
        let mut cancel = false;
        let row = self.function_row(p, None);
        let local_input = route.is_some() || crate::game_keys::assignments::available(p, input);
        let software_clutch = Self::software_clutch_available(p, input, route, &kinds);
        let offered = Self::clutch_menu_kinds(&kinds, software_clutch);
        let display_kind = if software_clutch
            && self.software_clutch_binding(p.model, &self.product.draft.binding)
        {
            ActionKind::DpiClutch
        } else if kinds.contains(&ActionKind::Dpi)
            && Self::software_fly_available(p, input, route, &kinds)
            && self.software_fly_binding(p.model, &self.product.draft.binding)
        {
            ActionKind::Dpi
        } else {
            self.product.draft.binding.kind
        };
        let drawer = assignment::Drawer {
            id: Id::new(("assign-input", p.pid, &input.id, layer)),
            current: self.product.draft.binding.clone(),
            title: &hand::caption(
                p,
                hand::physical(self.mouse_left_handed(p), &p.layout().buttons, input),
            ),
            display_kind,
            types: &offered,
            pid: p.pid,
            model: p.model,
            local: local_input,
            wheel: wheel.map(|w| w.roller),
            dynamic,
            ports,
            restore: !reserved && route.is_none() && row.factory(p, input, layer == 1).is_some(),
            menu: defaults::menu(p.model, &input.id).filter(|_| !reserved),
        };
        self.desk.changes.begin(
            drawer.id,
            &self.product.draft.binding,
            self.product.draft.name.as_deref(),
        );
        let close = drawer.show(ctx, self, |app, ui, footer, next| {
            use assignment::{Pick, Tab};
            if protected {
                caption(
                    ui,
                    trf!(
                        "{0} is reserved during local playback. Choose another key for a desktop shortcut.",
                        crate::i18n::input_caption(&input.label)
                    ),
                );
                if reserved {
                    if current {
                        ui.label(assignment_text(&app.product.draft, p));
                        if app.load_error.is_none()
                            && ui.link(tr("Clear local assignment")).clicked()
                        {
                            save = Some(Save::Clear);
                        }
                    }
                    cancel = command(footer, tr("Close")).clicked();
                    return;
                }
            }
            if next.is_some() {
                app.product.grouped = None;
            }
            if let Some(Pick::Tab(Tab::Pad(port))) = &next
                && ports.contains(&Some(*port))
            {
                app.product.initial_read = false;
                app.product.pad = Some(analog::Editor::new(*port, &app.library, p, input));
            }
            if let Some(ed) = app.product.pad.take() {
                cancel = app.pad_editor(ui, footer, p, input, ed);
                return;
            }
            if let Some(group) = wheel {
                if matches!(next, Some(Pick::Tab(Tab::Wheel(_)))) {
                    app.product.initial_read = false;
                    app.product.grouped = Some(app.wheel_mode(p, group));
                }
                if let Some(mode) = app.product.grouped {
                    cancel = app.wheel_editor(ui, footer, p, group, mode);
                    return;
                }
            }
            let depth = matches!(next, Some(Pick::Tab(Tab::Depth)));
            if let Some(choice) = next {
                app.product.initial_read = false;
                match choice {
                    Pick::Tab(Tab::Output(ActionKind::DpiClutch)) if software_clutch => {
                        app.pick_software_clutch(p);
                    }
                    Pick::Tab(Tab::Output(kind)) => {
                        Self::select_output(&mut app.product.draft, p, kind)
                    }
                    Pick::Tab(Tab::Original) => {
                        if let Some(default) = row.factory(p, input, layer == 1) {
                            app.product.draft = default;
                        }
                    }
                    Pick::Set(binding, name) => app.product.draft = Assignment { binding, name },
                    _ => {}
                }
                app.route_catalog_macro(p, input);
            }
            if layer == 1 {
                overline(ui, "Hypershift");
            }
            let before = app.product.draft.clone();
            if dynamic && app.open_stroke_editor(ui, p, input, depth) {
                return;
            }
            if route.is_none()
                && let Some(original) = row.factory(p, input, layer == 1)
                && {
                    let label = if crate::game_keys::mouse_ports::tilt_input(p.pid, &input.id) {
                        hand::caption(p, input)
                    } else {
                        assignment_text(&original, p)
                    };
                    small(ui, trf!("Default · {0}", label))
                    .on_hover_text(tr("Restore the factory action on Save"))
                    .clicked()
                }
            {
                app.reset_assignment_link();
                app.product.initial_read = false;
                app.product.draft = original;
            }
            let choice = app.assignment_actions(
                ui,
                local_input,
                profiles::Group::Catalog(p.model).editor_pid(),
                &app.product.draft.binding.clone(),
                software_clutch,
            );
            if let Some(b) = choice {
                app.product.draft.binding = b;
                app.product.draft.name = None;
            }
            app.catalog_button_controls(ui, p, input, route, &kinds);
            let turn_valid = app.turn_controls(ui, p, input, layer);
            let overlay = app.live_button_owner(p.pid).map(str::to_owned);
            let draft = &app.product.draft;
            if *draft != before || app.shortcuts.unfinished() {
                app.product.initial_read = false;
            }
            let local = if route.is_none() && crate::game_keys::assignments::available(p, input) {
                crate::game_keys::assignments::validate(
                    p,
                    input,
                    layer == 1,
                    draft,
                    &app.library.macros,
                )
                .map(Some)
            } else {
                route
                    .map(|r| {
                        crate::catalog::onboard::local::validate_layer(
                            p,
                            r,
                            layer == 1,
                            draft,
                            &app.library.macros,
                        )
                    })
                    .transpose()
            };
            if let Err(e) = &local {
                caption(ui, notice(format!("{e:#}")));
            }
            let action = &draft.binding;
            let sequence = draft
                .name
                .as_ref()
                .and_then(|n| app.library.macros.iter().find(|s| &s.name == n));
            let valid = Self::valid_input_action(
                p,
                input,
                layer,
                route,
                &kinds,
                action,
                sequence.is_some(),
            );
            let playback = sequence
                .map(|s| s.playable_on(p.pid, &app.library.macros))
                .transpose();
            let needs_trigger = input.requires_macro_shortcut(p);
            let inactive = if needs_trigger && app.load_error.is_none() {
                app.shortcuts.unapproved_macro(action)
            } else {
                None
            };
            let live = button.baseline.filter(|(_, old)| {
                !preview
                    && playback.is_ok()
                    && inactive.is_none()
                    && !(needs_trigger && action.kind.is_macro())
                    && (!local_profile || old[0] != 22 && action.kind != ActionKind::Perfect180)
            });
            let busy = target.is_some() && button.busy(app);
            let needs_button = app.shortcuts.wait_for_scroll_button(
                action,
                p.family == "Mouse" && (live.is_none() || app.hardware.arrival(p.pid).is_none()),
            );
            let blocked = app
                .load_error
                .as_deref()
                .or_else(|| {
                    (!local_input && buttons::exceeds_payload(p, input, action))
                        .then(assignment::turbo_key_limit)
                })
                .or_else(|| app.shortcuts.blocker())
                .or_else(|| {
                    busy.then_some(tr(
                        "Waiting for the device. Try again when the current operation finishes.",
                    ))
                })
                .or_else(|| {
                    (!turn_valid).then_some(tr("Finish setting up the game for this turn."))
                })
                .or_else(|| {
                    local
                        .is_err()
                        .then_some(tr("Check the local action above."))
                })
                .or_else(|| {
                    (!valid).then_some(if needs_trigger && action.kind.is_macro() {
                        tr("Choose Play in UnSynapsed and then Use macro to create the shortcut.")
                    } else if action.kind.is_macro() {
                        tr("Choose a local macro first.")
                    } else {
                        tr("Choose a valid action for this input.")
                    })
                });
            let enabled = blocked.is_none();
            let changed_game = action.kind == ActionKind::Perfect180
                && app.product.turn.as_ref().is_some_and(|g| {
                    *g != app
                        .library
                        .products
                        .get(&p.model)
                        .and_then(|s| crate::catalog::turn::Game::saved(s, &input.id, layer == 1))
                        .cloned()
                        .unwrap_or_default()
                });
            app.desk.changes.note(
                action,
                draft.name.as_deref(),
                app.shortcuts.proposed() || changed_game,
                enabled,
            );
            let kind = if inactive.is_some() {
                assignment::SaveKind::Draft
            } else if live.is_some() {
                assignment::SaveKind::Device
            } else {
                assignment::SaveKind::Local
            };
            let (cancelled, save_button) =
                assignment::save_actions(footer, kind, inactive.is_some() || enabled);
            cancel |= cancelled;
            if let Some(local_macro) = inactive.as_ref() {
                if save_button
                    .on_hover_text(tr("Keep the macro in the local profile. Reopen the button to approve playback. The device stays unchanged."))
                    .clicked()
                {
                    save = Some(Save::Draft(local_macro.clone()));
                }
            } else {
                let save_button = if let Some(reason) = blocked {
                    save_button.on_disabled_hover_text(reason)
                } else {
                    save_button
                };
                if app.desk.changes.requested(
                    save_button.clicked(),
                    enabled,
                    layer == 0 && action.kind == ActionKind::HyperShift,
                ) {
                    save = Some(match live {
                        Some((target, old)) => Save::Device(
                            target,
                            buttons::Edit {
                                old,
                                upload: None,
                                profile: app
                                    .library
                                    .products
                                    .get(&p.model)
                                    .map_or_else(|| "Default".into(), |s| s.selected.clone()),
                                overlay,
                                binding: draft.binding.clone(),
                                sequence: playback
                                    .as_ref()
                                    .ok()
                                    .and_then(|s| s.as_deref().cloned()),
                            },
                        ),
                        None => Save::Local,
                    });
                }
            }
            if inactive.is_some() {
                caption(
                    ui,
                    tr(
                        "Save Draft keeps this macro in your local profile. Reopen the button and approve playback to activate it.",
                    ),
                );
            } else if let Some(reason) = blocked
                && (app.load_error.is_some()
                    || busy
                    || needs_button
                    || !valid && local.is_ok() && !app.shortcuts.unfinished())
            {
                caption(ui, notice(reason));
            }
            if current && !busy && ui.link(tr("Clear local assignment")).clicked() {
                save = Some(Save::Clear);
            }
            if let Some(t) = target {
                ui.separator();
                overline(ui, tr("On device"));
                if let Err(e) = &playback {
                    caption(ui, trf!("Local only · {0}", notice(format!("{e:#}"))));
                }
                button.status(app, ui, t, kind, preview, needs_button);
            } else {
                app.local_input_notice(ui, p, input, layer, route, preview);
            }
        });
        if let Some(save) = save {
            let replace_stroke = dynamic || ports.iter().any(Option::is_some);
            self.commit_input(p, input, layer, route, replace_stroke, save);
        } else if let Some(job) = button.read {
            self.product.live = None;
            self.send_catalog_button(job);
        }
        if cancel
            || (close && !self.defer_assignment(assignment::Leave::Close))
            || self.product.editing.is_none()
        {
            self.product.close_assignment();
            self.reset_assignment_link();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn local_saves_identify_the_correct_playback_panel_without_starting_it() -> anyhow::Result<()> {
        for (pid, id, kind, panel) in [
            (
                0x011a,
                "DKM_M_01",
                ActionKind::Shortcut,
                "Local key playback",
            ),
            (0x011b, "KEY_A", ActionKind::Shortcut, "Local key playback"),
            (
                0x003f,
                "ScrollRight",
                ActionKind::Shortcut,
                "Buttons on this mouse",
            ),
            (
                0x003f,
                "ScrollUp",
                ActionKind::Disabled,
                "Local button playback",
            ),
        ] {
            let dir = tempfile::tempdir()?;
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            let p = &PRODUCTS[&pid];
            app.hardware.select(pid);
            app.page = Screen::Product;
            app.product.select(p);
            let input = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            let mut binding = Binding::new(kind);
            if kind == ActionKind::Shortcut {
                binding.value = 4;
            }
            app.product.draft = Assignment {
                binding,
                name: None,
            };
            unsynapsed_engine::simulation::with_library_root(dir.path(), || {
                app.commit_input(p, input, 0, None, false, Save::Local);
            });
            assert!(app.library.products[&p.model].entries["Default"][0].contains_key(id));
            for &lang in Language::ALL {
                lang.activate();
                let text = app.last_save_summary(pid, None).unwrap();
                assert!(
                    text.contains(tr(panel)) && text.contains(tr("Customize")),
                    "{pid:04X} {id} {text}"
                );
            }
            assert!(app.pending.is_none() && app.confirmation.is_none());
            app.library.products.get_mut(&p.model).unwrap().selected = "Other".into();
            assert!(app.last_save_summary(pid, None).is_none());
        }
        Ok(())
    }
}

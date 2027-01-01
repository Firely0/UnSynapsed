//! A picker can return both a shortcut destination and a direct binding
//! if two controls are activated in one frame. The drawer gives the
//! destination priority and handles Save separately.
use super::*;

impl App {
    pub(super) fn single_key_alternative(&self, ui: &mut Ui) -> Option<Binding> {
        if !self.trigger_can_hold() || (self.page == Screen::Product && !self.catalog_key_allowed())
        {
            return None;
        }
        let name = self.shortcuts.inline.sequence.as_deref()?;
        self.revisions().get(name)?;
        let seq = self.library.macros.iter().find(|s| s.name == name)?;
        let single = single_key(
            &seq.steps,
            self.shortcuts.inline.method,
            self.global_links(),
        )?;
        let key = crate::bindings::key_name(single.value as u8);
        ui.separator();
        caption(
            ui,
            tr(
                "For a single key, hold the button to hold the key. This replaces the macro assignment and its timing on Save.",
            ),
        );
        ui.button(trf!("Use keyboard function · {0}", key))
            .clicked()
            .then_some(single)
    }

    pub(super) fn profile_assignment_picker(
        &mut self,
        ui: &mut Ui,
        local: bool,
        model: u16,
    ) -> (Option<Destination>, Option<Binding>) {
        let mut chosen = self
            .switch_profile_picker(ui, model)
            .map(Destination::Local);
        let targets = self
            .stored_choices()
            .into_iter()
            .filter(|s| s.model == model)
            .collect::<Vec<_>>();
        let native = !local
            && crate::catalog::onboard::MODELS
                .get(&model)
                .is_some_and(|s| s.slots > 1 && s.navigation.contains('S'));
        if targets.is_empty() {
            caption(
                ui,
                tr("Store profiles on the device to choose one by name."),
            );
            return (chosen, None);
        }
        let actions = self.destinations();
        let draft = &mut self.shortcuts.inline;
        let by_slot = |slot: &Slot| targets.iter().find(|s| slot.matches(&s.slot));
        let selected = draft.slot.as_ref().and_then(by_slot);
        ComboBox::from_id_salt("profile-target")
            .width(ui.available_width())
            .truncate()
            .selected_text(selected.map_or(tr("Choose a profile"), |s| s.name.as_str()))
            .show_ui(ui, |ui| {
                for dest in &targets {
                    let title = trf!("{0} · Slot {1}", dest.name, dest.slot.id);
                    ui.selectable_value(&mut draft.slot, Some(dest.slot.clone()), title);
                }
            });
        with_lighting(ui, &mut draft.scene, &actions);
        let hardware = native && draft.scene.is_none();
        if hardware {
            caption(
                ui,
                tr("This device can switch to the slot with UnSynapsed closed."),
            );
        } else {
            caption(
                ui,
                tr("UnSynapsed must be running to activate this shortcut."),
            );
        }
        // A click in this frame can change the selected slot.
        let selected = draft.slot.as_ref().and_then(by_slot);
        let light_ok = draft.scene.as_ref().is_none_or(|(output, title)| {
            actions.iter().any(|(d, _)| {
                matches!(
                    d,
                    Destination::Lighting { target, name }
                        if target == output && name == title
                )
            })
        });
        if primary(ui, tr("Use profile"), light_ok && selected.is_some())
            && let Some(target) = selected
        {
            if hardware {
                let mut binding = Binding::new(ActionKind::ProfileSlot);
                binding.value = target.slot.id.into();
                return (chosen, Some(binding));
            }
            chosen = Some(Destination::Profile {
                model,
                slot: target.slot.clone(),
                scene: draft.scene.clone(),
            });
        }
        (chosen, None)
    }

    pub(super) fn global_brightness_picker(&self, ui: &mut Ui) -> Option<Destination> {
        caption(
            ui,
            tr(
                "Adjust all available Chroma outputs. Each turn changes live brightness by 1%. Saved profiles stay unchanged.",
            ),
        );
        let available = !self.brightness_targets().is_empty() || self.has_live_light();
        if !available {
            caption(ui, tr("Connect a supported lighting device first."));
        }
        let mut chosen = None;
        for action in backlight::Action::ALL {
            if ui
                .add_enabled(available, Button::new(brightness::label(action)))
                .clicked()
            {
                chosen = Some(Destination::GlobalBrightness(action));
            }
        }
        chosen
    }

    pub(super) fn text_assignment_picker(&mut self, ui: &mut Ui) -> Option<Destination> {
        let mut block = self.shortcuts.inline.block.take()?;
        block.editor(ui);
        let conflict = self
            .global_links()
            .iter()
            .any(|l| l.enabled && l.chord == playback::PASTE);
        if conflict {
            caption(
                ui,
                tr("Remove the shortcut assigned to Paste in App Shortcuts first."),
            );
        }
        if primary(ui, tr("Use text"), block.valid() && !conflict) {
            Some(Destination::Text(block))
        } else {
            self.shortcuts.inline.block = Some(block);
            None
        }
    }

    pub(super) fn keymap_assignment_picker(
        &mut self,
        ui: &mut Ui,
        current: &Binding,
    ) -> Option<Destination> {
        let previous = self
            .shortcuts
            .inline
            .previous
            .as_ref()
            .or_else(|| {
                self.global_links()
                    .iter()
                    .find(|l| l.chord.binding() == *current)
            })
            .map(|l| l.action.clone());
        let profile = self
            .library
            .products
            .get(&crate::catalog::onboard::joystick::PID);
        self.shortcuts
            .inline
            .maps
            .show(ui, profile, previous.as_ref())
    }

    pub(super) fn sensitivity_assignment_picker(
        &self,
        ui: &mut Ui,
        model: u16,
    ) -> Option<Destination> {
        let mut chosen = None;
        caption(ui, tr("Choose an action. UnSynapsed must be running."));
        // Resolve the same device as App Shortcuts. Never substitute a
        // second mouse for an absent or ambiguous sensor. Wheel motion
        // needs a verified live button, unavailable on these inputs.
        if let Some(sensor) = self.shortcut_sensor(model) {
            for action in sensitivity::choices(sensor, self.trigger_can_hold(), false) {
                if ui.button(notice(action.label())).clicked() {
                    chosen = Some(Destination::Sensitivity { model, action });
                }
            }
            if sensor.accepts(Adjustment::OnTheFly) {
                caption(
                    ui,
                    tr(
                        "For on-the-fly sensitivity, assign a key in App Shortcuts and hold it while scrolling.",
                    ),
                );
            }
        } else {
            caption(
                ui,
                tr("Connect one mouse of this model to choose a sensitivity action."),
            );
        }
        chosen
    }

    pub(super) fn device_assignment_picker(
        &self,
        ui: &mut Ui,
        panel: Extra,
        model: u16,
    ) -> (Option<Destination>, Option<Binding>) {
        let mut chosen = None;
        let mut binding = None;
        caption(ui, tr("Choose an action. UnSynapsed must be running."));
        let mut found = false;
        if matches!(panel, Extra::Devices)
            && let Some(target) = self.switch_profile_picker(ui, model)
        {
            chosen = Some(Destination::Local(target));
        }
        for (action, title) in self
            .destinations()
            .into_iter()
            .filter(|(action, _)| match panel {
                Extra::Lighting => {
                    matches!(action, Destination::Lighting { .. } | Destination::Room(_))
                }
                // New mouse-wheel triggers are created only
                // from a held mouse button. Explicit global
                // shortcuts remain available below.
                _ => {
                    (!matches!(
                        action,
                        Destination::Hypershift { .. }
                            | Destination::Sensitivity {
                                action: Adjustment::Clutch(_),
                                ..
                            }
                    ) || self.trigger_can_hold())
                        && !matches!(action, Destination::Macro { .. })
                        && action.wheel_model().is_none()
                }
            })
        {
            found = true;
            if ui.button(title).clicked() {
                chosen = Some(action);
            }
        }
        if matches!(panel, Extra::Devices) {
            // Mouse Button 6 is offered by Mouse Function only. That
            // picker checks the input route and reuses this model's
            // trigger without exposing it on unrelated devices.
            let mut available = self
                .global_links()
                .iter()
                .filter(|l| {
                    l.enabled
                        && !l.mouse6()
                        && (!matches!(l.action, Destination::Hypershift { .. })
                            || self.trigger_can_hold())
                        && !matches!(
                            l.action,
                            Destination::WheelButton(_)
                                | Destination::NextPad { .. }
                                | Destination::CameraView(_)
                        )
                        && !self.shortcuts.registry.errors.contains_key(&l.chord)
                })
                .peekable();
            if available.peek().is_some() {
                ui.separator();
                heading(ui, tr("APP SHORTCUTS"));
            }
            for l in available {
                let title = self.shortcut_title(&l.action);
                found = true;
                if ui
                    .button(format!("{title} · {}", l.chord.label()))
                    .clicked()
                {
                    binding = Some(l.chord.binding());
                }
            }
        }
        if !found {
            caption(
                ui,
                match panel {
                    Extra::Lighting => tr("Save a lighting scene first."),
                    _ => tr("Connect a device with a stored profile, or save a lighting scene."),
                },
            );
        }
        (chosen, binding)
    }
}

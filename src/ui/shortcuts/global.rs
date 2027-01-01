//! App Shortcuts. Take one snapshot for the list and picker, then save
//! the links before committing any lighting changes for those links.
use super::*;
use crate::catalog::levels::surround::broadcast::Bank as MixerBank;

impl App {
    pub(in crate::ui) fn global_shortcuts(&mut self, ui: &mut Ui) {
        let mut next = self.global_links().to_vec();
        let record = self.editor.record.shortcut;
        let reserved = self.record_reservations();

        let choices = Choices::new(self);
        let mut save_lights = None;
        compact_card(ui, |ui| {
            self.shortcut_header(ui, choices.portal);
            if self.shortcuts.show_test(ui, &next) {
                return;
            }
            self.shortcut_rows(ui, &mut next, &choices, record);
            let local_ok = self.pick_local_shortcut(ui);
            if let Some(mut draft) = self.shortcuts.editing.take() {
                ui.separator();
                let mut close = false;

                draft.pick_action(ui, &choices);
                let text_ok = draft.text_allowed(ui, &next);
                let valid_clutch = draft
                    .action
                    .as_mut()
                    .is_none_or(|a| sensitivity::editor(ui, a, draft.key));
                let used = next
                    .iter()
                    .any(|l| Some(l.chord) != draft.old && l.conflicts(draft.key, false));
                let recording = reserved.contains(&Some(draft.key));

                let approved = self.review_global_action(ui, &mut draft, &next, &choices);
                if used {
                    ui.label(tr("This key combination already has an action."));
                }
                if recording {
                    ui.colored_label(Color32::LIGHT_RED, Self::recording_reservation(draft.key));
                }
                if !draft.key.valid() {
                    ui.label(tr("Use Ctrl, Alt or Super with letters and numbers."));
                }
                #[cfg(target_os = "macos")]
                let approved = if crate::catalog::onboard::local::supports_key(draft.key.usage) {
                    approved
                } else {
                    // A saved shortcut from another desktop can still be
                    // reviewed and reassigned to a local key.
                    ui.label(tr("This key has no macOS equivalent."));
                    false
                };
                #[cfg(target_os = "linux")]
                let approved = if self.shortcuts.registry.wayland_source().is_some()
                    && !crate::hotkeys::wayland::usb_trigger(draft.key)
                {
                    caption(ui, tr(crate::hotkeys::wayland::FUNCTION_ONLY));
                    false
                } else {
                    approved
                };
                #[cfg(target_os = "linux")]
                if choices.portal
                    && draft.key.mods != 0
                    && matches!(draft.action, Some(Destination::Local(_)))
                {
                    caption(ui, tr("Choose a function key without modifiers."));
                }
                #[cfg(target_os = "linux")]
                let approved = approved
                    && (!choices.portal
                        || draft
                            .action
                            .as_ref()
                            .and_then(Destination::portal_kind)
                            .is_some_and(|kind| kind.accepts(draft.key)));
                let scope = draft
                    .lights
                    .draw(self, ui, draft.key, draft.action.as_ref());
                ui.horizontal_wrapped(|ui| {
                    close = command(ui, tr("Cancel")).clicked();
                    if ui
                        .push_id(scope, |ui| {
                            primary(
                                ui,
                                tr("Save"),
                                draft.picker.is_none()
                                    && local_ok
                                    && valid_clutch
                                    && text_ok
                                    && approved
                                    && draft.key.valid()
                                    && !used
                                    && !recording
                                    && draft.action.is_some(),
                            )
                        })
                        .inner
                        && let Some(a) = &draft.action
                    {
                        let link = Link {
                            chord: draft.key,
                            enabled: true,
                            action: a.clone(),
                        };
                        save_lights = Some((link.clone(), std::mem::take(&mut draft.lights)));
                        if let Some(i) = next
                            .iter()
                            .position(|existing| Some(existing.chord) == draft.old)
                        {
                            next[i] = link;
                        } else {
                            next.push(link);
                        }
                        close = true;
                    }
                });
                if !close {
                    self.shortcuts.editing = Some(draft);
                }
            } else if next.len() < 64
                && ui
                    .add(Raised(
                        Button::new(tr("Add shortcut")).min_size(vec2(ui.available_width(), 28.)),
                        false,
                    ))
                    .clicked()
            {
                let unavailable = self.unavailable_chords();
                let key = (0..8)
                    .flat_map(|mods| (104..=115).map(move |usage| Chord { mods, usage }))
                    .find(|k| {
                        crate::catalog::onboard::local::supports_key(k.usage)
                            && !unavailable.contains(k)
                            && !next.iter().any(|l| l.conflicts(*k, false))
                    })
                    .unwrap_or(Chord { usage: 58, mods: 7 });
                self.shortcuts.editing = Some(Draft {
                    old: None,
                    key,
                    action: None,
                    picker: None,
                    query: String::new(),
                    lights: Default::default(),
                });
            }
        });
        if next != self.global_links() {
            if !Link::valid(&next) || !self.save_global_links(next) {
                return;
            }
            self.shortcuts.sequences.clear();
        }
        if let Some((link, lights)) = save_lights
            && self.global_links().contains(&link)
        {
            self.shortcuts.levels.clear();
            self.shortcuts.room.commit(link, lights);
        }
    }

    fn shortcut_header(&mut self, ui: &mut Ui, portal: bool) {
        heading(ui, tr("Global shortcuts"));
        self.pad_shortcut_card(ui);
        #[cfg(target_os = "linux")]
        if portal {
            self.wayland_sources(ui);
            if self
                .shortcuts
                .registry
                .errors
                .values()
                .any(|e| e != crate::hotkeys::wayland::PENDING)
                && small(ui, tr("Retry Wayland access")).clicked()
            {
                self.shortcuts
                    .registry
                    .prepare_portal(&self.wake, BTreeSet::new());
            }
        }
        if !portal {
            caption(
                ui,
                tr(
                    "Use a keyboard shortcut or the same Hotkey on a Stream Deck. Keep UnSynapsed running, even in the tray.",
                ),
            );
        }
    }

    fn shortcut_rows(
        &mut self,
        ui: &mut Ui,
        next: &mut Vec<Link>,
        choices: &Choices,
        record: Option<Chord>,
    ) {
        let mut remove = None;
        if next
            .iter()
            .any(|link| matches!(link.action, Destination::Macro { .. }))
        {
            macro_notice(ui);
        }
        #[cfg(windows)]
        if next.iter().any(|link| {
            link.enabled
                && link.chord.mods == 0
                && matches!(
                    link.action,
                    Destination::Macro { .. } | Destination::HorizontalScroll { .. }
                )
        }) {
            caption(
                ui,
                tr(
                    "Shortcuts without modifiers may not work while you hold Shift, Ctrl, Alt or Win.",
                ),
            );
        }
        for (i, link) in next.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut link.enabled, link.chord.label());
                    let label = ui.label(choices.label(&link.action));
                    if let Destination::Launch(a) = &link.action {
                        label.on_hover_text(a.display());
                    }
                    if !matches!(
                        link.action,
                        Destination::MouseButton6 { .. }
                            | Destination::HorizontalScroll { .. }
                            | Destination::WheelButton(_)
                    ) && small(ui, tr("Edit")).clicked()
                    {
                        self.shortcuts.editing = Some(Draft {
                            old: Some(link.chord),
                            key: link.chord,
                            action: Some(link.action.clone()),
                            picker: None,
                            query: String::new(),
                            lights: Default::default(),
                        });
                    }
                    if small(ui, tr("Remove")).clicked() {
                        remove = Some(i);
                    }
                });
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                self.wheel_access_option(ui, link);
                self.shortcut_lights_status(ui, link);
                if let Some(report) = &self.shortcuts.last_macro
                    && let Some(message) = report.message(link)
                {
                    caption(ui, format!("#{} · {message}", self.shortcuts.macro_attempt));
                }
                if link.mouse6() && !playback::Session::supports_button6() {
                    caption(
                        ui,
                        tr("Mouse Button 6 needs a free extended function key on Linux or macOS."),
                    );
                }
                if let Some(key) = record.filter(|&key| link.enabled && link.conflicts(key, false))
                {
                    ui.colored_label(Color32::LIGHT_RED, macros::record_conflict_warning(key));
                }
                if let Some(e) = self.shortcuts.registry.errors.get(&link.chord) {
                    #[cfg(target_os = "linux")]
                    if e == crate::hotkeys::wayland::PENDING {
                        caption(ui, notice(e));
                        return;
                    }
                    ui.colored_label(Color32::LIGHT_RED, notice(e));
                }
            });
        }
        if let Some(i) = remove {
            next.remove(i);
            self.shortcuts.editing = None;
        }
    }

    fn pick_local_shortcut(&mut self, ui: &mut Ui) -> bool {
        if self.shortcuts.editing.is_some()
            && let Some(local) = self.local_profile_picker(
                ui,
                self.shortcuts
                    .editing
                    .as_ref()
                    .and_then(|draft| match &draft.action {
                        Some(Destination::Local(target)) => Some(target.as_ref()),
                        _ => None,
                    }),
                None,
            )
            && let Some(draft) = &mut self.shortcuts.editing
        {
            draft.action = Some(Destination::Local(local));
            draft.picker = None;
        }
        self.shortcuts.editing.as_ref().is_none_or(|draft| {
            if let Some(Destination::Local(target)) = &draft.action
                && let Err(err) = self.check_local_profile(target, Some(draft.key))
            {
                caption(ui, notice(format!("{err:#}")));
                return false;
            }
            true
        })
    }

    fn review_global_action(
        &self,
        ui: &mut Ui,
        draft: &mut Draft,
        next: &[Link],
        choices: &Choices,
    ) -> bool {
        let Some(action) = &draft.action else {
            return true;
        };
        match action {
            Destination::Macro { .. } => self.review_global_macro(ui, draft, next, choices),
            Destination::Combined(_) => {
                caption(
                    ui,
                    tr(
                        "Choose a function key on its own. Edit the key and mouse commands in Customize.",
                    ),
                );
                draft.key.mods == 0
            }
            Destination::CameraView(view) => {
                caption(ui, tr(camera::RECALL));
                let duplicate = next.iter().any(|link| {
                    Some(link.chord) != draft.old
                        && matches!(&link.action, Destination::CameraView(v) if view.same_slot(v))
                });
                if duplicate {
                    caption(ui, tr("Edit the existing shortcut for this view."));
                }
                !duplicate && choices.contains(action)
            }
            Destination::NextPad { .. } => choices.contains(action),
            Destination::Keymap { action, .. } => {
                if matches!(action, MapAction::Hold(_)) {
                    caption(
                        ui,
                        tr("Choose a function key without modifiers. Release it to switch back."),
                    );
                }
                action.valid(draft.key.mods)
            }
            Destination::Hypershift { .. } => {
                caption(
                    ui,
                    tr("Choose a function key without modifiers. Release it to switch back."),
                );
                caption(
                    ui,
                    tr(
                        "Save Hypershift assignments on this device. This shortcut holds that layer during local playback.",
                    ),
                );
                draft.key.mods == 0
            }
            _ => true,
        }
    }

    fn review_global_macro(
        &self,
        ui: &mut Ui,
        draft: &mut Draft,
        next: &[Link],
        choices: &Choices,
    ) -> bool {
        let Some(Destination::Macro {
            name,
            revision,
            method,
        }) = &mut draft.action
        else {
            return false;
        };
        let structured = self
            .library
            .macros
            .iter()
            .find(|m| &m.name == name)
            .is_some_and(|m| matches!(m.steps.first(), Some(Step::Part(_))));
        if !structured {
            // Keep device-only options editable on links already made
            // in Customize. Global shortcuts do not offer these.
            let existing = draft
                .old
                .and_then(|chord| next.iter().find(|l| l.chord == chord))
                .and_then(|l| {
                    if let Destination::Macro { method, .. } = l.action {
                        Some(method)
                    } else {
                        None
                    }
                });
            playback_editor(
                ui,
                method,
                existing == Some(Playback::Held),
                true,
                existing == Some(Playback::Queue),
            );
        }
        let current = choices.has_macro(name, revision);
        let mut triggers = next
            .iter()
            .filter(|l| l.enabled && Some(l.chord) != draft.old)
            .map(|l| l.chord)
            .collect::<Vec<_>>();
        triggers.push(draft.key);
        let check = playback::check(name, &self.library.macros, *revision, &triggers);
        if let Err(e) = &check {
            caption(ui, notice(e.to_string()));
        }
        if self
            .shortcuts
            .revisions
            .get()
            .is_some_and(|r| r.text.contains(revision))
        {
            caption(ui, text_route(true));
        }
        caption(
            ui,
            tr(
                "Use a function key on its own. Changing the active app stops playback and clears the queue. After an edit, reselect the macro to approve its new actions.",
            ),
        );
        draft.key.mods == 0
            && current
            && check.is_ok()
            && (!structured || *method == Playback::Once)
    }
}

impl Draft {
    fn pick_action(&mut self, ui: &mut Ui, choices: &Choices) {
        if let Some((usage, mods)) = keyboard::global_field(ui, &self.key.label(), |usage, mods| {
            Chord { usage, mods }.valid() && crate::catalog::onboard::local::supports_key(usage)
        }) {
            self.key = Chord { usage, mods };
        }
        ui.horizontal_wrapped(|ui| {
            for (i, &modifier) in MODS.iter().enumerate().take(4) {
                if ui
                    .selectable_label(self.key.mods & (1 << i) != 0, modifier)
                    .clicked()
                {
                    self.key.mods ^= 1 << i;
                }
            }
            ComboBox::from_id_salt("global-key")
                .selected_text(key_name(self.key.usage))
                .width(98.)
                .show_ui(ui, |ui| {
                    for usage in (58..=68).chain(104..=115).chain(4..=39) {
                        if crate::catalog::onboard::local::supports_key(usage) {
                            ui.selectable_value(&mut self.key.usage, usage, key_name(usage));
                        }
                    }
                });
            ComboBox::from_id_salt("global-action")
                .width(ui.available_width().clamp(1., 330.))
                .truncate()
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .selected_text(self.action.as_ref().map_or_else(
                    || tr("Choose a device action").into(),
                    |action| choices.label(action),
                ))
                .show_ui(ui, |ui| {
                    search::choose(ui, self, &choices.actions, &choices.aliases)
                });
        });
        if let Some(Destination::Profile { scene, .. }) = &mut self.action {
            assignments::with_lighting(ui, scene, &choices.actions);
        }
        if let Some(action) = launch::choose(ui, &mut self.picker) {
            self.action = Some(Destination::Launch(action));
        }
        if let Some(Destination::Launch(action)) = &self.action {
            ui.add(Label::new(action.display()).wrap());
        }
    }

    fn text_allowed(&mut self, ui: &mut Ui, next: &[Link]) -> bool {
        if let Some(Destination::Text(block)) = &mut self.action {
            block.editor(ui);
            if self.key.mods != 0 {
                caption(ui, tr("Choose a function key without modifiers."));
            }
            if next.iter().any(|l| l.enabled && l.chord == playback::PASTE) {
                caption(ui, tr("Remove the shortcut assigned to Paste first."));
            }
            block.allowed(self.key, next)
        } else {
            self.key != playback::PASTE
                || !next
                    .iter()
                    .any(|l| l.enabled && matches!(l.action, Destination::Text(_)))
        }
    }
}

// Unavailable actions still need recognizable labels on saved shortcuts.
// Only the live actions can be selected. English aliases are search-only.
struct Choices {
    portal: bool,
    actions: Vec<(Destination, String)>,
    aliases: Vec<(Destination, String)>,
    active_pad: Option<u16>,
    mixer: MixerBank,
    local_programs: BTreeMap<[u8; 32], String>,
}

impl Choices {
    fn new(app: &App) -> Self {
        #[cfg(target_os = "linux")]
        let portal = crate::hotkeys::wayland::session();
        #[cfg(not(target_os = "linux"))]
        let portal = false;
        let choices = || {
            let mut actions = app.destinations();
            let active_pad = app.pad_destination(&mut actions);
            app.camera_destinations(&mut actions);
            #[cfg(target_os = "linux")]
            if portal {
                actions.retain(|(a, _)| a.portal_kind().is_some());
            }
            (actions, active_pad)
        };
        let (actions, active_pad) = choices();
        let aliases = if Language::current() != Language::English && app.shortcuts.editing.is_some()
        {
            Language::English.labels(choices).0
        } else {
            Vec::new()
        };
        let mixer = app.mixer_presets().clone();
        let local_programs = app
            .game_links()
            .iter()
            .filter_map(|(id, game)| Some((game.shortcut_id()?, game.title(id).to_owned())))
            .collect::<BTreeMap<_, _>>();

        Self {
            portal,
            actions,
            aliases,
            active_pad,
            mixer,
            local_programs,
        }
    }

    fn contains(&self, candidate: &Destination) -> bool {
        self.actions.iter().any(|(action, _)| action == candidate)
    }

    fn has_macro(&self, name: &str, revision: &[u8; 32]) -> bool {
        self.actions.iter().any(|(action, _)| {
            matches!(
                action,
                Destination::Macro { name: current, revision: id, .. }
                    if current == name && id == revision
            )
        })
    }

    fn label(&self, action: &Destination) -> String {
        if let Some((_, title)) = self
            .actions
            .iter()
            .find(|(candidate, _)| candidate == action)
        {
            return title.clone();
        }
        match action {
            Destination::Local(local) => local::title(
                local,
                self.local_programs.get(&local.program).map(String::as_str),
            ),
            Destination::Profile {
                model,
                slot,
                scene: Some((target, name)),
            } => {
                let label = self
                    .actions
                    .iter()
                    .find_map(|(action, title)| {
                        matches!(
                            action,
                            Destination::Profile { model: m, slot: s, .. }
                                if m == model && slot.matches(s)
                        )
                        .then_some(title.as_str())
                    })
                    .unwrap_or(tr("Profile unavailable"));
                format!("{label} + {} · {name}", studio::output_name(*target))
            }
            Destination::Profile { model, slot, .. } => {
                trf!(
                    "{0} · Slot {1} · Unavailable",
                    games::device_name(*model),
                    slot.id
                )
            }
            Destination::Sensitivity { model, action } => sensitivity::label(*model, *action),
            Destination::WheelButton(button) => button.label(),
            Destination::Mic(action) => tr(action.name()).into(),
            Destination::Mixer(id) => self.mixer.presets.get(id).map_or_else(
                || tr("Mixer preset unavailable").into(),
                |p| trf!("Stream Mixer · {0} · Unavailable", p.name),
            ),
            Destination::AudioEq(a) => notice(a.choice.label()),
            Destination::CameraView(a) => trf!("{0} · Unavailable", camera::title(a)),
            Destination::NextPad { blade } if self.active_pad == Some(*blade) => pad::title(*blade),
            Destination::NextPad { blade } => trf!("{0} · Unavailable", pad::title(*blade)),
            Destination::Speakers(action) => tr(action.label()).to_owned(),
            Destination::Combined(c) => combined::title(c),
            Destination::HorizontalScroll { model, right } => format!(
                "{} · {}",
                games::device_name(*model),
                assignment::scroll_label(*right)
            ),
            Destination::MouseButton6 { model } => trf!(
                "{0} · Mouse Button 6 · All modifiers",
                games::device_name(*model)
            ),
            Destination::GlobalBrightness(action) => tr(brightness::label(*action)).into(),
            Destination::Backlight { model, action } => {
                trf!(
                    "{0} · {1} · Unavailable",
                    games::device_name(*model),
                    tr(action.name())
                )
            }
            Destination::Cycle { model, .. } => {
                trf!("{0} · Cycle · Unavailable", games::device_name(*model))
            }
            Destination::Room(choice) => choice.label(),
            Destination::Lighting { name, .. } => {
                trf!("Lighting · {0} · Unavailable", name)
            }
            Destination::Hypershift { pid } => trf!("{0} · Unavailable", shift_title(*pid)),
            Destination::LocalKeymap { pid, action } => {
                trf!("{0} · Unavailable", local_map_title(*pid, *action))
            }
            Destination::Keymap { action, .. } => trf!("{0} · Unavailable", notice(action.label())),
            Destination::Macro {
                name,
                revision,
                method,
            } => {
                if self.has_macro(name, revision) {
                    trf!("Macro · {0} · {1}", name, notice(method.detail()))
                } else {
                    trf!("Macro · {0} · Review required", name)
                }
            }
            Destination::Launch(a) => a.label(),
            Destination::Text(block) => block.label(),
        }
    }
}

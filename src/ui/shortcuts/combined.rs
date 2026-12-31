//! The mouse or keyboard sends an ordinary, user-approved function key.
//! Review each imported combination before registering such a shortcut.
use super::*;
use crate::product::{Assignment, Preference, Profiles};

pub(in crate::ui) fn title(combo: &Combined) -> String {
    let (chord, mouse) = combo.labels();
    format!("{chord} + {}", notice(mouse))
}

impl App {
    pub(super) fn start_combination(
        &mut self,
        trigger: Chord,
        c: Combined,
        expected: Option<&playback::Target>,
    ) {
        self.shortcuts.cancel_playback();
        if self.shortcuts.stop_error.is_some() {
            return;
        }
        let start = || -> anyhow::Result<_> {
            let sequence = c.sequence()?;
            let library = std::slice::from_ref(&sequence);
            let name = &sequence.name;
            let approved = playback::revision(name, library)?;
            let triggers = self
                .global_links()
                .iter()
                .filter(|l| l.enabled)
                .map(|l| l.chord)
                .collect::<Vec<_>>();
            let mut session = playback::Session::start(
                trigger,
                &self.shortcuts.registry,
                playback::Shortcut {
                    target: expected,
                    method: Playback::Once,
                    name,
                    library,
                    approved,
                    triggers: &triggers,
                },
                &self.shortcuts.writer,
                0,
                &self.wake,
            )?;
            session.combined = Some(c);
            Ok(session)
        };
        match start() {
            Ok(s) => self.shortcuts.playing = Some(s),
            Err(e) => self.shortcuts.playback_failed(format!("{e:#}")),
        }
    }
    pub(in crate::ui) fn pending_combo(
        &self,
        model: u16,
        id: &str,
        shift: bool,
    ) -> Option<&Combined> {
        if !crate::bindings::combined::supported(model) {
            return None;
        }
        let profiles = self.library.products.get(&model)?;
        if profiles.entries[&profiles.selected][usize::from(shift)].contains_key(id) {
            return None;
        }
        match profiles
            .preferences
            .get(&profiles.selected)?
            .get(&Combined::key(id, shift))?
        {
            Preference::Combined(c) if c.valid() => Some(c),
            _ => None,
        }
    }
    pub(in crate::ui) fn review_combo(&mut self, c: Combined) -> Option<Binding> {
        if !c.valid()
            || self
                .global_links()
                .iter()
                .any(|l| l.enabled && l.chord.usage as u16 == c.keyboard.value)
            || c.sequence()
                .and_then(|s| playback::revision(&s.name, std::slice::from_ref(&s)))
                .is_err()
        {
            self.reset_assignment_link();
            self.shortcuts.inline.error =
                Some("Choose a supported key that is not used by App Shortcuts.".into());
        } else if let Some(b) = self.propose(Destination::Combined(c.clone())) {
            return Some(b);
        }
        self.shortcuts.inline.rejected_combo = Some(c);
        None
    }
    pub(in crate::ui) fn combo_draft(&self, draft: &Assignment) -> Option<Combined> {
        if let Some(c) = &self.shortcuts.inline.rejected_combo {
            return Some(c.clone());
        }
        self.shortcuts
            .inline
            .link
            .iter()
            .chain(self.global_links())
            .find_map(|l| match &l.action {
                Destination::Combined(c) if l.enabled && l.chord.binding() == draft.binding => {
                    Some(c.clone())
                }
                _ => None,
            })
    }
    pub(in crate::ui) fn combine_mouse(
        &mut self,
        ui: &mut Ui,
        mut draft: Assignment,
        old: Option<Combined>,
        original: Assignment,
        holdable: bool,
    ) -> Assignment {
        if draft.binding.kind != ActionKind::Shortcut {
            if old.is_some() {
                self.reset_assignment_link();
            }
            return draft;
        }
        let mut enabled = old.is_some();
        if ui
            .checkbox(&mut enabled, tr("Combine with mouse function"))
            .changed()
            && !enabled
        {
            self.reset_assignment_link();
        }
        if !enabled {
            return draft;
        }
        let mut mouse = old
            .as_ref()
            .map_or_else(|| Binding::new(ActionKind::Mouse), |c| c.mouse.clone());
        ui.push_id("second-action", |ui| {
            let title = if mouse.kind == ActionKind::DoubleClick {
                "Double click"
            } else {
                label(MICE, mouse.value)
            };
            ComboBox::from_id_salt("mouse-command")
                .selected_text(tr(title))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for &(value, name) in MICE {
                        if ui
                            .selectable_label(
                                mouse.kind != ActionKind::DoubleClick && mouse.value == value,
                                tr(name),
                            )
                            .clicked()
                        {
                            mouse = Binding {
                                value,
                                ..Binding::new(ActionKind::Mouse)
                            };
                        }
                    }
                    if ui
                        .selectable_label(mouse.kind == ActionKind::DoubleClick, tr("Double click"))
                        .clicked()
                    {
                        mouse = Binding::new(ActionKind::DoubleClick);
                    }
                });
            if (holdable || mouse.kind == ActionKind::TurboMouse)
                && matches!(mouse.value, 9 | 10 | 104 | 105)
                && mouse.kind != ActionKind::DoubleClick
            {
                let mut repeat = mouse.kind == ActionKind::TurboMouse;
                if ui.checkbox(&mut repeat, tr("Repeat while held")).changed() {
                    mouse.kind = if repeat {
                        ActionKind::TurboMouse
                    } else {
                        ActionKind::Mouse
                    };
                    mouse.count = if repeat { Binding::REPEAT_RATE } else { 1 };
                }
            }
        });
        let c = Combined {
            keyboard: draft.binding.clone(),
            mouse,
        };
        caption(
            ui,
            if c.mouse.kind == ActionKind::TurboMouse {
                tr(
                    "Keep UnSynapsed running. The key releases after 30 ms. Scrolling starts 30 ms later and repeats while held.",
                )
            } else {
                tr(
                    "UnSynapsed must be running. The keyboard command starts 30 ms before the mouse action.",
                )
            },
        );
        if old.as_ref() == Some(&c) {
            return original;
        }
        if let Some(binding) = self.review_combo(c) {
            draft.binding = binding;
        }
        draft
    }
}

pub(in crate::ui) fn forget(profiles: &mut Profiles, id: &str, shift: bool) {
    if let Some(prefs) = profiles.preferences.get_mut(&profiles.selected) {
        prefs.remove(&Combined::key(id, shift));
    }
}

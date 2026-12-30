//! Compare the same draft across the actual playback compilers. These
//! checks never register a shortcut, grant access or touch a device.
use super::*;
use crate::catalog::onboard::local::desktop;

#[derive(Clone)]
pub(in crate::ui) struct Review {
    pub(super) onboard: Result<usize, String>,
    pub(super) mapping: Result<(), String>,
    pub(super) desktop: Result<(), String>,
    pub(super) text: bool,
    pub(super) can_hold: bool,
}

impl Review {
    fn check(draft: &Sequence, library: &[Sequence]) -> Self {
        let error = |e: anyhow::Error| format!("{e:#}");
        let has_text = |m: &Sequence| m.steps.iter().any(|s| matches!(s, Step::Text(_)));
        let text = has_text(draft)
            || (draft.steps.iter().any(|s| matches!(s, Step::Macro(_)))
                && Sequence::dependency_order([draft], library)
                    .is_ok_and(|group| group.into_iter().any(has_text)));
        Self {
            onboard: draft.encode_in(library).map(|b| b.len()).map_err(error),
            mapping: desktop::check_mapping_draft(draft, library).map_err(error),
            desktop: desktop::check_draft(draft, library).map_err(error),
            text,
            can_hold: desktop::held_chord(draft).is_some(),
        }
    }

    pub(super) fn summary(&self) -> String {
        if let Ok(size) = self.onboard {
            return trf!("Onboard format · {0} bytes", size);
        }
        match (&self.mapping, &self.desktop) {
            (Ok(()), Ok(())) => {
                tr("Local playback · Assign the saved macro in Key Binds or App Shortcuts.").into()
            }
            (Err(_), Ok(())) => format!("{} · {}", tr("Local playback"), tr("App shortcuts")),
            (Ok(()), Err(_)) => format!("{} · {}", tr("Local playback"), tr("Local key remapping")),
            (Err(_), Err(issue)) => trf!("Draft only · {0}", notice(issue)),
        }
    }

    pub(super) fn details(&self, ui: &mut Ui, first: Option<&Step>) {
        ui.collapsing(tr("Playback routes"), |ui| {
            match &self.onboard {
                Ok(size) => caption(ui, trf!("Onboard format · {0} bytes", size)),
                Err(issue) => caption(ui, format!("{} · {}", tr("Onboard format"), notice(issue))),
            }
            for (name, check) in [
                (tr("Local key remapping"), &self.mapping),
                (tr("App shortcuts"), &self.desktop),
            ] {
                let result = match check {
                    Ok(()) => tr("Compatible timeline").to_owned(),
                    Err(issue) => notice(issue),
                };
                caption(ui, format!("{name} · {result}"));
            }
            if self.mapping.is_ok() || self.desktop.is_ok() {
                if let Some(Step::Part(part)) = first {
                    if *part == MacroPart::Sequence {
                        caption(ui, tr("One command per press. Each step ends at the next marker."));
                    } else {
                        caption(ui, tr("Choose a control that can be held for a phased macro."));
                    }
                }
                caption(ui, tr("Check the control, device and permissions when assigning."));
                caption(ui, tr("Timing can vary. Local repeats add 10 ms between passes. The local queue holds up to 32 requests."));
                if self.desktop.is_ok() {
                    caption(ui, tr("Choose trigger keys that the macro never presses."));
                    caption(ui, tr("Desktop shortcuts stop after two minutes or if access ends."));
                }
                crate::ui::shortcuts::macro_notice(ui);
            }
            if self.text {
                if self.onboard.is_ok() || self.mapping.is_ok() {
                    caption(ui, crate::ui::shortcuts::text_route(false));
                }
                if self.desktop.is_ok() {
                    caption(ui, crate::ui::shortcuts::text_route(true));
                }
            }
        });
    }
}

impl App {
    // Expanding nested timelines can take thousands of events. Reuse the
    // untranslated results until an edit or a dependency change.
    pub(super) fn playback_routes(&mut self) -> Review {
        if let Some((draft, review)) = &self.editor.playback_summary
            && *draft == self.seq
        {
            return review.clone();
        }
        let review = Review::check(&self.seq, &self.library.macros);
        self.editor.playback_summary = Some((self.seq.clone(), review.clone()));
        review
    }

    #[cfg(test)]
    pub(super) fn playback_summary(&mut self) -> String {
        self.playback_routes().summary()
    }
}

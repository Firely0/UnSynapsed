//! Compare the same draft across the actual playback compilers. These
//! checks never register a shortcut, grant access or touch a device.
use super::*;
use crate::catalog::onboard::local::desktop;
use desktop::{Delays, DraftTiming};

#[derive(Clone)]
pub(in crate::ui) struct Review {
    pub(super) onboard: Result<usize, String>,
    pub(super) mapping: Result<DraftTiming, String>,
    pub(super) desktop: Result<DraftTiming, String>,
    linked_duration: Option<(u64, u64)>,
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
        let mapping = desktop::mapping_timing(draft, library).map_err(error);
        let desktop = desktop::shortcut_timing(draft, library).map_err(error);
        // The header used to fall back to the caller's own rows when a
        // child needed local playback, silently losing its delays.
        let mut linked_duration = match desktop.as_ref().or(mapping.as_ref()) {
            Ok(DraftTiming {
                delays: Delays::PerPass(a, b),
                ..
            }) => Some((*a, *b)),
            _ => None,
        };
        let onboard = draft
            .resolved(library)
            .and_then(|seq| {
                let size = seq.encode()?.len();
                if linked_duration.is_none() && matches!(seq, std::borrow::Cow::Owned(_)) {
                    linked_duration = Some(seq.duration_range_ms());
                }
                Ok(size)
            })
            .map_err(error);
        Self {
            onboard,
            mapping,
            desktop,
            linked_duration,
            text,
            can_hold: desktop::held_chord(draft).is_some(),
        }
    }

    pub(super) fn summary(&self) -> String {
        if let Ok(size) = self.onboard {
            return trf!("Onboard format · {0} bytes", size);
        }
        match (&self.mapping, &self.desktop) {
            (Ok(_), Ok(_)) => {
                tr("Local playback · Assign the saved macro in Key Binds or App Shortcuts.").into()
            }
            (Err(_), Ok(_)) => format!("{} · {}", tr("Local playback"), tr("App shortcuts")),
            (Ok(_), Err(_)) => format!("{} · {}", tr("Local playback"), tr("Local key remapping")),
            (Err(_), Err(issue)) => trf!("Draft only · {0}", notice(issue)),
        }
    }

    pub(super) fn details(&self, ui: &mut Ui, first: Option<&Step>) {
        ui.collapsing(tr("Playback routes"), |ui| {
            match &self.onboard {
                Ok(size) => caption(ui, trf!("Onboard format · {0} bytes", size)),
                Err(issue) => caption(ui, format!("{} · {}", tr("Onboard format"), notice(issue))),
            }
            let shared = match (&self.mapping, &self.desktop) {
                (Ok(a), Ok(b)) if a.delays == b.delays => Some(a.delays),
                _ => None,
            };
            for (name, check) in [
                (tr("Local key remapping"), &self.mapping),
                (tr("App shortcuts"), &self.desktop),
            ] {
                match check {
                    Ok(timing) => {
                        let rows = trf!("{0}/{1} expanded rows", timing.rows, Sequence::MAX_PLAYBACK_EVENTS);
                        caption(ui, format!("{name} · {} · {rows}", tr("Compatible timeline")));
                        if shared.is_none() {
                            caption(ui, requested(timing.delays));
                        }
                    }
                    Err(issue) => caption(ui, format!("{name} · {}", notice(issue))),
                }
            }
            if let Some(delays) = shared {
                caption(ui, requested(delays));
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
                if let Ok(timing) = &self.desktop {
                    caption(ui, tr("Choose trigger keys that the macro never presses."));
                    caption(ui, tr("Desktop shortcuts stop after two minutes or if access ends."));
                    if timing.delays.reaches_shortcut_limit() {
                        caption(ui, tr("Requested delays can reach the two-minute shortcut limit."));
                    }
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

fn requested(delays: Delays) -> String {
    let interval = |low, high| {
        let unit = tr("ms");
        if low == high {
            format!("{low} {unit}")
        } else {
            format!("{low}–{high} {unit}")
        }
    };
    match delays {
        Delays::PerPass(a, b) => {
            format!("{} · {}", tr("Requested delays per pass"), interval(a, b))
        }
        Delays::PerPress(a, b) => {
            format!("{} · {}", tr("Requested delays per press"), interval(a, b))
        }
        Delays::Phases(parts) => {
            let [press, hold, release] = parts.map(|(a, b)| interval(a, b));
            format!(
                "{} · {} {press} · {} {hold} · {} {release}",
                tr("Requested delays per pass"),
                tr("Press"),
                tr("Hold"),
                tr("Release")
            )
        }
    }
}

impl App {
    // Expanding nested timelines can take thousands of events. Reuse the
    // untranslated results until an edit or a dependency change.
    pub(super) fn playback_routes(&mut self) -> Review {
        self.cached_routes().clone()
    }

    fn cached_routes(&mut self) -> &Review {
        if self
            .editor
            .playback_summary
            .as_ref()
            .is_none_or(|(draft, _)| *draft != self.seq)
        {
            let review = Review::check(&self.seq, &self.library.macros);
            self.editor.playback_summary = Some((self.seq.clone(), review));
        }
        &self.editor.playback_summary.as_ref().unwrap().1
    }

    pub(super) fn draft_duration(&mut self) -> Option<(u64, u64)> {
        if self.seq.steps.iter().any(|s| matches!(s, Step::Macro(_))) {
            self.cached_routes().linked_duration
        } else {
            Some(self.seq.duration_range_ms())
        }
    }

    #[cfg(test)]
    pub(super) fn playback_summary(&mut self) -> String {
        self.playback_routes().summary()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Step::*;

    #[test]
    fn nested_duration_matches_the_compiled_route_and_drops_stale_or_incomplete_values() {
        let mut app = App::workspace(&Context::default());
        app.seq = Sequence {
            name: "Parent".into(),
            steps: vec![Delay(7), LoopStart(2), Macro("Child".into()), LoopEnd],
        };
        assert_eq!(app.draft_duration(), None);
        app.library.macros.push(Sequence {
            name: "Child".into(),
            steps: vec![Wheel(false), RandomDelay(3, 5)],
        });
        app.macro_library_changed();
        assert_eq!(app.draft_duration(), Some((13, 17)));
        assert!(app.playback_routes().onboard.is_err());
        app.library.macros[0].steps = vec![Text("文字".into()), Delay(13)];
        app.macro_library_changed();
        assert_eq!(app.draft_duration(), Some((33, 33)));
        assert!(app.playback_routes().mapping.is_err());
        app.seq.steps[0] = Delay(10);
        assert_eq!(app.draft_duration(), Some((36, 36)));
        app.library.macros[0].steps = vec![MouseDelta(1, 2), Delay(19)];
        app.macro_library_changed();
        assert!(app.playback_routes().onboard.is_ok());
        assert!(app.playback_routes().desktop.is_err());
        assert_eq!(app.draft_duration(), Some((48, 48)));
        app.library.macros.clear();
        app.macro_library_changed();
        assert_eq!(app.draft_duration(), None);
    }

    #[test]
    fn shared_requested_intervals_appear_once_at_narrow_width_in_each_language() {
        let draft = Sequence {
            name: "Example".into(),
            steps: vec![
                Wheel(false),
                Delay(60_000),
                Delay(55_000),
                RandomDelay(100, 5000),
            ],
        };
        let review = Review::check(&draft, &[]);
        for language in Language::ALL {
            language.activate();
            let ctx = Context::default();
            let view = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(250., 1350.))),
                    ..Default::default()
                },
                |ui| {
                    ui.memory_mut(|m| m.set_everything_is_visible(true));
                    review.details(ui, draft.steps.first());
                },
            );
            let mut labels = Vec::new();
            for s in view.shapes {
                if let Shape::Text(t) = s.shape {
                    let r = t.galley.rect.translate(t.pos.to_vec2());
                    assert!(
                        r.left() >= 0. && r.right() <= 251.,
                        "{} {:?} {}",
                        language.code(),
                        r,
                        t.galley.text()
                    );
                    labels.push(t.galley.text().to_owned());
                }
            }
            let output = labels.join("\n");
            assert_eq!(
                output.matches(tr("Requested delays per pass")).count(),
                1,
                "{output}"
            );
            assert!(output.contains("115100–120000"));
            assert!(output.contains(tr(
                "Requested delays can reach the two-minute shortcut limit."
            )));
        }
        Language::English.activate();
    }
}

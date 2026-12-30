//! Local, declarative game commands. Preview uses isolated event state
//! even while a client is live. Only an explicit save changes the shelf.
mod playback;
use super::*;
use crate::chroma::events::{
    Library,
    commands::{
        Action, MAX_ACTIONS, MAX_ALIASES, MAX_MAPPINGS, Mapping, Operation, Report, Source,
        valid_mappings,
    },
};
use std::sync::Arc;

pub(super) fn report(ui: &mut Ui, report: &Report, label: &str) {
    if !report.event.is_empty() {
        caption(ui, format!("{label} · {}", report.event));
    }
    if report.result == 87 {
        caption(ui, tr("Invalid game event."));
        return;
    }
    if report.result == 8 {
        caption(ui, tr("Lighting event limit reached."));
        return;
    }
    for step in &report.actions {
        let source = match step.source {
            Source::ConfiguredFallback => Some(tr("Saved fallback")),
            Source::InlineFallback => Some(tr("Game fallback")),
            Source::Default => None,
            Source::Mapping => Some(tr("Game events")),
        };
        let action = match step.operation {
            Operation::Play => tr("Play"),
            Operation::Stop => tr("Stop"),
            Operation::Hotkeys => tr("Key highlights"),
            Operation::Health => tr("Health bar"),
            Operation::Skipped => tr("Condition not met"),
            Operation::Protected => tr("Protected effect is playing"),
            Operation::LowerPriority => tr("Higher priority effect is playing"),
        };
        let mut parts = Vec::from_iter(source);
        if step.operation == Operation::Stop && step.target.is_empty() {
            parts.push(tr("Stop all lighting events"));
        } else {
            parts.push(action);
            parts.push(&step.target);
        }
        let action = parts.join(" · ");
        if !matches!(
            step.operation,
            Operation::Play | Operation::Hotkeys | Operation::Health
        ) {
            caption(ui, format!("{action} · {}", classes(step.classes)));
            continue;
        }
        for (source, mask) in [
            (tr("Animation"), step.saved_clips),
            (tr("Built-in"), step.classes & !step.saved_clips),
        ] {
            if mask != 0 {
                caption(ui, format!("{action} · {source} · {}", classes(mask)));
            }
        }
    }
    if report.unmatched != 0 {
        caption(
            ui,
            format!(
                "{} · {}",
                tr("No matching lighting action"),
                classes(report.unmatched)
            ),
        );
    } else if report.actions.is_empty() {
        caption(ui, tr("No matching lighting action"));
    }
}

struct Draft {
    index: Option<usize>,
    initial: Mapping,
    current: Mapping,
    preview: Option<Arc<Report>>,
    valid: Option<bool>,
    discard: bool,
}

impl Draft {
    fn new(index: Option<usize>, current: Mapping) -> Self {
        Self {
            index,
            initial: current.clone(),
            current,
            preview: None,
            valid: None,
            discard: false,
        }
    }

    fn dirty(&self) -> bool {
        self.initial != self.current
    }

    fn next(&self, library: &Library) -> Option<Vec<Mapping>> {
        let mut mappings = library.mappings().to_vec();
        if let Some(i) = self.index {
            let prior = mappings.get_mut(i)?;
            if *prior != self.initial {
                return None;
            }
            *prior = self.current.clone();
        } else {
            mappings.push(self.current.clone());
        }
        valid_mappings(&mappings).then_some(mappings)
    }
}

#[derive(Default)]
pub(super) struct Builder {
    draft: Option<Draft>,
    remove: Option<usize>,
}

impl Builder {
    pub(super) fn active(&self) -> bool {
        self.draft.is_some() || self.remove.is_some()
    }
    pub(super) fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::dirty)
    }

    fn begin_event(&mut self, library: &Library, title: &str, event: &str) {
        let event = event.strip_suffix("_Chroma").unwrap_or(event);
        let entry = library.mapping(title, event);
        self.draft = if let Some(saved) = entry {
            library
                .mappings()
                .iter()
                .position(|r| r == saved)
                .map(|i| Draft::new(Some(i), saved.clone()))
        } else if library.mappings().len() < MAX_MAPPINGS {
            Some(Draft::new(
                None,
                Mapping {
                    title: title.into(),
                    event: event.into(),
                    ..Mapping::default()
                },
            ))
        } else {
            None
        };
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        feed: Option<&Feed>,
    ) -> Option<Vec<Mapping>> {
        let rules = library.mappings();
        if let Some(i) = self.remove {
            let rule = rules.get(i)?;
            ui.label(tr("Remove this game event?"));
            ui.label(format!("{} · {}", rule.title, rule.event));
            return ui
                .horizontal_wrapped(|ui| {
                    if command(ui, tr("Cancel")).clicked() {
                        self.remove = None;
                    } else if command(ui, tr("Remove")).clicked() {
                        let mut next = rules.to_vec();
                        next.remove(i);
                        return Some(next);
                    }
                    None
                })
                .inner;
        }
        if let Some(edit) = &mut self.draft {
            heading(ui, tr("Game events"));
            if edit.discard {
                ui.label(tr("Discard changes to this game event?"));
                if command(ui, tr("Cancel")).clicked() {
                    edit.discard = false;
                } else if command(ui, tr("Discard")).clicked() {
                    self.draft = None;
                }
                return None;
            }
            let before = edit.current.clone();
            mapping(ui, library, &mut edit.current);
            if before != edit.current {
                edit.preview = None;
                edit.valid = None;
            }
            // A draft holds the shelf fixed. Revalidate the complete
            // table only after an edit and immediately before saving.
            let valid = edit.valid.unwrap_or_else(|| edit.next(library).is_some());
            edit.valid = Some(valid);
            let mut close = false;
            let save = ui
                .horizontal_wrapped(|ui| {
                    let save = ui.add_enabled(valid, Button::new(tr("Save"))).clicked();
                    if ui.add_enabled(valid, Button::new(tr("Preview"))).clicked() {
                        edit.preview = library.preview_mapping(&edit.current);
                    }
                    if command(ui, tr("Cancel")).clicked() {
                        if edit.dirty() {
                            edit.discard = true;
                        } else {
                            close = true;
                        }
                    }
                    save
                })
                .inner;
            if let Some(preview) = &edit.preview {
                report(ui, preview, tr("Preview only"));
            }
            if !valid {
                caption(
                    ui,
                    tr("Use unique names and choose at least one device type per action."),
                );
            }
            if save {
                return edit.next(library);
            }
            if close {
                self.draft = None;
            }
            return None;
        }
        ui.collapsing(tr("Game events"), |ui| {
            if rules.len() < MAX_MAPPINGS {
                if command(ui, tr("New")).clicked() {
                    self.draft = Some(Draft::new(None, Mapping::default()));
                }
            } else {
                caption(ui, tr("Game lighting mappings are full."));
            }
            if let Some(feed) = feed {
                let mut recent = BTreeSet::new();
                for app in feed.applications() {
                    let event = app.last_event.as_ref().map_or("", |r| r.event.as_str());
                    let base = event.strip_suffix("_Chroma").unwrap_or(event);
                    if base != "@ClearHotkeys"
                        && !base.ends_with("_Haptic")
                        && (rules.len() < MAX_MAPPINGS
                            || library.mapping(&app.title, base).is_some())
                    {
                        recent.insert((app.title, base.to_owned()));
                    }
                }
                if !recent.is_empty() {
                    caption(ui, tr("Recent events"));
                }
                for (title, event) in recent {
                    let label = if event.is_empty() {
                        title.clone()
                    } else {
                        format!("{title} · {event}")
                    };
                    if ui.add(Button::new(label).wrap()).clicked() {
                        self.begin_event(library, &title, &event);
                    }
                }
            }
            ScrollArea::vertical()
                .id_salt("game-event-list")
                .max_height(240.)
                .show(ui, |ui| {
                    for (i, rule) in rules.iter().enumerate() {
                        ui.separator();
                        ui.label(format!("{} · {}", rule.title, rule.event));
                        ui.horizontal_wrapped(|ui| {
                            if command(ui, tr("Edit")).clicked() {
                                self.draft = Some(Draft::new(Some(i), rule.clone()));
                            }
                            if command(ui, tr("Remove")).clicked() {
                                self.remove = Some(i);
                            }
                        });
                    }
                });
        });
        None
    }
}

fn text(ui: &mut Ui, label: &str, value: &mut String, limit: usize) {
    ui.label(label);
    ui.add(
        TextEdit::singleline(value)
            .char_limit(limit)
            .desired_width(f32::INFINITY),
    );
}

fn target(ui: &mut Ui, label: &str, name: &mut String, library: &Library, stops: bool) {
    ui.push_id("lighting-target", |ui| {
        text(ui, label, name, 128);
        let mut choices: BTreeSet<_> = library.clips().map(|(name, _)| name).collect();
        choices.extend([
            "@Idle_Red",
            "@Idle_Green",
            "@Idle_Blue",
            "@Idle_Rainbow",
            "@Heal",
            "@DamageNormal",
            "@Rain_ON",
            "@InRain_OFF",
            "@Engine_Start",
            "@Engine_Stop",
            "@ClearHotkeys",
        ]);
        if !stops {
            choices.retain(|value| crate::chroma::events::clip_name(value));
        }
        ComboBox::from_id_salt("target")
            .selected_text(tr("Chroma animations"))
            .width(ui.available_width().min(220.))
            .show_ui(ui, |ui| {
                for value in choices {
                    if ui.selectable_label(*name == value, value).clicked() {
                        *name = value.to_owned();
                    }
                }
            });
    });
}

fn mapping(ui: &mut Ui, library: &Library, rule: &mut Mapping) {
    caption(
        ui,
        tr("Enter the exact game title and event names. Omit the _Chroma suffix."),
    );
    text(ui, tr("Game title"), &mut rule.title, 64);
    text(ui, tr("Event name"), &mut rule.event, 128);
    let mut drop_alias = None;
    for (i, alias) in rule.aliases.iter_mut().enumerate() {
        ui.push_id(("alias", i), |ui| {
            text(ui, tr("Alias"), alias, 128);
            if ui.link(tr("Remove")).clicked() {
                drop_alias = Some(i);
            }
        });
    }
    if let Some(i) = drop_alias {
        rule.aliases.remove(i);
    }
    if rule.aliases.len() < MAX_ALIASES && command(ui, tr("Add alias")).clicked() {
        rule.aliases.push(String::new());
    }
    let mut move_to = None;
    let mut remove = None;
    let count = rule.actions.len();
    for (i, action) in rule.actions.iter_mut().enumerate() {
        ui.push_id(("event-action", i), |ui| {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} {}", tr("Action"), i + 1));
                if i > 0 && ui.link(tr("Up")).clicked() {
                    move_to = Some((i, i - 1));
                }
                if i + 1 < count && ui.link(tr("Down")).clicked() {
                    move_to = Some((i, i + 1));
                }
                if count > 1 && ui.link(tr("Remove")).clicked() {
                    remove = Some(i);
                }
            });
            playback::controls(ui, action, library);
            if action.playback.health.is_some() {
                caption(ui, kind_name(Kind::Keyboard));
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for kind in Kind::ALL {
                    let bit = kind.bit();
                    let mut enabled = action.classes & bit != 0;
                    if ui.checkbox(&mut enabled, kind_name(kind)).changed() {
                        action.classes ^= bit;
                    }
                }
            });
        });
    }
    if let Some((a, b)) = move_to {
        rule.actions.swap(a, b);
    }
    if let Some(i) = remove {
        rule.actions.remove(i);
    }
    if rule.actions.len() < MAX_ACTIONS && command(ui, tr("Add action")).clicked() {
        rule.actions.push(Action::default());
    }
    ui.separator();
    target(ui, tr("Fallback event"), &mut rule.fallback, library, true);
    caption(
        ui,
        tr("A saved fallback takes precedence over one supplied by the game."),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recent_event_only_prefills_a_draft_and_requires_a_valid_target() {
        let library = Library::default();
        let mut builder = Builder::default();
        builder.begin_event(&library, "Same title", "Alert_Chroma");
        assert!(builder.active() && !builder.dirty());
        let draft = builder.draft.as_mut().unwrap();
        assert_eq!(draft.current.event, "Alert");
        assert_eq!(draft.current.title, "Same title");
        assert!(draft.next(&library).is_none());
        draft.current.actions[0].target = "@Idle_Red".into();
        draft.current.aliases.push("Alert".into());
        assert!(draft.next(&library).is_none());
        draft.current.aliases[0] = "Danger".into();
        let pending = draft.next(&library).unwrap();
        assert_eq!(pending.len(), 1);
        assert!(builder.dirty());
        assert!(library.mappings().is_empty());
        assert!(library.preview_mapping(&pending[0]).is_some());
        assert!(library.mappings().is_empty());
    }

    #[test]
    fn game_mapping_form_wraps_in_all_languages_and_preserves_event_ids() {
        use crate::i18n::Language;
        let library = Library::default();
        let mut builder = Builder::default();
        builder.begin_event(&library, "Save", "Effect1");
        let draft = builder.draft.as_mut().unwrap();
        draft.current.actions[0].target = "@Idle_Green".into();
        draft.current.aliases.push("Private_Game_Name".into());
        draft.preview = library.preview_mapping(&draft.current);
        let before = Language::current();
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let frame = crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(285., 1800.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(254.);
                    assert!(builder.show(ui, &library, None).is_none());
                },
            );
            let labels = frame
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some(&t.galley),
                    _ => None,
                })
                .collect::<Vec<_>>();
            for label in [
                tr("Game title"),
                tr("Fallback event"),
                tr("Preview only"),
                "@Idle_Green",
                "Save",
                "Private_Game_Name",
            ] {
                assert!(
                    labels.iter().any(|t| t.text().contains(label)),
                    "{lang:?} {label}"
                );
            }
            if lang == Language::Japanese {
                assert!(labels.iter().any(|t| t.text() == "ゲームのタイトル"));
            }
            for text in labels {
                assert!(
                    text.size().x <= 255.,
                    "{lang:?} {:?} {}",
                    text.size(),
                    text.text()
                );
            }
        }
        before.activate();
    }
}

//! Imported drafts are suggestions for the regular editor. Their only
//! destination is a new, disabled item. Existing local rules win.
use super::*;
use crate::product::{
    Preferences,
    stand::{FIELD, Hint, Review, Sides},
};

pub(super) fn review(fields: &Preferences) -> Option<&Review> {
    match fields.get(FIELD)? {
        Preference::StandReview(review) if review.valid() => Some(review),
        _ => None,
    }
}

fn editor(profile: &str, kind: Kind, sides: Sides) -> Editor {
    let mut item = Item::empty(kind);
    item.enabled = false;
    item.events = sides.map(|side| match side? {
        Hint::Quick(light) => Some(Action::Quick { light, sync: false }),
        Hint::Restore if kind == Kind::Game => Some(Action::Pause),
        Hint::Restore => Some(Action::Restore),
        Hint::Select if kind == Kind::Chroma => Some(Action::Scene(String::new())),
        Hint::Select => None,
    });
    let mut draft = Editor::open(profile.into(), item, false);
    draft.active = sides.map(|side| side.is_some());
    draft
}

fn summary(kind: Kind, hint: Hint) -> &'static str {
    match hint {
        Hint::Quick(light) => tr(effect_name(light.effect)),
        Hint::Restore if kind == Kind::Game => tr("Pause game (Esc)"),
        Hint::Restore => tr("Restore previous settings"),
        Hint::Select => tr(match kind {
            Kind::Chroma => "Advanced Effects",
            Kind::Macro => "Select a macro",
            Kind::Game => "Launch a Game",
            Kind::Shortcut => "Select a global shortcut",
            Kind::Mic | Kind::Playback => "Select a device",
        }),
    }
}

pub(super) fn show(ui: &mut Ui, profile: &str, preview: &Review, rules: &Rules) -> Option<Editor> {
    let mut pending = preview
        .0
        .iter()
        .filter(|(kind, _)| !rules.0.iter().any(|item| item.kind == **kind))
        .peekable();
    pending.peek()?;
    let mut edit = None;
    ui.separator();
    overline(ui, tr("Imported actions"));
    caption(
        ui,
        tr(
            "Check local selections, timing and sync. Saved actions stay off until you enable them.",
        ),
    );
    for (&kind, &sides) in pending {
        ui.push_id(kind.label(), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(title(kind));
                if command(ui, tr("Review")).clicked() {
                    edit = Some(editor(profile, kind, sides));
                }
            });
            for (label, hint) in SIDES.into_iter().zip(sides) {
                if let Some(hint) = hint {
                    caption(ui, format!("{} · {}", tr(label), summary(kind, hint)));
                }
            }
        });
    }
    ui.separator();
    edit
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product::Profiles;

    #[test]
    fn reviewing_quick_and_advanced_stand_actions_never_grants_sync_or_playback() {
        let quick = Some(Hint::Quick(Light {
            effect: 11,
            ..Default::default()
        }));
        let preview = Review([(Kind::Chroma, [quick, None])].into());
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        let mut profiles = Profiles::default();
        let name = profiles.selected.clone();
        let fields = profiles.preferences.entry(name.clone()).or_default();
        fields.insert(FIELD.into(), Preference::StandReview(preview.clone()));
        assert_eq!(review(fields), Some(&preview));
        app.library.products.insert(PID, profiles);
        app.hardware.connected.push(PID);
        assert!(app.stand_key().is_none() && app.active_stand_id().is_none());
        assert!(app.stand_rules().0.is_empty());
        let draft = editor(&name, Kind::Chroma, [quick, None]);
        let item = draft.saved().unwrap();
        assert!(!item.enabled);
        assert!(matches!(
            item.events[0],
            Some(Action::Quick { sync: false, .. })
        ));
        assert!(item.events[1].is_none());
        let rule = Rules(vec![item]);
        assert_eq!(rule.actions(StandEvent::Lift).count(), 0);
        let scene = editor(&name, Kind::Chroma, [None, Some(Hint::Select)]);
        assert!(scene.saved().is_none());
        assert_eq!(scene.active, [false, true]);
        for kind in [
            Kind::Macro,
            Kind::Game,
            Kind::Playback,
            Kind::Mic,
            Kind::Shortcut,
        ] {
            let restore = (kind.flow().is_some() || kind == Kind::Game).then_some(Hint::Restore);
            let draft = editor(&name, kind, [Some(Hint::Select), restore]);
            assert!(draft.saved().is_none());
            assert!(draft.item.events[0].is_none());
            assert!(!draft.item.enabled);
            assert_eq!(draft.active, [true, restore.is_some()]);
        }
        assert!(app.shortcuts.stand.watcher.is_none());
    }

    #[test]
    fn stand_import_displays_both_edges_in_every_language_and_hides_existing_kinds() {
        let before = Language::current();
        let ctx = Context::default();
        ctx.set_pixels_per_point(1.5);
        let hints = [Some(Hint::Select), Some(Hint::Restore)];
        let preview = Review([(Kind::Game, hints), (Kind::Playback, hints)].into());
        let existing = Rules(vec![Item::empty(Kind::Playback)]);
        for &lang in Language::ALL {
            lang.activate();
            crate::ui::configure_fonts(&ctx);
            let frame = crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
                ui.set_width(260.);
                assert!(show(ui, "Save", &preview, &existing).is_none());
            });
            let seen = |text: &str| {
                frame
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(text)))
            };
            assert!(seen(tr(SIDES[0])) && seen(tr(SIDES[1])), "{lang:?}");
            assert!(seen(tr("Pause game (Esc)")));
            assert!(!seen(tr("Restore previous settings")));
            if lang == Language::German {
                assert!(seen("Importierte Aktionen"));
            }
        }
        before.activate();
    }
}

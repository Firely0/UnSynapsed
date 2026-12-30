//! Filter the actual action choices, including portal restrictions. Aliases
//! are labels only and cannot introduce a new action or change the draft.
use super::*;
use crate::i18n::search_key;
type Row = (Destination, String);

fn includes((action, title): &Row, index: usize, aliases: &[Row], query: &str) -> bool {
    query.is_empty()
        || search_key(title).contains(query)
        || aliases
            .get(index)
            .filter(|(a, _)| a == action)
            .or_else(|| aliases.iter().find(|(a, _)| a == action))
            .is_some_and(|(_, name)| search_key(name).contains(query))
}

pub(super) fn choose(ui: &mut Ui, draft: &mut Draft, actions: &[Row], aliases: &[Row]) {
    ui.add(
        TextEdit::singleline(&mut draft.query)
            .hint_text(tr("Search functions and commands"))
            .desired_width(ui.available_width()),
    );
    let query = search_key(&draft.query);
    let mut found = false;
    if search_key("Text Function").contains(&query)
        || search_key(tr("Text Function")).contains(&query)
    {
        found = true;
        if ui.button(tr("Text Function")).clicked() {
            draft.action = Some(Destination::Text(Default::default()));
            draft.picker = None;
            draft.query.clear();
            ui.close();
        }
    }
    for (index, row) in actions.iter().enumerate() {
        if includes(row, index, aliases, &query) {
            found = true;
            if ui
                .selectable_value(&mut draft.action, Some(row.0.clone()), &row.1)
                .clicked()
            {
                draft.query.clear();
                ui.close();
            }
        }
    }
    if !found {
        caption(ui, tr("No matches"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_a_popup_cannot_choose_or_restore_an_unavailable_action() {
        use crate::catalog::levels::MicAction;
        let ctx = Context::default();
        let action = Destination::Mic(MicAction::Toggle);
        let mut draft = Draft {
            old: None,
            key: Chord {
                usage: 104,
                mods: 0,
            },
            action: Some(action.clone()),
            picker: None,
            query: MicAction::Up.name().into(),
            lights: Default::default(),
        };
        let aliases = vec![(Destination::Mic(MicAction::Up), draft.query.clone())];
        crate::ui::offscreen_frame(&ctx, RawInput::default(), |ui| {
            choose(ui, &mut draft, &[], &aliases);
        });
        assert_eq!(draft.action, Some(action));
        assert_eq!(draft.query, MicAction::Up.name());
    }

    #[test]
    fn action_search_matches_current_and_english_names_by_identity_after_filtering() {
        use crate::catalog::levels::MicAction;
        let app = App::workspace(&Context::default());
        let chosen = Destination::Mic(MicAction::Toggle);
        let original = Language::current();
        for &language in Language::ALL {
            language.labels(|| {
                let aliases = Language::English.labels(|| app.destinations());
                let mut rows = app.destinations();
                rows.retain(|(a, _)| a == &chosen);
                assert_eq!(rows.len(), 1);
                for word in [MicAction::Toggle.name(), tr(MicAction::Toggle.name())] {
                    assert!(includes(&rows[0], 0, &aliases, &search_key(word)));
                }
                assert!(!includes(
                    &rows[0],
                    0,
                    &aliases,
                    &search_key(MicAction::Up.name())
                ));
                assert_eq!(Language::current(), language);
            });
        }
        assert_eq!(Language::current(), original);
        assert_eq!(search_key("  İKİ+β‑切換/設定 "), "iki+β-切換/設定");
        assert_eq!(search_key("Ctrl+Shift+F8"), "ctrl+shift+f8");
    }
}

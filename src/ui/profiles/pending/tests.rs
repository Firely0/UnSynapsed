//! Never bind or select a profile while displaying imported suggestions.
use super::*;
use crate::{
    model::switches::Reference,
    ui::{offscreen_frame, profiles::names::Action},
};
use unsynapsed_engine::simulation::with_library_root;

fn hint(key: u16, destination: Option<&str>) -> Hint {
    Hint {
        source: Local {
            model: WIRED,
            name: "Work".into(),
        },
        source_id: Some("source".into()),
        target: Reference {
            model: WIRED,
            id: format!("dest-{key}"),
            lighting: Some("room-color".into()),
        },
        button: Source::Mouse(key),
        suggestion: destination.map(|name| Local {
            model: WIRED,
            name: name.into(),
        }),
    }
}

fn library() -> Library {
    let mut lib = Library::default();
    for name in ["Work", "Desk", "Game"] {
        lib.profiles.push(Profile {
            name: name.into(),
            ..Profile::default()
        });
    }
    lib.pending_switches = vec![
        hint(2, Some("Desk")),
        hint(3, None),
        hint(259, Some("Game")),
    ];
    lib
}

#[test]
fn manual_changes_are_atomic_per_review_and_never_modify_a_preexisting_hint() -> Result<()> {
    let mut lib = library();
    let before = lib.clone();
    let mut review = Review::default();
    let mut other = Edit::new(&lib.pending_switches[1]);
    other.choice = Some(Local {
        model: WIRED,
        name: "Desk".into(),
    });
    let mut skip = Edit::new(&lib.pending_switches[2]);
    skip.skip = true;
    review.edits.insert(1, other);
    review.edits.insert(2, skip);
    review.search = "room-color".into();
    assert_eq!(review.matches(&lib, 1), [1, 2]);
    review.search = "DEST-3".into();
    assert_eq!(review.matches(&lib, 1), [1]);
    assert!(review.apply(&mut lib, 2).is_err());
    assert_eq!(lib, before);
    lib.pending_switches.swap(1, 2);
    assert!(review.apply(&mut lib, 1).is_err());
    lib = before.clone();
    review.apply(&mut lib, 1)?;
    assert_eq!(
        lib.pending_switches,
        [hint(2, Some("Desk")), hint(3, Some("Desk"))]
    );
    assert_eq!(lib.profiles, before.profiles);
    assert!(lib.onboard.is_empty());
    Ok(())
}

#[test]
fn compact_import_review_and_assignment_picker_do_not_grant_control() {
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.library = library();
    app.p = app.library.profiles[0].clone();
    app.select_button(3);
    assert_eq!(app.switch_hint(WIRED), Some(&hint(3, None)));
    app.shift = true;
    assert_eq!(app.switch_hint(WIRED), Some(&hint(259, Some("Game"))));
    let mut review = Review::default();
    let mut draw = || {
        offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(rect(Pos2::ZERO, 0., 0., 340., 1600.)),
                ..Default::default()
            },
            |ui| {
                assert!(!review.show(ui, &app.library, 1, true));
                assert!(app.switch_profile_picker(ui, WIRED).is_none());
            },
        )
    };
    draw();
    let output = draw();
    let text = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    for word in ["dest-3", "dest-259", "room-color", tr("Skip"), "Hypershift"] {
        assert!(text.contains(word), "{word} missing from {text}");
    }
    assert!(!text.contains("dest-2\n"));
    assert_eq!(app.library, library());
    assert!(app.global_links().is_empty());
}

#[test]
fn renaming_deleting_or_reassigning_the_profile_updates_only_its_passive_references() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    with_library_root(dir.path(), || -> Result<()> {
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        app.commit_library(library())?;
        let group = Group::Dedicated(Target::Mouse);
        app.save_profile_name(group, Action::Rename, "Desk", "Office", None)?;
        app.complete_workspace_save()?;
        assert_eq!(app.library.pending_switches[0], hint(2, Some("Office")));
        let mut next = app.library.clone();
        assert!(group.remove(&mut next, "Office"));
        app.save_profile_links(next, group, "Office", None, false)?;
        app.complete_workspace_save()?;
        assert_eq!(app.library.pending_switches[0], hint(2, None));
        let mut next = app.library.clone();
        next.profiles[0]
            .maps
            .insert(2, Binding::new(ActionKind::Disabled));
        app.commit_library(next)?;
        assert_eq!(
            app.library.pending_switches,
            [hint(3, None), hint(259, Some("Game"))]
        );
        app.save_profile_name(group, Action::Rename, "Work", "Study", None)?;
        app.complete_workspace_save()?;
        assert!(
            app.library
                .pending_switches
                .iter()
                .all(|h| h.source.name == "Study")
        );
        let mut next = app.library.clone();
        assert!(group.remove(&mut next, "Study"));
        app.save_profile_links(next, group, "Study", None, false)?;
        app.complete_workspace_save()?;
        assert!(app.library.pending_switches.is_empty());
        assert!(app.global_links().is_empty());
        Ok(())
    })
}

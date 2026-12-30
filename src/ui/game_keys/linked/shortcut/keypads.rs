//! The named profile projection, game link and shortcut must all start on
//! the same numbered map, independently of the open keypad editor.
use super::*;
use crate::{
    bindings::{ActionKind, Binding, keymaps::Action},
    catalog::units::Unit,
    product::{Assignment, keymaps},
    ui::reconnect::workflows::editor,
};
use unsynapsed_engine::simulation::with_library_root;

const PAD: u16 = 0x0207;

fn assign(set: &mut Profiles, map: &str, key: &str, binding: Binding) {
    set.entries.get_mut(map).unwrap()[0].insert(
        key.into(),
        Assignment {
            binding,
            name: None,
        },
    );
}

fn output(value: u16) -> Binding {
    Binding {
        value,
        ..Binding::new(ActionKind::Shortcut)
    }
}

fn profiles() -> Result<Profiles> {
    let mut set = Profiles::default();
    for (id, name) in [(1, "Default"), (4, "Work"), (8, "Spare")] {
        set.entries.entry(name.into()).or_default();
        keymaps::attach(
            &mut set,
            name,
            Some(keymaps::Member {
                bank: "Main".into(),
                id,
            }),
        )?;
    }
    set.entries.entry("Other".into()).or_default();
    set.selected = "Other".into();
    assign(&mut set, "Default", "KEY_Q", Action::Hold(4).binding());
    assign(&mut set, "Work", "KEY_E", output(9));
    assign(&mut set, "Spare", "KEY_W", output(10));
    assign(&mut set, "Other", "KEY_A", output(11));
    Ok(set)
}

#[test]
fn linked_keypad_projection_keeps_the_numbered_bank_and_excludes_other_profiles() -> Result<()> {
    let set = profiles()?;
    for pid in [0x111, 0x113, 0x201, PAD, 0x208] {
        let projected = playback_profiles(pid, "Default", &set)?;
        assert_eq!(projected.selected, "Default");
        assert_eq!(projected.entries.len(), 3);
        assert!(!projected.entries.contains_key("Other"));
        assert_eq!(
            keymaps::members(&projected, "Main")?,
            keymaps::members(&set, "Main")?
        );
        for scope in [Scope::Linked, Scope::Shortcut] {
            let config = plan(
                &PRODUCTS[&pid],
                "Default",
                &set,
                &[],
                Default::default(),
                scope,
                None,
            )?;
            assert!(config.uses(20) && config.uses(8));
            assert!(!config.uses(26) && !config.uses(4));
            assert!(config.skipped().is_empty());
        }
        assert_eq!(playback_profiles(pid, "Work", &set)?.entries.len(), 1);
        assert!(playback_profiles(pid, "Gone", &set).is_err());
    }
    assert_eq!(playback_profiles(0x244, "Default", &set)?.entries.len(), 1);
    assert_eq!(set.selected, "Other");
    Ok(())
}

#[test]
fn linked_keypad_and_shortcut_bind_approvals_to_reachable_maps_and_the_original_unit() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    with_library_root(dir.path(), || {
        let unit = Unit::new(PAD, b"Pad", 2);
        let (mut app, worker) = editor(&Context::default(), &dir, unit);
        app.library.products.insert(PAD, profiles()?);
        let path = dir.path().join("viewer.exe");
        std::fs::write(&path, [])?;
        let key = LocalKeys {
            model: PAD,
            profile: "Default".into(),
        };
        let game = Game {
            program: Some(path),
            keyboard: Some(key.clone()),
            ..Game::new_link()
        };
        let program = game.shortcut_id().unwrap();
        assert!(app.save_game_links([("viewer.exe".into(), game.clone())].into()));
        let (pid, linked) = app.linked_plan(&game)?;
        assert_eq!(pid, PAD);
        let shortcut = app.local_review(key.clone(), program, None)?;
        for config in [&linked, &shortcut.config] {
            assert!(config.uses(20) && config.uses(8));
            assert!(!config.uses(26) && !config.uses(4));
            assert!(
                config.live_buttons.is_none()
                    && config.live_dpi.is_none()
                    && config.travel.is_none()
            );
        }
        assert!(
            app.check_local_profile(&shortcut.local, Some(Chord { usage: 8, mods: 1 }))
                .is_err()
        );
        let approval = linked.approval(&game)?;
        let edit = |app: &mut App, name: &str, id: &str| {
            assign(
                app.library.products.get_mut(&PAD).unwrap(),
                name,
                id,
                output(13),
            )
        };
        edit(&mut app, "Spare", "KEY_W");
        edit(&mut app, "Other", "KEY_A");
        assert_eq!(app.linked_plan(&game)?.1.approval(&game)?, approval);
        app.check_local_profile(&shortcut.local, None)?;
        edit(&mut app, "Work", "KEY_E");
        assert_ne!(app.linked_plan(&game)?.1.approval(&game)?, approval);
        assert!(app.check_local_profile(&shortcut.local, None).is_err());
        assert_ne!(
            app.local_review(key.clone(), program, None)?.local.approval,
            shortcut.local.approval
        );
        app.hardware.arrivals.remove(&PAD);
        assert!(app.linked_plan(&game).is_err());
        assert!(app.local_review(key, program, None).is_err());
        assert_eq!(app.library.products[&PAD].selected, "Other");
        assert!(app.game_keys.armed.is_none() && worker.next_request().is_none());
        Ok(())
    })
}

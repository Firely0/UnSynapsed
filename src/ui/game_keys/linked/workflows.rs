//! Exact-path local links must release before the next game's first press.
use super::*;
use crate::{
    catalog::units::Unit,
    game_input::script,
    game_keys::{self, Pairs},
    product::{Preference, preference_key},
    ui::reconnect::workflows::editor,
};
use unsynapsed_engine::simulation::with_library_root;

#[test]
fn bluetooth_and_dedicated_profiles_link_to_independent_editors() -> Result<()> {
    use crate::{product::Assignment, ui::switching::NAGA_BLE};

    let dir = tempfile::tempdir()?;
    let unit = Unit::paired(NAGA_BLE, b"paired-mouse");
    with_library_root(dir.path(), || {
        let (mut app, worker) = editor(&Context::default(), &dir, unit);
        let set = app.library.products.entry(WIRED).or_default();
        let name = set.selected.clone();
        let disabled = || Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        };
        let layer = &mut set.entries.get_mut(&name).unwrap()[0];
        layer.insert("ScrollButton".into(), disabled());
        layer.insert("side-3-KEY_1".into(), disabled());
        app.library.profiles = vec![Profile {
            name: name.clone(),
            ..Profile::default()
        }];
        let key = |model| LocalKeys {
            model,
            profile: name.clone(),
        };
        let links = app.linkable_keys(true);
        assert_eq!(links, [key(WIRED), key(NAGA_BLE)]);
        assert_ne!(device_name(WIRED), device_name(NAGA_BLE));
        let mut game = Game {
            program: Some(dir.path().join("test.exe")),
            mouse: Some(key(NAGA_BLE)),
            ..Game::new_link()
        };
        let (pid, config) = app.linked_plan(&game)?;
        assert_eq!(pid, NAGA_BLE);
        assert_eq!(config.assigned().len(), 1, "{:?}", config.skipped());
        assert!(config.live_buttons.is_none());
        assert!(config.live_dpi.is_none());
        assert!(
            config
                .skipped()
                .iter()
                .any(|line| line.contains("temporary mapping"))
        );
        let approval = config.approval(&game)?;
        game.mouse = Some(key(WIRED));
        assert_ne!(approval, config.approval(&game)?);
        assert!(app.linked_plan(&game).is_err());
        game.mouse = Some(key(NAGA_BLE));
        app.hardware.connected = vec![WIRED];
        assert!(app.linked_plan(&game).is_err());
        assert!(worker.next_request().is_none());
        Ok(())
    })
}

#[test]
fn focus_reviews_all_three_inputs_and_rechecks_each_physical_source() -> Result<()> {
    use crate::product::Assignment;
    let ctx = Context::default();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("player.exe");
    std::fs::write(&path, [])?;
    let board = Unit::new(0x203, b"board", 1);
    let pad = Unit::new(0x22b, b"pad", 1);
    let mouse = Unit::new(0x53, b"mouse", 1);
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, board);
            for unit in [pad, mouse] {
                app.hardware.connected.push(unit.pid);
                app.hardware.arrivals.insert(unit.pid, unit);
            }
            let mut game = Game {
                program: Some(path.clone()),
                ..Game::new_link()
            };
            for (unit, source) in [(board, "KEY_B"), (pad, "KEY_2"), (mouse, "KEY_1")] {
                let p = &PRODUCTS[&unit.pid];
                let set = app.library.products.entry(p.model).or_default();
                let key = LocalKeys {
                    model: p.model,
                    profile: set.selected.clone(),
                };
                set.entries.get_mut(&key.profile).unwrap()[0].insert(
                    source.into(),
                    Assignment {
                        binding: Binding::new(ActionKind::Disabled),
                        name: None,
                    },
                );
                if unit == board {
                    let tab = game_keys::section(p).unwrap();
                    set.preferences.insert(
                        key.profile.clone(),
                        [
                            (
                                game_keys::field(tab),
                                Preference::KeyPairs(Pairs(vec![[4, 7]])),
                            ),
                            (
                                preference_key(tab, game_keys::PANEL, "Enabled"),
                                Preference::Toggle(true),
                            ),
                        ]
                        .into(),
                    );
                    game.keyboard = Some(key);
                } else if unit == mouse {
                    game.mouse = Some(key);
                } else {
                    game.additional_keyboards.push(key);
                }
            }
            let (pid, c) = app.linked_plan(&game)?;
            assert_eq!(pid, board.pid);
            assert_eq!(c.assigned().len(), 3);
            assert!(c.live_buttons.is_none() && c.live_dpi.is_none() && c.travel.is_none());
            let approval = c.approval(&game)?;
            assert!(app.save_game_links([("player.exe".into(), game.clone())].into()));
            assert!(app.save_input_approvals(&[("player.exe".into(), Some(approval))]));
            let focus = |app: &mut App, on: bool, active| {
                app.games.focus = on.then(|| path.clone());
                app.game_keys.check = None;
                app.poll_linked_keys(&ctx);
                for unit in [board, pad, mouse] {
                    assert_eq!(app.foreground_inputs(unit.pid), active);
                }
                assert!(worker.next_request().is_none(), "focus wrote to the device");
            };
            focus(&mut app, true, true);
            focus(&mut app, false, false);
            focus(&mut app, true, true);
            app.disconnect_linked_inputs(pad.pid);
            app.hardware
                .arrivals
                .insert(pad.pid, Unit::new(pad.pid, b"other", 1));
            focus(&mut app, true, false);
            assert_ne!(app.linked_plan(&game)?.1.approval(&game)?, approval);
            app.hardware
                .arrivals
                .insert(pad.pid, Unit::new(pad.pid, b"pad", 2));
            focus(&mut app, false, false);
            focus(&mut app, true, true);
            let key = &game.additional_keyboards[0];
            let set = app.library.products.get_mut(&key.model).unwrap();
            let layer = &mut set.entries.get_mut(&key.profile).unwrap()[0];
            let action = layer.remove("KEY_2").unwrap();
            layer.insert("KEY_1".into(), action.clone());
            assert!(
                app.linked_plan(&game).is_err(),
                "overlapping mouse and keypad sources"
            );
            app.review_changed_links();
            focus(&mut app, true, false);
            let set = app.library.products.get_mut(&key.model).unwrap();
            let layer = &mut set.entries.get_mut(&key.profile).unwrap()[0];
            layer.remove("KEY_1");
            layer.insert("KEY_3".into(), action);
            assert_ne!(app.linked_plan(&game)?.1.approval(&game)?, approval);
            focus(&mut app, false, false);
            focus(&mut app, true, false);
            Ok(())
        })
    })?;
    assert_eq!(events, [(4, true), (4, false)].repeat(3));
    Ok(())
}

#[test]
fn foreground_handover_releases_held_keys_and_preserves_the_desktop_profile() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let pid = 0x0203;
    let p = &PRODUCTS[&pid];
    let tab = game_keys::section(p).unwrap();
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, Unit::new(pid, b"keyboard", 1));
            let mut games = crate::games::Games::new();
            let mut approvals = vec![];
            let desktop = app
                .library
                .products
                .entry(p.model)
                .or_default()
                .selected
                .clone();
            let paths = ["Arena", "Race"].map(|name| dir.path().join(name).join("game.exe"));
            for ((name, pair), path) in [("Arena", [4, 7]), ("Race", [26, 22])]
                .into_iter()
                .zip(&paths)
            {
                std::fs::create_dir(path.parent().unwrap())?;
                std::fs::write(path, [])?;
                let set = app.library.products.get_mut(&p.model).unwrap();
                set.entries.insert(name.into(), Default::default());
                set.preferences.insert(
                    name.into(),
                    [
                        (
                            game_keys::field(tab),
                            Preference::KeyPairs(Pairs(vec![pair])),
                        ),
                        (
                            preference_key(tab, game_keys::PANEL, "Enabled"),
                            Preference::Toggle(true),
                        ),
                    ]
                    .into(),
                );
                let game = Game {
                    program: Some(path.clone()),
                    keyboard: Some(LocalKeys {
                        model: p.model,
                        profile: name.into(),
                    }),
                    ..Game::new_link()
                };
                let id = game.unique_key("game.exe", &games)?;
                let (_, config) = app.linked_plan(&game)?;
                approvals.push((id.clone(), Some(config.approval(&game)?)));
                games.insert(id, game);
            }
            assert!(app.save_game_links(games));
            assert!(app.save_input_approvals(&approvals));
            let mut focus = |path: Option<&std::path::Path>, expected: Option<&str>| {
                app.games.focus = path.map(std::path::Path::to_path_buf);
                app.game_keys.check = None;
                app.poll_linked_keys(&ctx);
                let active = app
                    .game_keys
                    .linked
                    .iter()
                    .filter(|s| s.active())
                    .map(|s| s.profile.as_str());
                assert!(
                    active.eq(expected),
                    "expected foreground profile {expected:?}"
                );
                assert_eq!(app.foreground_inputs(pid), expected.is_some());
                assert_eq!(app.library.products[&p.model].selected, desktop);
                assert!(
                    worker.next_request().is_none(),
                    "a local link submitted device I/O"
                );
            };
            let [arena, race] = paths.each_ref();
            focus(Some(arena), Some("Arena"));
            focus(Some(arena), Some("Arena"));
            focus(Some(race), Some("Race"));
            focus(Some(arena), Some("Arena"));
            focus(Some(&dir.path().join("other/game.exe")), None);
            focus(None, None);
            // A failed start may already have pressed its key. Release it,
            // don't rearm while the same window stays in front, then allow
            // the next reviewed link to play.
            focus(Some(arena), Some("Arena"));
            script::fail_next_poll();
            focus(Some(race), None);
            focus(Some(race), None);
            focus(Some(arena), Some("Arena"));
            focus(None, None);
            Ok(())
        })
    })?;
    let expected = [4, 26, 4, 4, 26, 4]
        .into_iter()
        .flat_map(|k| [(k, true), (k, false)]);
    assert_eq!(events, expected.collect::<Vec<_>>());
    Ok(())
}

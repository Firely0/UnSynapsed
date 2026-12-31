//! Scripted exact-application overrides. No listeners or hardware.
use super::*;
use crate::{
    bindings::{Step, switch::Action},
    catalog::units::Unit,
    game_input::script,
    game_keys::{self, Pairs},
    product::{Assignment, Preference, preference_key},
    ui::{reconnect::workflows::editor, shortcuts::Link},
};
use unsynapsed_engine::simulation::with_library_root;

fn game(app: &mut App, path: PathBuf) -> Result<[u8; 32]> {
    std::fs::write(&path, [])?;
    let game = Game {
        program: Some(path),
        ..Game::new_link()
    };
    assert!(app.save_game_links([("player.exe".into(), game.clone())].into()));
    Ok(game.shortcut_id().unwrap())
}
fn profile(app: &mut App, name: &str, pair: [u8; 2]) -> LocalKeys {
    let keyboard = &PRODUCTS[&0x203];
    let tab = game_keys::section(keyboard).unwrap();
    let set = app.library.products.entry(keyboard.model).or_default();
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
    LocalKeys {
        model: keyboard.model,
        profile: name.into(),
    }
}

fn link(local: &Local) -> Result<Link> {
    Ok(serde_json::from_value(serde_json::json!({
        "action": {"Local": local}, "enabled": true, "chord": {"usage":65,"mods":0}
    }))?)
}
fn start(app: &mut App, review: Review) -> Result<()> {
    let active = Active {
        source: Initiator::Link(Box::new(link(&review.local)?)),
        local: review.local.clone(),
        window: Window {
            app: review.id.clone(),
            window: 1,
        },
    };
    app.begin_reviewed_switch(review, active)
}

#[test]
fn a_failed_shortcut_release_blocks_the_handoff_even_after_the_session_is_gone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let board = Unit::new(0x203, b"Board", 1);
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, board);
            let program = game(&mut app, dir.path().join("player.exe"))?;
            let key = profile(&mut app, "Play", [4, 7]);
            let local = app.local_review(key, program, None)?.local;
            assert!(app.save_global_links(vec![link(&local)?]));
            let review = app.reviewed_switch(&local, None)?;
            start(&mut app, review)?;
            assert!(app.poll_local_shortcut(&ctx));
            assert!(app.game_keys.armed.as_ref().unwrap().active());
            script::fail_next_finish();
            for _ in 0..2 {
                let error = app.set_desktop_access(DesktopAccess::Hidden).unwrap_err();
                assert!(error.to_string().contains("Simulated key release failure"));
                assert!(app.game_keys.release_error.is_some());
                assert!(app.game_keys.armed.is_none() && app.game_keys.shortcut.is_none());
                assert!(!app.foreground_inputs(board.pid));
                assert!(worker.next_request().is_none());
            }
            app.set_local_links_paused(false);
            app.set_desktop_access(DesktopAccess::Hidden)?;
            Ok(())
        })
    })?;
    assert_eq!(events, [(4, true), (4, false)]);
    Ok(())
}

#[test]
fn a_local_press_releases_on_window_or_authority_loss_without_selecting_or_arming() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let board = Unit::new(0x203, b"Board", 1);
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, board);
            let program = game(&mut app, dir.path().join("player.exe"))?;
            let key = profile(&mut app, "Play", [4, 7]);
            let original = app.library.clone();
            let local = app.local_review(key.clone(), program, None)?.local;
            assert!(
                app.check_local_profile(&local, Some(Chord { usage: 4, mods: 1 }))
                    .is_err()
            );
            let games = app.game_links().clone();
            let rejected = app.reviewed_switch(&local, None)?;
            assert!(start(&mut app, rejected).is_err());
            assert!(app.save_global_links(vec![link(&local)?]));
            for reason in [
                "focus",
                "connection",
                "pause",
                "workspace",
                "profile",
                "shortcut",
            ] {
                let review = app.reviewed_switch(&local, None)?;
                start(&mut app, review)?;
                assert!(app.foreground_inputs(board.pid));
                assert_eq!(app.library, original);
                assert_eq!(app.game_links(), &games);
                assert!(app.stored_choices().is_empty());
                assert!(app.poll_local_shortcut(&ctx));
                assert!(app.game_keys.armed.as_ref().unwrap().active());
                match reason {
                    "focus" => app.game_keys.shortcut.as_mut().unwrap().window.window = 2,
                    "connection" => {
                        app.hardware
                            .arrivals
                            .insert(board.pid, Unit::new(board.pid, b"Board", 2));
                    }
                    "workspace" => app.set_desktop_access(DesktopAccess::Hidden)?,
                    "pause" => assert!(app.pause_linked_inputs(true)),
                    "profile" => {
                        profile(&mut app, "Play", [26, 22]);
                        assert!(app.reviewed_switch(&local, None).is_err());
                    }
                    "shortcut" => assert!(app.save_global_links(vec![])),
                    _ => unreachable!(),
                }
                app.game_keys.check = None;
                app.poll_local_shortcut(&ctx);
                assert!(
                    app.game_keys.armed.is_none() && app.game_keys.shortcut.is_none(),
                    "{reason}"
                );
                app.set_desktop_access(DesktopAccess::Selected)?;
                assert!(app.pause_linked_inputs(false));
                if reason == "profile" {
                    profile(&mut app, "Play", [4, 7]);
                }
                assert!(!app.poll_local_shortcut(&ctx));
                assert!(worker.next_request().is_none());
            }
            assert_eq!(original, app.library);
            Ok(())
        })
    })?;
    assert_eq!(events, [(4, true), (4, false)].repeat(6));
    Ok(())
}

#[test]
fn replacing_a_shortcut_releases_before_the_new_press_and_never_retries_failures() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, Unit::new(0x203, b"Board", 1));
            let program = game(&mut app, dir.path().join("player.exe"))?;
            for (name, pair) in [("A", [4, 7]), ("B", [26, 22]), ("C", [14, 15])] {
                let key = profile(&mut app, name, pair);
                let review = app.local_review(key, program, None)?;
                assert!(app.save_global_links(vec![link(&review.local)?]));
                if name == "C" {
                    script::fail_next_poll();
                    assert!(start(&mut app, review).is_err());
                    assert!(!app.poll_local_shortcut(&ctx));
                    assert!(app.game_keys.armed.is_none());
                } else {
                    start(&mut app, review)?;
                }
            }
            assert!(worker.next_request().is_none());
            Ok(())
        })
    })?;
    assert_eq!(
        events,
        [
            (4, true),
            (4, false),
            (26, true),
            (26, false),
            (14, true),
            (14, false)
        ]
    );
    Ok(())
}

#[test]
fn exact_executable_physical_unit_and_trigger_outputs_are_part_of_the_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let board = Unit::new(0x203, b"Keyboard", 1);
    let (mut app, worker) = editor(&ctx, &dir, board);
    let program = game(&mut app, dir.path().join("player.exe"))?;
    let key = profile(&mut app, "Custom", [4, 7]);
    let set = app.library.products.get_mut(&key.model).unwrap();
    set.entries.get_mut(&key.profile).unwrap()[0].insert(
        "KEY_B".into(),
        Assignment {
            binding: Binding {
                value: 104,
                ..Binding::new(ActionKind::Shortcut)
            },
            name: None,
        },
    );
    let local = app.local_review(key, program, None)?.local;
    assert!(
        app.check_local_profile(
            &local,
            Some(Chord {
                usage: 104,
                mods: 0
            })
        )
        .is_err()
    );
    app.hardware
        .arrivals
        .insert(board.pid, Unit::new(board.pid, b"Other", 1));
    assert!(app.check_local_profile(&local, None).is_err());
    app.hardware.arrivals.insert(board.pid, board);
    app.check_local_profile(&local, None)?;
    let other = dir.path().join("Other");
    std::fs::create_dir(&other)?;
    assert_ne!(game(&mut app, other.join("player.exe"))?, program);
    assert!(app.check_local_profile(&local, None).is_err());
    assert!(worker.next_request().is_none());
    Ok(())
}

#[test]
fn naga_and_catalog_buttons_can_switch_locally_without_a_slot_or_a_hardware_request() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    for model in [WIRED, 0x003c] {
        let (mut app, worker) = editor(&ctx, &dir, Unit::new(model, b"Mouse", 1));
        let program = game(&mut app, dir.path().join("player.exe"))?;
        let name = "One";
        let binding = Binding {
            value: 5,
            ..Binding::new(ActionKind::Shortcut)
        };
        if model == WIRED {
            app.online = true;
            app.pid = WIRED;
            app.desk.scanned = true;
            app.snap.bindings.insert(
                3,
                Binding {
                    value: 3,
                    ..Binding::new(ActionKind::Mouse)
                }
                .encode()?,
            );
            let mut profile = Profile {
                name: name.into(),
                ..Default::default()
            };
            profile.maps.insert(3, binding);
            app.library.profiles.push(profile);
        } else {
            let set = app.library.products.entry(model).or_default();
            set.entries.insert(name.into(), Default::default());
            set.entries.get_mut(name).unwrap()[0].insert(
                "ScrollButton".into(),
                Assignment {
                    binding,
                    name: None,
                },
            );
        }
        let before = app.library.clone();
        let review = app.local_review(
            LocalKeys {
                model,
                profile: name.into(),
            },
            program,
            None,
        )?;
        assert!(review.config.live_buttons.is_none() && review.config.live_dpi.is_none());
        assert!(
            review
                .config
                .uses(crate::game_keys::pointer::Button::Middle as u8)
        );
        assert!(review.config.presses(5));
        let action = Action::Local(Box::new(review.local.clone()));
        action.validate()?;
        let steps = vec![Step::Switch(Box::new(action))];
        let sequence = crate::bindings::Sequence {
            name: "Local".into(),
            steps,
        };
        crate::catalog::onboard::local::desktop::review("Local", &[sequence])?;
        app.check_local_profile(&review.local, None)?;
        assert_eq!(before, app.library);
        assert!(app.stored_choices().is_empty());
        assert!(worker.next_request().is_none());
    }
    Ok(())
}

#[test]
fn stand_shortcuts_keep_both_approvals_after_a_direct_or_macro_switch() -> Result<()> {
    use crate::catalog::onboard::local::{StandInput, desktop};
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let (mut app, worker) = editor(&ctx, &dir, Unit::new(0x203, b"Board", 1));
            let program = game(&mut app, dir.path().join("player.exe"))?;
            let key = profile(&mut app, "Play", [4, 7]);
            let local = app.local_review(key, program, None)?.local;
            app.library.macros.push(crate::bindings::Sequence {
                name: "Switch".into(),
                steps: vec![Step::Switch(Box::new(Action::Local(Box::new(
                    local.clone(),
                ))))],
            });
            app.macro_library_changed();
            let revision = desktop::revision("Switch", &app.library.macros)?;
            let direct = link(&local)?;
            let through_macro: Link = serde_json::from_value(serde_json::json!({
                "action": {"Macro": {"name":"Switch","revision":revision}},
                "enabled":true, "chord":{"usage":65,"mods":0}
            }))?;
            let unrelated: Link = serde_json::from_value(serde_json::json!({
                "action":{"Local":local}, "enabled":true, "chord":{"usage":66,"mods":0}
            }))?;
            for (link, replacement) in [(&direct, &through_macro), (&through_macro, &direct)] {
                for reason in ["stand", "remove", "disable", "replace"] {
                    assert!(app.save_global_links(vec![link.clone()]));
                    let source = app.scripted_stand_shortcut(link)?;
                    let review = app.reviewed_switch(&local, None)?;
                    let active = Active {
                        source,
                        local: local.clone(),
                        window: Window {
                            app: review.id.clone(),
                            window: 1,
                        },
                    };
                    app.begin_reviewed_switch(review, active)?;
                    assert!(app.save_global_links(vec![link.clone(), unrelated.clone()]));
                    assert!(app.poll_local_shortcut(&ctx));
                    assert!(app.game_keys.armed.as_ref().unwrap().active());
                    match reason {
                        "stand" => {
                            app.disconnect_catalog(StandInput::PID);
                            // Even the identical rule on a replacement stand needs a fresh event.
                            let fresh = app.scripted_stand_shortcut(link)?;
                            assert!(fresh.current(&app));
                        }
                        "remove" => {
                            assert!(app.save_global_links(vec![]));
                            assert!(app.save_global_links(vec![link.clone()]));
                        }
                        "disable" => {
                            let mut disabled = serde_json::to_value(link)?;
                            disabled["enabled"] = false.into();
                            assert!(app.save_global_links(vec![serde_json::from_value(disabled)?]));
                        }
                        "replace" => assert!(app.save_global_links(vec![replacement.clone()])),
                        _ => unreachable!(),
                    }
                    app.game_keys.check = None;
                    app.poll_local_shortcut(&ctx);
                    assert!(
                        app.game_keys.armed.is_none() && app.game_keys.shortcut.is_none(),
                        "{reason}"
                    );
                }
            }
            // A keyboard press on the same shortcut is independent of the stand.
            assert!(app.save_global_links(vec![direct]));
            let review = app.reviewed_switch(&local, None)?;
            start(&mut app, review)?;
            app.disconnect_catalog(StandInput::PID);
            assert!(app.poll_local_shortcut(&ctx));
            assert!(app.game_keys.armed.as_ref().unwrap().active());
            assert!(app.save_global_links(vec![]));
            assert!(app.game_keys.armed.is_none());
            assert!(worker.next_request().is_none());
            Ok(())
        })
    })?;
    assert_eq!(events, [(4, true), (4, false)].repeat(9));
    Ok(())
}

#[test]
fn replacing_an_unrelated_receiver_keeps_the_held_local_key_until_its_own_board_changes()
-> Result<()> {
    use crate::{pairing::DOCK_PRO, worker::Inventory};
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let events = with_library_root(dir.path(), || {
        script::with_held_key(|| {
            let board = |n| Unit::new(0x0203, b"Board", n);
            let (mut app, worker) = editor(&ctx, &dir, board(1));
            let inventory = |board: Unit, generation| Inventory {
                usb: vec![board.pid, DOCK_PRO],
                arrivals: [
                    (board.pid, board),
                    (DOCK_PRO, Unit::new(DOCK_PRO, b"Receiver", generation)),
                ]
                .into(),
                radios: [(0x00a8, DOCK_PRO)].into(),
                ..Default::default()
            };
            worker.deliver(None, Reply::Products(Ok(inventory(board(1), 1)), false));
            app.replies();
            let program = game(&mut app, dir.path().join("player.exe"))?;
            let key = profile(&mut app, "Play", [4, 7]);
            let review = app.local_review(key, program, None)?;
            assert!(app.save_global_links(vec![link(&review.local)?]));
            start(&mut app, review)?;
            worker.deliver(None, Reply::Products(Ok(inventory(board(1), 2)), false));
            app.replies();
            app.game_keys.check = None;
            assert!(app.poll_local_shortcut(&ctx));
            assert!(app.game_keys.armed.as_ref().unwrap().active());
            worker.deliver(None, Reply::Products(Ok(inventory(board(2), 2)), false));
            app.replies();
            assert!(app.game_keys.armed.is_none() && app.game_keys.shortcut.is_none());
            assert!(!app.poll_local_shortcut(&ctx));
            assert!(worker.next_request().is_none());
            Ok(())
        })
    })?;
    assert_eq!(events, [(4, true), (4, false)]);
    Ok(())
}

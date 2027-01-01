//! Profile-scoped game lists and per-association editing.
use super::*;
use unsynapsed_engine::simulation::{dock, with_library_root};

fn keys(model: u16) -> LocalKeys {
    LocalKeys {
        model,
        profile: "Work".into(),
    }
}

fn open(app: &mut App, model: u16, endpoint: u16) {
    let source = Source::capture(app, model, endpoint);
    app.open_profile_games(model, source, "Work".into());
}

fn fixture(dir: &tempfile::TempDir) -> App {
    let mut app = App::scripted(&Context::default()).0;
    app.test_desktop(dir);
    app.hardware.connected = vec![NAGA_V2];
    app.hardware
        .arrivals
        .insert(NAGA_V2, Unit::new(NAGA_V2, b"first", 1));
    let set = app.library.products.entry(NAGA_V2).or_default();
    set.entries.insert("Work".into(), Default::default());
    set.selected = "Work".into();
    set.onboard.insert(1, "Work".into());
    let mut games = crate::games::Games::new();
    for title in [
        "Audio", "Both", "Direct", "External", "Lighting", "Named", "Other", "Removed", "Scene",
    ] {
        let id = format!("{}.exe", title.to_ascii_lowercase());
        let mut game = Game {
            title: title.into(),
            program: Some(dir.path().join(&id)),
            ..Game::new_link()
        };
        let target = Output::model(NAGA_V2);
        match title {
            "Audio" => {
                let model = PRODUCTS
                    .values()
                    .find(|p| {
                        p.pid == p.model && Field::Output.choices(p).contains(&Mode::Immersive)
                    })
                    .unwrap()
                    .model;
                game.audio
                    .entry(model)
                    .or_default()
                    .set(Field::Output, Some(Mode::Immersive));
            }
            "Both" => {
                game.mouse = Some(keys(NAGA_V2));
                game.local_dpi = true;
                game.while_focused = false;
                game.profile_lighting.insert(target, "Work".into());
            }
            "Direct" | "Named" => {
                game.devices.insert(NAGA_V2, Slot::named(1, "Default"));
                if title == "Direct" {
                    game.direct_slots.insert(NAGA_V2);
                }
            }
            "Lighting" | "Removed" => {
                game.profile_lighting.insert(target, "Work".into());
                game.removed = title == "Removed";
            }
            "Other" => {
                game.profile_lighting.insert(target, "Home".into());
            }
            "Scene" => {
                game.scenes.insert(target, "Work".into());
            }
            _ => {
                game.mouse = Some(keys(WIRED));
            }
        };
        assert!(game.valid(&id));
        games.insert(id, game);
    }
    assert!(app.save_game_links(games));
    app.games.view = gallery::View::Removed;
    app.desk.game_filter = "old search".into();
    open(&mut app, NAGA_V2, NAGA_V2);
    app
}

#[test]
fn local_input_review_stays_below_both_galleries() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        app.leave_profile_games();
        app.desk.game_filter.clear();
        app.games.view = gallery::View::All;
        app.desk.game_toolbar_in_header = true;
        let waiting = app
            .game_links()
            .values()
            .filter(|game| !game.removed && game.local_inputs().next().is_some())
            .count();
        assert!(waiting > 0);
        let header = trf!("Local input profiles  ·  {0}", waiting);
        for screen in [Screen::Games, Screen::LinkedDevices] {
            app.page = screen;
            let frame = offscreen_frame(
                &Context::default(),
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1050., 2200.))),
                    ..Default::default()
                },
                |ui| {
                    if screen == Screen::Games {
                        app.games(ui);
                    } else {
                        app.linked_devices(ui);
                    }
                },
            );
            let labels = frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    Shape::Text(t) => Some((t.galley.text(), t.visual_bounding_rect())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let title = if screen == Screen::Games {
                "Audio"
            } else {
                PRODUCTS.get(&NAGA_V2).unwrap().name
            };
            let tile = labels.iter().find(|(label, _)| *label == title).unwrap().1;
            let review = labels
                .iter()
                .find(|(label, _)| *label == header.as_str())
                .unwrap()
                .1;
            assert!(tile.bottom() < review.top());
        }
    });
}

#[test]
fn profile_count_opens_exact_matches_and_removed_siblings_under_separate_headings() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        assert!(app.profile_games_active() && app.profile_games_current());
        assert!(app.desk.game_filter.is_empty());
        assert_eq!(
            app.device_programs(gallery::View::All),
            ["both.exe", "lighting.exe", "named.exe"]
        );
        assert_eq!(app.device_programs(gallery::View::Removed), ["removed.exe"]);
        let labels = offscreen_frame(
            &Context::default(),
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(420., 2200.))),
                ..Default::default()
            },
            |ui| {
                app.linked_devices(ui);
            },
        )
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
        assert!(labels.iter().any(|s| s.contains("Work")));
        assert!(
            labels
                .iter()
                .any(|s| s.contains(tr("While focused")) && s.contains("DPI"))
        );
        assert!(labels.iter().any(|s| s.contains(tr("While running"))));
        assert!(
            labels
                .iter()
                .any(|s| s == &tr("Removed games").to_uppercase())
        );
        assert!(
            !labels
                .iter()
                .any(|s| s == "Direct" || s == "Other" || s == "External")
        );
        assert!(!app.desk.games_open);
        app.desk.game_filter = "NaMe".into();
        app.go(Screen::Games);
        assert!(!app.profile_games_active());
        app.desk.game_filter.clear();
        app.jump(false);
        assert!(app.profile_games_active());
        assert_eq!(app.device_programs(gallery::View::All), ["named.exe"]);
        app.jump(true);
        assert!(!app.profile_games_active() && app.desk.game_filter.is_empty());
    });
}

#[test]
fn editing_one_link_keeps_siblings_and_only_retires_inputs_when_they_change() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        let id = "both.exe";
        let approval = Some([3; 32]);
        assert!(app.save_input_approvals(&[(id.into(), approval)]));
        let lighting = Part::Lighting(Output::model(NAGA_V2), "Work".into());
        let mouse = Part::Input(keys(NAGA_V2), true);
        assert!(!mouse.can_add(&app.game_links()[id]));
        assert!(!lighting.can_add(&app.game_links()[id]));
        app.edit_part(Edit::Remove(id.into(), lighting.clone()));
        let game = &app.game_links()[id];
        assert_eq!(game.local_approval, approval);
        assert_eq!(Part::all(game), std::slice::from_ref(&mouse));
        assert!(game.local_dpi);
        app.edit_part(Edit::Add(Some(id.into()), lighting));
        assert!(app.desk.games_open);
        assert_eq!(app.games.draft.rule.profile_lighting.len(), 1);
        app.desk.games_open = false;
        assert!(app.game_links()[id].profile_lighting.is_empty());
        app.edit_part(Edit::Remove(id.into(), mouse));
        let game = &app.game_links()[id];
        assert!(game.local_approval.is_none() && game.mouse.is_none() && !game.local_dpi);
        let audio = &app.game_links()["audio.exe"];
        let preset = Part::all(audio).pop().unwrap();
        assert!(preset.label(audio, &app.library).contains(tr("Immersive")));
        assert!(app.game_links()["removed.exe"].removed);
    });
}

#[test]
fn a_replug_or_a_moved_receiver_child_leaves_an_old_profile_list_read_only() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        app.hardware
            .arrivals
            .insert(NAGA_V2, Unit::new(NAGA_V2, b"first", 2));
        assert!(!app.profile_games_current());
        let remove = Part::Lighting(Output::model(NAGA_V2), "Work".into());
        app.edit_part(Edit::Remove("lighting.exe".into(), remove));
        assert_eq!(app.game_links()["lighting.exe"].profile_lighting.len(), 1);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 1));
        let initial = [2, 1, 0, DONGLE as u8, 0, 255, 255];
        let moved = [2, 0, 255, 255, 1, 0, DONGLE as u8];
        let inventory = |data| crate::pairing::Inventory::read(&mut dock(data)).unwrap();
        app.hardware.receiver_slots.insert(DOCK, inventory(initial));
        open(&mut app, WIRED, DOCK);
        assert!(app.profile_games_current());
        app.hardware.receiver_slots.insert(DOCK, inventory(moved));
        assert!(!app.profile_games_current());
    });
}

#[test]
fn removing_one_association_promotes_the_next_keyboard_or_keeps_the_other_audio_field() {
    let mut game = Game::new_link();
    game.set_keyboards([keys(0x203), keys(0x22b)]);
    game.mouse = Some(keys(NAGA_V2));
    game.local_dpi = true;
    game.devices.insert(WIRED, Slot::named(2, "Bank"));
    game.direct_slots.insert(WIRED);
    game.scenes.insert(Output::model(NAGA_V2), "Sky".into());
    for field in Field::ALL {
        game.audio
            .entry(99)
            .or_default()
            .set(field, Some(Mode::Current));
    }
    let original = Part::all(&game);
    for item in &original {
        let mut copy = game.clone();
        assert!(item.remove(&mut copy));
        assert!(!item.remove(&mut copy));
        let mut rest = original.clone();
        rest.retain(|x| x != item);
        assert_eq!(Part::all(&copy), rest);
        assert_eq!(copy.local_dpi, copy.mouse.is_some());
        assert_eq!(!copy.direct_slots.is_empty(), !copy.devices.is_empty());
    }
    game.removed = true;
    assert!(
        original
            .iter()
            .all(|p| !p.remove(&mut game) && !p.can_add(&game))
    );
}

#[test]
fn checkbox_replaces_only_the_selected_devices_profile_and_keeps_dpi() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        let mut game = app.game_links()["both.exe"].clone();
        game.set_keyboards([keys(0x203), keys(0x22b)]);
        game.devices.insert(WIRED, Slot::named(2, "Bank"));
        game.scenes
            .insert(Output::Mouse, "Independent scene".into());
        let before = game.clone();
        let filter = Filter {
            model: NAGA_V2,
            source: Source::capture(&app, NAGA_V2, NAGA_V2),
            name: "Home".into(),
        };
        let next = LocalKeys {
            model: NAGA_V2,
            profile: "Home".into(),
        };
        assert_eq!(
            profile_state(&game, &app.library, NAGA_V2, "Home"),
            ProfileLink::Other("Work".into())
        );
        assert!(toggle_profile(
            &mut game,
            &app.library,
            &filter,
            &[Part::Input(next.clone(), true)]
        ));
        assert_eq!(game.mouse.as_ref(), Some(&next));
        assert!(game.local_dpi);
        assert_eq!(game.profile_lighting, before.profile_lighting);
        assert_eq!(game.scenes, before.scenes);
        assert_eq!(game.devices, before.devices);
        assert_eq!(game.keyboard, before.keyboard);
        assert_eq!(game.additional_keyboards, before.additional_keyboards);
        assert_eq!(
            profile_state(&game, &app.library, NAGA_V2, "Home"),
            ProfileLink::Selected
        );

        // The standard commit path invalidates input approval rather than
        // transferring it to the new profile.
        let mut games = app.game_links().clone();
        assert!(app.save_input_approvals(&[("both.exe".into(), Some([3; 32]))]));
        games.insert("both.exe".into(), game.clone());
        assert!(app.save_game_links(games));
        assert!(app.game_links()["both.exe"].local_approval.is_none());

        assert!(toggle_profile(&mut game, &app.library, &filter, &[]));
        assert!(game.mouse.is_none() && !game.local_dpi);
        assert_eq!(game.profile_lighting, before.profile_lighting);
        assert_eq!(game.devices, before.devices);
    });
}

#[test]
fn checkbox_does_not_steal_another_mouse_or_reuse_a_stale_source() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        let filter = app.games.profile.clone().unwrap();
        let mut game = app.game_links()["external.exe"].clone();
        let before = game.clone();
        assert!(!toggle_profile(
            &mut game,
            &app.library,
            &filter,
            &[Part::Input(keys(NAGA_V2), true)]
        ));
        assert_eq!(game, before);
        app.hardware
            .arrivals
            .insert(NAGA_V2, Unit::new(NAGA_V2, b"first", 2));
        let old = app.game_links().clone();
        assert!(!app.save_profile_toggle(&filter, "lighting.exe"));
        assert_eq!(*app.game_links(), old);
        assert!(!app.desk.games_open);
    });
}

#[test]
fn selected_profile_unchecks_without_opening_the_general_editor() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        let filter = app.games.profile.clone().unwrap();
        assert!(app.save_profile_toggle(&filter, "lighting.exe"));
        assert!(app.game_links()["lighting.exe"].profile_lighting.is_empty());
        assert!(!app.desk.games_open);
        assert!(app.game_links()["removed.exe"].removed);
        assert_eq!(app.game_links()["both.exe"].mouse, Some(keys(NAGA_V2)));
    });
}

#[test]
fn a_discovered_profile_requires_a_current_install_and_an_exact_program() {
    use crate::games::installed::{Identity, Install};
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        let filter = app.games.profile.clone().unwrap();
        // A real local file is required even for a read-only suggestion.
        let file = dir.path().join("new.exe");
        #[cfg(windows)]
        std::fs::write(&file, b"MZfixture").unwrap();
        #[cfg(target_os = "linux")]
        std::fs::write(&file, b"\x7fELFfixture").unwrap();
        #[cfg(target_os = "macos")]
        std::fs::write(&file, b"\xfe\xed\xfa\xcffixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let install = Install {
            title: "New game".into(),
            store: "Steam",
            identity: Identity::Steam(123),
            folder: dir.path().to_owned(),
            executable: Some(file.clone()),
            cover: None,
            icon: None,
        };
        let part = app.additions(&filter).into_iter().next().unwrap();
        let mut pick = ProfilePick::new(&Context::default(), filter, part, install.clone());
        let before = app.game_links().clone();
        assert!(app.save_discovered_profile(&pick).is_err()); // stale scan
        app.games.discovery.games = crate::games::installed::Results {
            games: vec![install],
            ..Default::default()
        }
        .into();
        pick.path = "new.exe".into(); // a name alone must not create a link
        assert!(app.save_discovered_profile(&pick).is_err());
        assert_eq!(*app.game_links(), before);
        assert!(!app.desk.games_open);
        pick.path = file.display().to_string();
        let choice = pick.part.clone();
        pick.part = Part::Slot(NAGA_V2, Slot::named(2, "Other"));
        assert!(app.save_discovered_profile(&pick).is_err());
        assert_eq!(*app.game_links(), before);
        pick.part = choice;
        app.save_discovered_profile(&pick).unwrap();
        let saved = app.game_links().clone();
        assert_eq!(saved.len(), before.len() + 1);
        assert!(
            saved
                .iter()
                .any(|(id, g)| !before.contains_key(id) && Part::all(g) == [pick.part.clone()])
        );
        assert!(app.save_discovered_profile(&pick).is_err());
        assert_eq!(*app.game_links(), saved);
    });
}

#[test]
fn dock_card_checks_the_actual_mouse_route_before_editing_a_game() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = fixture(&dir);
        app.hardware.connected = vec![DOCK];
        app.hardware.paired_routes.insert(DOCK);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 1));
        let inventory = |data| crate::pairing::Inventory::read(&mut dock(data)).unwrap();
        let original = [2, 1, 0, DONGLE as u8, 0, 255, 255];
        app.hardware
            .receiver_slots
            .insert(DOCK, inventory(original));
        let source = Source::for_card(&app, WIRED, WIRED);
        assert_ne!(source, Source::for_card(&app, DOCK, DOCK));
        let filter = Filter {
            model: WIRED,
            source,
            name: "Work".into(),
        };
        assert!(app.source_current(&filter));
        let initial = app.game_links().clone();
        app.hardware
            .receiver_slots
            .insert(DOCK, inventory([2, 0, 255, 255, 1, 0, DONGLE as u8]));
        assert!(!app.save_profile_toggle(&filter, "external.exe"));
        app.hardware
            .receiver_slots
            .insert(DOCK, inventory(original));
        app.hardware.paired_routes.clear();
        assert!(!app.save_profile_toggle(&filter, "external.exe"));
        app.hardware.paired_routes.insert(DOCK);
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"dock", 2));
        assert!(!app.save_profile_toggle(&filter, "external.exe"));
        assert_eq!(*app.game_links(), initial);
    });
}

#[test]
fn polling_panel_matches_occupied_device_grid() {
    for width in [280., 420., 810., 1400.] {
        for count in 1..10 {
            let (columns, tile, extent) = device_grid_geometry(width, count);
            let occupied = columns.min(count);
            assert_eq!(extent, tile * occupied as f32 + 12. * (occupied - 1) as f32);
            assert!(extent <= width - 24. + 0.01);
        }
    }
}

#[test]
fn profile_footer_uses_actual_selected_or_other_profile_name() {
    assert_eq!(
        profile_status("Linked", &ProfileLink::Selected, Some("Custom FPS")),
        "Linked · Custom FPS"
    );
    assert_eq!(
        profile_status(
            "Linked",
            &ProfileLink::Other("Work 日本語".into()),
            Some("Default")
        ),
        "Linked · Work 日本語"
    );
    assert_eq!(
        profile_status("Unavailable", &ProfileLink::Other("Work".into()), None),
        "Unavailable · Work"
    );
    assert_eq!(
        profile_status("Linked", &ProfileLink::None, Some("Work")),
        "Linked"
    );
}

#[test]
fn profile_tile_reserves_room_for_both_text_rows_at_larger_font_sizes() {
    for (cover, title, status, spacing) in [
        (128., 18., 18., 7.),
        (88., 24., 28., 9.),
        (120., 42., 38., 12.),
    ] {
        let available_footer = profile_tile_height(cover, title, status, spacing) - cover - 14.;
        assert!(available_footer >= title + status + spacing);
    }
}

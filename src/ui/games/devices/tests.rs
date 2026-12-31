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
    let mut app = App::workspace(&Context::default());
    app.worker = Worker::scripted().0;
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
            |ui| app.linked_devices(ui),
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
        assert!(app.game_links()[id].profile_lighting.is_empty());
        app.desk.games_open = false;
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

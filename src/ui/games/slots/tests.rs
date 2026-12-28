use super::*;
use unsynapsed_engine::simulation::with_library_root;

fn key(id: u8) -> Slot {
    if id == 1 {
        Slot::named(id, "Default")
    } else {
        Slot {
            id,
            identity: Some([id; 16]),
            label: "Same name".into(),
        }
    }
}

fn connect(app: &mut App, pid: u16) -> Reader {
    app.hardware.connected = vec![pid];
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"game-slots", 11));
    app.online = [WIRED, DONGLE, DOCK].contains(&pid);
    if app.online {
        app.pid = pid;
        app.snap.slot = 1;
    }
    app.slot_readers().into_values().next().unwrap()
}

#[test]
fn fresh_library_can_link_a_device_bank_across_restarts_and_restore_after_alt_tab() {
    for pid in [WIRED, DONGLE, DOCK, 0x00a7, 0x0290] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            let reader = connect(&mut app, pid);
            let model = reader.model;
            assert!(app.game_choices().is_empty());
            let library = app.library.clone();
            app.edit_game(None);
            app.request_slots(reader);
            let Some((id, Job::ReadSlots(read), arrival)) = script.next_request() else {
                panic!("No directory read on {pid:04X}");
            };
            assert_eq!((read, arrival), (pid, Some(reader.unit)));
            let slots = vec![key(1), key(2), key(3)];
            script.deliver(Some(id), Reply::Slots(pid, Ok(slots.clone())));
            app.replies();
            assert_eq!(app.library, library);
            assert!(script.next_request().is_none());
            let d = &mut app.games.draft;
            let listed = d.slots.results[&model].1.as_ref().unwrap();
            let entries = options(&d.rule, model, &[], Some(reader), Some(listed));
            assert_eq!(entries.len(), 3);
            assert_ne!(label(&entries[1]), label(&entries[2]));
            assert!(entries.iter().all(|s| s.name.is_empty()));
            update(&mut d.rule, model, Some((entries[2].slot.clone(), true)));
            let link = d.rule.clone();
            let id = "sample.exe";
            assert!(app.save_game_links([(id.into(), link.clone())].into()));
            drop(app);
            let mut app = App::workspace(&ctx);
            app.test_desktop(&dir);
            assert_eq!(app.game_links().get(id), Some(&link));
            assert!(app.next_game_slots().is_empty());
            let reader = connect(&mut app, pid);
            assert_eq!(reader.model, model);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.games.active = vec![id.into()];
            assert!(app.games.in_focus(id, &link));
            assert!(app.games.focus.is_none());
            assert!(!app.games.in_focus(
                id,
                &Game {
                    while_focused: false,
                    ..link.clone()
                }
            ));
            let mut actions = app.next_game_slots();
            assert_eq!(actions.len(), 1);
            let launch = actions.pop().unwrap();
            assert_eq!(launch.slot, key(3));
            assert!(app.direct_game_slot(&launch));
            assert!(app.next_game_slots().is_empty());
            app.begin_switch(launch.clone());
            let Some((_, Job::Switch(change), unit)) = script.next_request() else {
                panic!("No stored slot activation on {pid:04X}");
            };
            assert_eq!(
                (unit, change.pid, change.target),
                (Some(reader.unit), pid, key(3))
            );
            assert_eq!(change.mouse, model == WIRED);
            assert!(change.rule.is_none() && !change.resume_only);
            app.games.confirmed(
                &launch,
                &Switched {
                    previous: key(1),
                    selected: key(3),
                    active: crate::worker::profiles::Active::Mouse(Box::default()),
                    warning: None,
                },
            );
            app.games.active.clear();
            let actions = app.next_game_slots();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].origin, Origin::Restore);
            assert_eq!(actions[0].from, Some(key(3)));
            assert_eq!(actions[0].slot, key(1));
            assert!(app.next_game_slots().is_empty());
            assert_eq!(app.library, library);
        });
    }
}

#[test]
fn linked_game_can_choose_the_second_copy_of_the_same_local_profile() {
    let mut app = App::workspace(&Context::default());
    let reader = connect(&mut app, DONGLE);
    let name = String::from("Game");
    app.library.profiles.push(Profile {
        name: name.clone(),
        ..Default::default()
    });
    for id in [2, 3] {
        app.library.onboard.insert(id, name.clone());
        app.library.stored_slots.insert(id, key(id));
    }
    let choices = app.game_choices();
    let options = options(
        &Game::new_link(),
        WIRED,
        &choices.iter().collect::<Vec<_>>(),
        Some(reader),
        Some(&[key(2), key(3)]),
    );
    assert_eq!(options, choices);
    assert_eq!(choices.len(), 2);
    assert_ne!(label(&choices[0]), label(&choices[1]));
    assert_eq!(choices[1].name, name);
    assert_eq!(choices[1].slot, key(3));
}

#[test]
fn an_old_link_does_not_gain_independent_switching_when_its_local_profile_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let reader = connect(&mut app, DONGLE);
        let mut game = Game::new_link();
        game.devices.insert(WIRED, key(2));
        let data = serde_json::to_value(&game).unwrap();
        assert!(data.get("direct_slots").is_none());
        let game: Game = serde_json::from_value(data).unwrap();
        assert!(app.save_game_links([("test.exe".to_owned(), game)].into()));
        app.games.active = vec!["test.exe".into()];
        assert!(app.next_game_slots().is_empty());
        let mut slot = reader.choice(&key(2));
        slot.origin = Origin::Game("test.exe".into());
        assert!(!app.direct_game_slot(&slot));
    });
}

#[test]
fn reconnect_invalidates_an_open_directory_and_unstable_or_number_only_slots_are_excluded() {
    let mut app = App::workspace(&Context::default());
    let first = connect(&mut app, DONGLE);
    app.edit_game(None);
    app.games.draft.slots.begin(first);
    app.hardware
        .arrivals
        .insert(DONGLE, Unit::new(DONGLE, b"game-slots", 12));
    app.linked_slots_read(DONGLE, Ok(vec![key(1), key(2)]));
    assert!(app.games.draft.slots.results.is_empty());
    let second = app.slot_readers()[&WIRED];
    assert_ne!(first, second);
    for id in [0, 6, 7, u8::MAX] {
        assert!(!second.accepts(&key(id)));
    }
    for identity in [None, Some([0; 16]), Some([u8::MAX; 16])] {
        assert!(!second.accepts(&Slot { identity, ..key(2) }));
    }
    app.games.draft.slots.begin(second);
    app.games.disconnected(second.pid);
    app.linked_slots_read(DONGLE, Ok(vec![key(1)]));
    assert!(app.games.draft.slots.results.is_empty());
    app.hardware.connected.push(DONGLE);
    assert!(app.slot_readers().is_empty());
    app.hardware.connected = vec![switching::NAGA_BLE];
    app.online = false;
    assert!(app.slot_readers().is_empty());
}

#[test]
fn every_supported_usb_directory_uses_the_catalog_model_and_rejects_a_renamed_replacement() {
    let mut app = App::workspace(&Context::default());
    let mut seen = BTreeSet::new();
    for (&pid, p) in PRODUCTS.iter().filter(|(_, p)| !p.dedicated()) {
        app.hardware.connected = vec![pid];
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"unit", 1));
        let readers = app.slot_readers();
        let Some(spec) = onboard::spec(pid).filter(|s| s.slots > 1 && !p.bluetooth) else {
            assert!(readers.is_empty());
            continue;
        };
        seen.insert(p.family);
        let reader = readers[&p.model];
        assert!(reader.accepts(&key(spec.slots)));
        assert!(!reader.accepts(&key(spec.slots + 1)));
        let mut saved = reader.choice(&key(2));
        saved.name = "Local".into();
        let mut game = Game::new_link();
        update(&mut game, p.model, Some((key(2), false)));
        let entries = options(
            &game,
            p.model,
            &[&saved],
            Some(reader),
            Some(&[key(1), key(2)]),
        );
        assert_eq!(entries[1].name, "Local");
        let changed = Slot {
            identity: Some([24; 16]),
            ..key(2)
        };
        let fresh = options(
            &game,
            p.model,
            &[&saved],
            Some(reader),
            Some(std::slice::from_ref(&changed)),
        );
        assert_eq!(fresh.len(), 1);
        assert!(fresh[0].name.is_empty());
        assert_eq!(fresh[0].slot, changed);
        update(&mut game, p.model, Some((changed, true)));
        assert!(game.direct_slots.contains(&p.model));
        update(&mut game, p.model, None);
        assert!(game.devices.is_empty() && game.direct_slots.is_empty());
    }
    assert!(seen.contains("Keyboard") && seen.contains("Mouse"));
}

#[test]
fn fresh_device_slot_picker_reads_only_on_click_and_selects_an_explicit_bank() {
    for &language in Language::ALL {
        language.activate();
        let ctx = Context::default();
        configure(&ctx);
        let mut app = App::workspace(&ctx);
        let reader = connect(&mut app, DOCK);
        let readers = app.slot_readers();
        let original = Game::new_link();
        let mut rule = original.clone();
        let mut directory = Directory::default();
        let frame = |rule: &mut Game, directory: &Directory, events| {
            let mut read = None;
            let output = offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 520.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    read = directory.show(ui, rule, &[], &readers, false);
                },
            );
            (output, read)
        };
        let position = |output: &FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == label => {
                        assert!(
                            !t.galley.elided && t.visual_bounding_rect().right() <= 282.,
                            "{language:?} {label}"
                        );
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label} for {language:?}"))
        };
        let click = |rule: &mut Game, directory: &Directory, label: &str| {
            let (output, read) = frame(rule, directory, vec![]);
            assert!(read.is_none());
            let pos = position(&output, label);
            frame(rule, directory, vec![Event::PointerMoved(pos)]);
            frame(
                rule,
                directory,
                [true, false]
                    .into_iter()
                    .map(|pressed| Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    })
                    .collect(),
            )
            .1
        };
        assert_eq!(
            click(&mut rule, &directory, tr("Read onboard slots")),
            Some(reader)
        );
        assert_eq!(rule, original);
        directory.begin(reader);
        directory.finish(reader, Ok(vec![key(1), key(2), key(3)]));
        assert!(click(&mut rule, &directory, tr("None")).is_none());
        assert_eq!(rule, original);
        frame(&mut rule, &directory, vec![]);
        let label = label(&reader.choice(&key(3)));
        assert!(click(&mut rule, &directory, &label).is_none());
        assert_eq!(rule.devices.get(&WIRED), Some(&key(3)), "{language:?}");
        assert!(rule.direct_slots.contains(&WIRED));
    }
}

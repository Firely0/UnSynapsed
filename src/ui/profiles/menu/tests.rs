use super::*;
use crate::product::{Preference, keymaps};

#[test]
fn local_add_and_duplicate_names_do_not_stack_suffixes_or_exceed_the_limit() {
    let group = Group::Catalog(NAGA_V2);
    let mut library = Library::default();
    assert_eq!(group.suggested(&library, None), "Default 1");
    let set = library.products.entry(NAGA_V2).or_default();
    for name in ["Default 1", "Play", "play (1)", "Play (3)"] {
        set.entries.insert(name.into(), Default::default());
    }
    assert_eq!(group.suggested(&library, None), "Default 2");
    assert_eq!(group.suggested(&library, Some("Play (3)")), "Play (2)");
    for name in ["Default 2", "Play (2)"] {
        library.profiles.push(Profile {
            name: name.into(),
            target: Target::V2,
            ..Default::default()
        });
    }
    assert_eq!(group.suggested(&library, None), "Default 3");
    assert_eq!(group.suggested(&library, Some("Play")), "Play (4)");
    assert!(!group.contains(&library, "Play (2)"));
    for op in [Action::New, Action::Duplicate, Action::Rename] {
        assert!(group.change(&mut library, op, "Play", "PLAY (2)").is_err());
    }
    assert_eq!(
        group.suggested(&library, Some("Work (EU)")),
        "Work (EU) (1)"
    );
    let name = group.suggested(&library, Some(&"ä".repeat(128)));
    assert_eq!(name.chars().count(), 128);
    assert!(name.ends_with(" (1)"));
    assert_eq!(
        Group::Dedicated(Target::Mouse).suggested(&library, None),
        "Default"
    );
}

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> Vec<(String, Pos2)> {
    offscreen_frame(
        ctx,
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., 760.))),
            events,
            ..Default::default()
        },
        |ui| {
            let r = ui.max_rect();
            app.header(&mut child(ui, r.with_max_y(126.), "header"));
        },
    )
    .shapes
    .iter()
    .filter_map(|s| match &s.shape {
        Shape::Text(t) => Some((
            t.galley.text().to_owned(),
            t.visual_bounding_rect().center(),
        )),
        _ => None,
    })
    .collect()
}

fn click(ctx: &Context, app: &mut App, pos: Pos2) -> Vec<(String, Pos2)> {
    frame(ctx, app, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            vec![Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            }],
        );
    }
    frame(ctx, app, vec![])
}

#[test]
fn ellipsis_opens_a_menu_for_each_editor_and_rename_stays_in_the_selector() {
    for (pid, page) in [
        (WIRED, Screen::Customize),
        (DOCK, Screen::DockLighting),
        (NAGA_V2, Screen::Product),
    ] {
        let ctx = Context::default();
        let mut app = App::workspace(&ctx);
        app.pid = DOCK;
        app.page = page;
        if page == Screen::Product {
            app.open_product(pid);
            app.library.products.entry(pid).or_default();
        } else {
            let target = if pid == WIRED {
                Target::Mouse
            } else {
                Target::Dock
            };
            let p = Profile {
                name: "Local".into(),
                target,
                ..Default::default()
            };
            app.library.profiles.push(p.clone());
            app.library.selected.insert(target, p.name.clone());
            app.set_editor(p);
        }
        let original = app.library.clone();
        frame(&ctx, &mut app, vec![]);
        let entries = click(&ctx, &mut app, pos2(296., 101.));
        assert!(!app.desk.more);
        let mut previous = 0.;
        for title in [
            "Add",
            "Import",
            "Link Games",
            "Profile status",
            "Rename",
            "Duplicate",
            "Export",
            "Reset",
            "Delete",
        ] {
            if pid == DOCK && title == "Reset" {
                assert!(!entries.iter().any(|(s, _)| s == title));
                continue;
            }
            let pos = entries
                .iter()
                .find(|(s, _)| s == title)
                .unwrap_or_else(|| panic!("{pid:04x} · {title} · {entries:?}"))
                .1;
            assert!(pos.y > previous);
            previous = pos.y;
        }
        let rename = entries.iter().find(|(s, _)| s == "Rename").unwrap().1;
        click(&ctx, &mut app, rename);
        assert!(app.profile_menu.rename.is_some(), "{pid:04x}");
        frame(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(!app.profile_menu.busy());
        assert!(original == app.library);
        assert!(!app.writes.in_progress() && app.pending.is_none());
    }
}

#[test]
fn after_a_physical_switch_an_old_menu_request_cannot_open_reset() {
    let mut app = App::workspace(&Context::default());
    app.page = Screen::Customize;
    app.online = true;
    app.snap.slot = 1;
    let owner = app
        .menu_owner(Group::Dedicated(Target::Mouse), WIRED)
        .unwrap();
    app.snap.slot = 2;
    app.snap.named_slot = Some(Slot::named(2, "Desk"));
    app.profile_action(Request {
        owner,
        item: Item::Reset,
    });
    assert!(app.profile_menu.reset.is_none());
    assert!(!app.writes.in_progress() && app.pending.is_none());
}

#[test]
fn unresolved_slot_names_do_not_make_two_physical_slots_interchangeable() {
    let mut app = App::workspace(&Context::default());
    app.page = Screen::Customize;
    app.online = true;
    app.snap.slot = 2;
    let mouse = app
        .menu_owner(Group::Dedicated(Target::Mouse), WIRED)
        .unwrap();
    assert!(mouse.current(&app) && app.current_mouse_slot().is_none());
    app.snap.slot = 3;
    assert!(!mouse.current(&app));

    app.open_product(NAGA_V2);
    app.catalog_slot(NAGA_V2, 2, None);
    let owner = app.menu_owner(Group::Catalog(NAGA_V2), NAGA_V2).unwrap();
    assert!(owner.current(&app));
    app.catalog_slot(NAGA_V2, 3, None);
    app.profile_action(Request {
        owner,
        item: Item::Reset,
    });
    assert!(!app.profile_menu.busy());
    assert!(!app.writes.in_progress() && app.pending.is_none());
}

#[test]
fn a_stored_keymap_is_protected_even_when_another_map_is_selected() {
    let mut app = App::workspace(&Context::default());
    let model = 0x22b;
    app.open_product(model);
    let set = app.library.products.entry(model).or_default();
    set.entries.insert("Second".into(), Default::default());
    set.link_slot(2, Some(1), "Default".into());
    set.link_slot(2, Some(2), "Second".into());
    let owner = app.menu_owner(Group::Catalog(model), model).unwrap();
    assert_eq!(owner.name, "Default");
    assert!(owner.delete_reason(&app.library).is_some());
    app.profile_action(Request {
        owner,
        item: Item::Delete,
    });
    assert!(app.profile_removal.is_none());
    assert!(app.pending.is_none());
}

fn activated_mouse() -> App {
    let mut app = App::workspace(&Context::default());
    let p = &PRODUCTS[&NAGA_V2];
    app.open_product(p.pid);
    app.hardware.connected.push(p.pid);
    app.hardware.plates.insert(p.pid, 6);
    app.switching
        .observe(p.pid, 2, Some(Slot::named(2, "Stored")));
    let set = app.library.products.entry(p.model).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert(
        "side-2-KEY_2".into(),
        crate::product::Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        },
    );
    let plan = app.manual_plan(p, "Default").unwrap().unwrap();
    assert_eq!(plan.key_count(), 1);
    // Simulate the confirmed reply. The selection is unchanged, so no
    // library or desktop preferences need to be written.
    app.live_buttons_applied(plan);
    assert_eq!(app.live_button_owner(p.pid), Some("Default"));
    app
}

#[test]
fn renames_keep_the_verified_button_owner_until_a_different_activation() {
    let mut app = activated_mouse();
    let p = &PRODUCTS[&NAGA_V2];
    let group = Group::Catalog(p.model);
    for (from, to) in [("Default", "Work"), ("Work", "Office")] {
        group
            .change(&mut app.library, Action::Rename, from, to)
            .unwrap();
        app.switching.rename_local(group, from, to);
        assert!(app.live_catalog_profile(p.pid));
        assert_eq!(app.live_button_owner(p.pid), Some("Default"));
    }
    group
        .change(&mut app.library, Action::New, "Office", "Default")
        .unwrap();
    app.library.products.get_mut(&p.model).unwrap().selected = "Default".into();
    assert!(app.live_button_owner(p.pid).is_none());
    assert!(app.pending.is_none() && !app.writes.in_progress());
    let release = app.manual_plan(p, "Default").unwrap().unwrap();
    assert_eq!((release.key_count(), release.dpi), (0, None));
}

#[test]
fn local_reset_preserves_the_next_explicit_release_until_disconnect_or_slot_change() {
    let p = &PRODUCTS[&NAGA_V2];
    for all in [false, true] {
        let mut app = activated_mouse();
        reset::reset(&mut app.library, Group::Catalog(p.model), "Default", all).unwrap();
        app.forget_local_activation(Group::Catalog(p.model), "Default");
        app.preview_catalog_profile(p, "Default");
        assert!(app.catalog_preview(p.pid));
        assert!(app.live_button_owner(p.pid).is_none());
        assert!(app.pending.is_none() && !app.writes.in_progress());
        let release = app.manual_plan(p, "Default").unwrap().unwrap();
        assert_eq!((release.key_count(), release.dpi), (0, None));
        assert_eq!(release.expected_key, Some(Slot::named(2, "Stored")));
        assert!(app.current_plan(&release));
        if all {
            app.switching.disconnect(p.pid);
        } else {
            app.switching
                .observe(p.pid, 2, Some(Slot::named(2, "New slot")));
        }
        assert!(!app.current_plan(&release));
        assert!(app.manual_plan(p, "Default").unwrap().is_none());
    }
}

#[test]
fn offline_reset_and_selection_do_not_queue_a_release_for_a_new_connection() {
    let p = &PRODUCTS[&NAGA_V2];
    let mut app = activated_mouse();
    app.hardware.connected.clear();
    app.switching.disconnect(p.pid);
    reset::reset(&mut app.library, Group::Catalog(p.model), "Default", true).unwrap();
    app.forget_local_activation(Group::Catalog(p.model), "Default");
    app.select_catalog_profile(p, "Default");
    app.hardware.connected.push(p.pid);
    assert!(app.manual_plan(p, "Default").unwrap().is_none());
    assert!(!app.live_catalog_profile(p.pid));
    assert!(app.pending.is_none() && !app.writes.in_progress());
}

#[test]
fn deleting_the_active_copy_leaves_a_release_for_an_empty_or_implicit_default() {
    let p = &PRODUCTS[&NAGA_V2];
    let group = Group::Catalog(p.model);
    for keep_another in [false, true] {
        let mut app = activated_mouse();
        if keep_another {
            group
                .change(&mut app.library, Action::New, "Default", "Empty")
                .unwrap();
        }
        assert!(group.remove(&mut app.library, "Default"));
        app.profile_removed(group, "Default", true);
        assert!(app.live_button_owner(p.pid).is_none());
        assert!(app.pending.is_none() && !app.writes.in_progress());
        let name = if keep_another { "Empty" } else { "Default" };
        let release = app.manual_plan(p, name).unwrap().unwrap();
        assert_eq!((release.key_count(), release.dpi), (0, None));
        assert!(app.current_plan(&release));
        assert!(app.manual_plan(&PRODUCTS[&0xa8], name).unwrap().is_none());
        if keep_another {
            app.live_buttons_applied(release);
            assert_eq!(app.live_button_owner(p.pid), Some("Empty"));
        }
    }
}

#[test]
fn full_keypad_reset_restores_new_keyboard_defaults_only_for_that_profile() {
    use crate::game_input::quick::Keyboard;

    let model = 0x02eb;
    for legacy in [false, true] {
        let mut lib = Library::default();
        let set = lib.products.entry(model).or_default();
        set.entries.insert("Other".into(), Default::default());
        if !legacy {
            Keyboard::initialize(model, set, "Default");
        }
        let map = keymaps::Member {
            bank: "Tools".into(),
            id: 4,
        };
        keymaps::attach(set, "Default", Some(map.clone())).unwrap();
        assert_eq!(Keyboard::get(set).override_mapped, legacy);

        reset::reset(&mut lib, Group::Catalog(model), "Default", false).unwrap();
        let set = &lib.products[&model];
        assert_eq!(Keyboard::get(set).override_mapped, legacy);
        assert_eq!(keymaps::member(set, "Default"), Some(&map));

        reset::reset(&mut lib, Group::Catalog(model), "Default", true).unwrap();
        let set = lib.products.get_mut(&model).unwrap();
        assert_eq!(Keyboard::get(set), Keyboard::initial(model));
        assert_eq!(keymaps::member(set, "Default"), Some(&map));
        set.selected = "Other".into();
        assert!(Keyboard::get(set).override_mapped);
    }
}

#[test]
fn reset_clears_both_layers_and_preserves_keymap_membership_and_slots() {
    let mut lib = Library::default();
    let m = 0x22b;
    let set = lib.products.entry(m).or_default();
    set.link_slot(2, Some(3), "Default".into());
    set.entries.insert("Other".into(), Default::default());
    for layers in set.entries.values_mut() {
        for layer in layers {
            layer.insert("key".into(), Default::default());
        }
    }
    let prefs = set.preferences.entry("Default".into()).or_default();
    prefs.insert(
        keymaps::FIELD.into(),
        Preference::Keymap(keymaps::Member {
            bank: "Test".into(),
            id: 3,
        }),
    );
    prefs.insert("Keep".into(), Preference::Toggle(true));
    set.stage_options
        .entry("Default".into())
        .or_default()
        .insert(m, Default::default());
    reset::reset(&mut lib, Group::Catalog(m), "Default", false).unwrap();
    let set = &lib.products[&m];
    assert!(set.entries["Default"].iter().all(|l| l.is_empty()));
    assert!(
        set.stage_options.contains_key("Default")
            && set.preferences["Default"].contains_key("Keep")
    );
    reset::reset(&mut lib, Group::Catalog(m), "Default", true).unwrap();
    let set = &lib.products[&m];
    assert!(!set.stage_options.contains_key("Default"));
    assert_eq!(set.preferences["Default"].len(), 1);
    assert_eq!(keymaps::member(set, "Default").unwrap().id, 3);
    assert_eq!(set.onboard[&2], "Default");
    assert_eq!(set.keymaps[&2][&3], "Default");
    assert!(set.entries["Other"].iter().all(|l| l.contains_key("key")));
}

#[test]
fn linked_games_action_keeps_the_named_profile_and_the_unit_that_opened_the_menu() {
    let mut app = App::workspace(&Context::default());
    let (worker, _script) = Worker::scripted();
    app.worker = worker;
    app.open_product(NAGA_V2);
    let set = app.library.products.entry(NAGA_V2).or_default();
    set.entries.insert("Work".into(), Default::default());
    set.selected = "Work".into();
    let arrival = |n| crate::catalog::units::Unit::new(NAGA_V2, b"a", n);
    app.hardware.arrivals.insert(NAGA_V2, arrival(1));
    app.desk.game_filter = "retained search".into();
    let owner = app.menu_owner(Group::Catalog(NAGA_V2), NAGA_V2).unwrap();
    app.profile_action(Request {
        owner,
        item: Item::Games,
    });
    assert!(app.profile_games_active() && app.profile_games_current());
    assert!(app.desk.game_filter.is_empty());
    let mut game = crate::games::Game::new_link();
    let target = crate::studio::Output::model(NAGA_V2);
    game.profile_lighting.insert(target, "Default".into());
    assert!(!app.show_game_link("demo", &game));
    game.profile_lighting.insert(target, "Work".into());
    assert!(app.show_game_link("demo", &game));
    app.hardware.arrivals.insert(NAGA_V2, arrival(2));
    assert!(!app.profile_games_current());
}

#[test]
fn profile_menu_counts_lighting_only_links_once_per_game_for_this_device() {
    use crate::{
        games::{Game, Games, LocalKeys},
        studio::Output,
    };
    let library = Library::default();
    let mut games = Games::new();
    let owner = Owner {
        group: Group::Dedicated(Target::Dock),
        pid: DOCK,
        source: Source::capture(&App::workspace(&Context::default()), DOCK, DOCK),
        slot_id: None,
        slot: None,
        name: "Work".into(),
    };
    for (key, id, removed) in [("a", DOCK, false), ("b", WIRED, false), ("c", DOCK, true)] {
        let mut game = Game {
            removed,
            ..Default::default()
        };
        game.profile_lighting
            .insert(Output::model(id), "Work".into());
        games.insert(key.into(), game);
    }
    assert_eq!(owner.count_links(&library, &games), 1);
    games.get_mut("b").unwrap().mouse = Some(LocalKeys {
        model: WIRED,
        profile: "Work".into(),
    });
    let mouse = Owner {
        group: Group::Dedicated(Target::Mouse),
        pid: WIRED,
        ..owner
    };
    assert_eq!(mouse.count_links(&library, &games), 1);
    let mut library = library;
    library.profiles.push(Profile {
        name: "Work".into(),
        ..Default::default()
    });
    library.onboard.insert(2, "Work".into());
    let other = games.get_mut("a").unwrap();
    other.devices.insert(WIRED, Slot::named(2, "Work"));
    other.direct_slots.insert(WIRED);
    // A direct device link keeps working if the local copy is removed.
    assert_eq!(mouse.count_links(&library, &games), 1);
    games.get_mut("a").unwrap().direct_slots.clear();
    assert_eq!(mouse.count_links(&library, &games), 2);
    let ble = Owner {
        group: Group::Catalog(WIRED),
        pid: crate::ui::switching::NAGA_BLE,
        ..mouse.clone()
    };
    assert_eq!(ble.count_links(&library, &games), 0);
    games.entry("bluetooth".into()).or_default().mouse = Some(LocalKeys {
        model: ble.pid,
        profile: "Work".into(),
    });
    assert_eq!(ble.count_links(&library, &games), 1);
    assert_eq!(mouse.count_links(&library, &games), 2);
}

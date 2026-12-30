use super::*;
use crate::worker::KeyRead;

#[test]
fn only_the_live_profile_caption_follows_the_language() {
    use crate::i18n::Language;
    let mut app = connected();
    app.set_editor(app.live_profile(Target::Mouse));
    app.set_editor(app.live_profile(Target::Dock));
    Language::Japanese.activate();
    assert_eq!(app.profile_caption(Target::Mouse), tr("On mouse"));
    assert_eq!(app.profile_caption(Target::Dock), tr("On dock"));
    for name in ["On mouse", "On dock", "Save", "ゲーム {0}"] {
        app.library.profiles.push(Profile {
            name: name.into(),
            ..Profile::default()
        });
        app.library.selected.insert(Target::Mouse, name.into());
        assert_eq!(app.profile_caption(Target::Mouse), name);
    }
    Language::English.activate();
}

fn connected() -> App {
    let ctx = Context::default();
    let mut a = App::workspace(&ctx);
    a.pid = DOCK;
    a.online = true;
    a.snap.slot = 1;
    a.snap.native_dim = Some((true, 1));
    for zone in [1, 4, 5, DOCK_ZONE] {
        a.snap.profile.lights.insert(
            zone,
            Light {
                level: if zone == DOCK_ZONE { 20 } else { 10 },
                effect: 1,
                ..Default::default()
            },
        );
    }
    a.show_device_settings();
    a
}

#[test]
fn profile_options_follow_the_verified_copy_and_hide_stale_activity() {
    let mut app = connected();
    let p = Profile {
        name: "Save".into(),
        ..Default::default()
    };
    let index = app.library.profiles.len();
    app.library.profiles.push(p.clone());
    for id in [2, 3] {
        app.library.onboard.insert(id, p.name.clone());
        app.library.stored_slots.insert(
            id,
            Slot {
                id,
                label: p.name.clone(),
                identity: Some([id; 16]),
            },
        );
    }
    app.snap.slot = 3;
    app.snap.named_slot = app.library.mouse_slot(3);
    assert_eq!(app.mouse_selection(index).unwrap().slot.id, 3);
    assert_eq!(app.dedicated_profile_option(&p), "Save   • Active");
    app.switching.local.insert(WIRED, "Other".into());
    assert_eq!(app.dedicated_profile_option(&p), "Save   · Slot 3");
    app.switching.local.clear();
    app.snap.named_slot.as_mut().unwrap().identity = Some([77; 16]);
    assert_eq!(app.mouse_selection(index).unwrap().slot.id, 2);
    assert_eq!(app.dedicated_profile_option(&p), "Save   · Slot 2");
    app.snap.named_slot = app.library.mouse_slot(3);
    app.hardware.refresh(Err("Unavailable".into()), false);
    assert!(!app.dedicated_profile_option(&p).contains("Active"));
    app.library.onboard.clear();
    app.switching.local.insert(WIRED, p.name.clone());
    assert_eq!(app.dedicated_profile_option(&p), p.name);
}

#[test]
fn selecting_dock_lighting_keeps_the_previous_editor_until_verified() {
    let mut app = connected();
    let previous = app.desk.dock.clone();
    let mut next = previous.clone();
    next.name = "Evening".into();
    next.lights.get_mut(&DOCK_ZONE).unwrap().level = 42;
    app.library.profiles.push(next.clone());
    let original = app.library.clone();
    app.choose_profile_item(Target::Dock, Some(0), false);
    assert!(
        matches!(app.confirmation.take(), Some(Job::Apply(Section::Lights, p, _)) if *p == next)
    );
    assert!(app.pending.is_none());
    assert_eq!(app.desk.dock, previous);
    assert_eq!(app.library, original);
    app.dock_activated(next.clone());
    assert!(app.desk.message.is_some());
    assert_eq!(app.desk.dock, previous);
    assert!(!app.switching.local.contains_key(&DOCK));
    app.library.selected.insert(Target::Dock, next.name.clone());
    app.snap
        .profile
        .lights
        .insert(DOCK_ZONE, next.lights[&DOCK_ZONE]);
    app.dock_activated(next.clone());
    assert_eq!(app.switching.local.get(&DOCK), Some(&next.name));
    assert_eq!(app.desk.dock, next);
}

#[test]
fn firmware_switch_replaces_only_the_mouse_editor_and_checks_the_slot_identity() {
    let mut app = connected();
    for (slot, name, value) in [(1, "Desk", 4), (2, "Game", 8)] {
        let mut profile = Profile {
            name: name.into(),
            ..Default::default()
        };
        profile.maps.insert(
            65,
            Binding {
                value,
                ..Default::default()
            },
        );
        app.library.profiles.push(profile.clone());
        app.library.remember_slot(slot, profile).unwrap();
    }
    app.library.selected.insert(Target::Mouse, "Desk".into());
    let before = app.library.clone();
    app.show_device_settings();
    assert_eq!(app.profile_label(Target::Mouse), "Desk");
    let dock = app.desk.dock.clone();
    let mut next = app.snap.clone();
    next.slot = 2;
    next.named_slot = Some(Slot::named(2, "Game"));
    next.bindings
        .insert(65, app.library.profiles[1].maps[&65].encode().unwrap());
    app.slot_changed(next.clone());
    assert_eq!(app.profile_label(Target::Mouse), "Game");
    assert_eq!(app.p.maps[&65].value, 8);
    assert_eq!(app.desk.dock, dock);
    assert_eq!(app.library, before);
    next.bindings.insert(65, [0; 7]);
    app.slot_changed(next.clone());
    assert!(!app.p.maps.contains_key(&65));
    let mut key = Slot::named(2, "Game");
    key.identity = Some([1; 16]);
    app.library.stored_slots.insert(2, key.clone());
    next.named_slot = Some(key.clone());
    app.refresh_settings(next.clone(), KeyRead::Unchanged);
    assert!(app.linked_mouse());
    key.identity = Some([2; 16]);
    next.named_slot = Some(key);
    app.refresh_settings(next.clone(), KeyRead::Unchanged);
    assert!(!app.linked_mouse());
    assert_eq!(app.profile_label(Target::Mouse), "On mouse");
    next.named_slot = Some(Slot::named(2, "Other"));
    app.refresh_settings(next, KeyRead::Unchanged);
    assert_eq!(app.profile_label(Target::Mouse), "On mouse");
    assert!(app.p.maps.is_empty());
    assert!(Group::Dedicated(Target::Mouse).remove(&mut app.library, "Game"));
    assert!(!app.library.onboard.contains_key(&2));
}

#[test]
fn saving_one_restored_button_preserves_live_and_saved_settings_separately() {
    let mut a = connected();
    let mut game = Profile {
        name: "Game".into(),
        smart: true,
        ..Default::default()
    };
    let binding = Binding {
        kind: ActionKind::MacroRepeat,
        value: 0,
        count: 3,
        ..Default::default()
    };
    game.maps.insert(65, binding.clone());
    game.macro_names.insert(65, "Action (1) (1)".into());
    let mut other = game.clone();
    other.name = "Other".into();
    a.library.profiles = vec![game.clone(), other.clone()];
    a.library.selected.insert(Target::Mouse, game.name.clone());
    for name in ["Action (1)", "Action (1) (1)"] {
        a.library.macros.push(Sequence {
            name: name.into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
    }
    a.show_device_settings();
    assert_eq!(a.p.name, "On mouse");
    a.save_as.insert(Target::Mouse, other.name.clone());
    a.p.maps.insert(68, Binding::default());
    a.local_macro = Some("Action (1)".into());
    let (draft, next) = a.edited_assignment(65, Some(binding)).unwrap();
    game.macro_names.insert(65, "Action (1)".into());
    a.library = next.unwrap();
    assert_eq!(a.library.profiles, [game.clone(), other]);
    assert!(draft.maps.contains_key(&68));
    assert!(!draft.smart && draft.lights[&4].level == 10);
    assert_eq!(draft.macro_names, game.macro_names);
    a.load_local_profile(Target::Mouse, Some(0), false);
    assert_eq!(a.p, game);
    assert!(!a.save_as.contains_key(&Target::Mouse));
    let (_, next) = a.edited_assignment(65, None).unwrap();
    let cleared = &next.unwrap().profiles[0];
    assert!(!cleared.maps.contains_key(&65) && !cleared.macro_names.contains_key(&65));
}

#[test]
fn explicit_live_edits_stay_local_to_the_editor_and_failed_saves_keep_the_drawer_open() {
    let mut a = connected();
    let game = Profile {
        name: "Game".into(),
        ..Default::default()
    };
    a.library.profiles.push(game.clone());
    a.load_local_profile(Target::Mouse, None, false);
    assert_eq!(a.assignment_profile(), None);
    a.save_assignment(65, Some(Binding::default()));
    assert!(a.p.maps.contains_key(&65));
    assert_eq!(a.library.profiles[0], game);
    assert!(a.library.selected.is_empty());
    // Key Binds may open a saved profile directly without selecting it first.
    a.set_editor(game.clone());
    let (_, next) = a.edited_assignment(321, Some(Binding::default())).unwrap();
    assert_eq!(next.unwrap().selected[&Target::Mouse], game.name);
    assert!(a.edited_assignment(1, Some(Binding::default())).is_err());
    a.desk.assignment = true;
    a.load_error = Some("Read error".into());
    a.save_assignment(321, Some(Binding::default()));
    assert!(a.desk.assignment && a.desk.message.is_some());
    assert_eq!(a.library.profiles[0], game);
    assert_eq!(a.p, game);
    assert!(a.pending.is_none());
}

#[test]
fn reconnect_prefers_onboard_settings_but_named_profiles_still_load() {
    let mut a = connected();
    let mut mouse = a.p.clone();
    mouse.name = "Game".into();
    mouse.smart = true;
    mouse.maps.insert(64, Binding::default());
    for l in mouse.lights.values_mut() {
        l.level = 1;
    }
    let mut dock = a.desk.dock.clone();
    dock.name = "Desk".into();
    dock.lights.get_mut(&DOCK_ZONE).unwrap().level = 1;
    for p in [mouse, dock] {
        a.library.selected.insert(p.target, p.name.clone());
        a.library.profiles.push(p);
    }
    let original = a.library.clone();
    a.online = false;
    a.restore_profiles();
    assert_eq!(a.p.lights[&4].level, 1);
    a.online = true;
    a.show_device_settings();
    assert_eq!(a.p.name, "On mouse");
    assert_eq!(a.profile_label(Target::Mouse), "Game");
    assert_eq!(a.profile_label(Target::Dock), "Desk");
    assert_eq!(a.p.maps, a.library.profiles[0].maps);
    assert!(!a.p.smart);
    assert!(a.p.lights.values().all(|l| l.level == 10));
    assert_eq!(a.p.lights.len(), 3);
    assert_eq!(a.desk.dock.lights[&DOCK_ZONE].level, 20);
    assert!(!a.needs_apply(Section::All));
    a.p.lights.get_mut(&4).unwrap().level = 9;
    assert!(a.needs_apply(Section::Lights));
    a.p.lights.get_mut(&4).unwrap().level = 10;
    assert!(!a.needs_apply(Section::Lights));
    std::mem::swap(&mut a.p, &mut a.desk.dock);
    assert!(!a.needs_apply(Section::Lights));
    std::mem::swap(&mut a.p, &mut a.desk.dock);
    a.load_local_profile(Target::Mouse, Some(0), false);
    assert_eq!(a.p.lights[&4].level, 1);
    assert!(a.needs_apply(Section::Lights));
    assert!(a.needs_apply(Section::Keys));
    assert!(a.needs_apply(Section::Sensor));
    assert!(a.library == original);
}

#[test]
fn another_read_updates_untouched_settings_without_erasing_drafts() {
    let mut a = connected();
    a.p.lights.get_mut(&4).unwrap().level = 30;
    a.p.low = 25;
    let mut next = a.snap.clone();
    next.profile.sleep = 600;
    next.profile.lights.get_mut(&5).unwrap().level = 60;
    next.profile.lights.get_mut(&DOCK_ZONE).unwrap().level = 55;
    a.refresh_settings(next, KeyRead::Scanned(Default::default()));
    assert_eq!(a.p.lights[&4].level, 30);
    assert_eq!(a.p.lights[&5].level, 60);
    assert_eq!(a.desk.dock.lights[&DOCK_ZONE].level, 55);
    assert_eq!((a.p.sleep, a.p.low), (600, 25));
    let mut next = a.snap.clone();
    next.profile.low = 25;
    a.refresh_settings(next, KeyRead::Unchanged);
    assert!(!a.needs_apply(Section::Power));
    assert!(a.needs_apply(Section::Lights));
}

#[test]
fn wheel_and_host_rules_compare_only_active_settings() {
    let mut a = connected();
    a.p.options.minutes = 6;
    a.p.game_hz = 2000;
    a.p.eco_hz = 500;
    assert!(!a.needs_apply(Section::All));
    a.p.mode = 1;
    assert!(a.needs_apply(Section::Wheel));
    a.p.mode = 0;
    assert!(!a.needs_apply(Section::Wheel));
    a.p.options.idle = true;
    assert!(a.needs_apply(Section::Lights));
    a.p.eco = true;
    assert!(a.needs_apply(Section::Power));
    a.p.smart = true;
    assert!(a.needs_apply(Section::Sensor));
}

#[test]
fn compare_reports_and_only_trust_local_macros_after_verified_apply() {
    let mut a = connected();
    let shortcut = Binding::default();
    let mut report = shortcut.encode().unwrap();
    report[1] = 0;
    a.snap.bindings.insert(64, report);
    a.p.maps.insert(64, shortcut);
    assert!(!a.needs_apply(Section::Keys));
    a.p.maps.get_mut(&64).unwrap().mods = 1;
    assert!(a.needs_apply(Section::Keys));
    let mut binding = Binding::new(ActionKind::MacroRepeat);
    binding.value = 0;
    let seq = Sequence {
        steps: vec![Step::Down(4), Step::Up(4)],
        ..Default::default()
    };
    a.library.macros.push(seq.clone());
    a.p.maps.insert(64, binding.clone());
    a.p.macro_names.insert(64, seq.name.clone());
    binding.value = 17;
    a.snap.ids.push(17);
    a.snap.names.insert(17, seq.name.clone());
    a.snap.bindings.insert(64, binding.encode().unwrap());
    assert!(a.needs_apply(Section::Keys));
    a.refresh_settings(
        a.snap.clone(),
        KeyRead::Applied {
            resolved: [(64, binding)].into(),
            local: vec![seq],
        },
    );
    assert!(!a.needs_apply(Section::Keys));
    a.library.macros[0].steps.insert(1, Step::Delay(40));
    assert!(a.needs_apply(Section::Keys));
}

#[test]
fn scan_requires_the_current_slots_events_before_clearing_apply() {
    let mut a = connected();
    let seq = Sequence {
        name: "Example".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    };
    let mut p = Profile {
        name: "Game".into(),
        ..Default::default()
    };
    let mut action = Binding::new(ActionKind::MacroRepeat);
    action.value = 0;
    p.maps.insert(65, action.clone());
    p.macro_names.insert(65, seq.name.clone());
    a.library.macros.push(seq.clone());
    a.library.selected.insert(Target::Mouse, p.name.clone());
    a.library.profiles.push(p);
    a.show_device_settings();
    assert!(!a.needs_apply(Section::Keys));
    a.desk.scanned = true;
    let mut snapshot = a.snap.clone();
    action.value = 17;
    snapshot.bindings.insert(65, action.encode().unwrap());
    snapshot.ids = vec![17, 18];
    snapshot.names = [(17, seq.name.clone()), (18, seq.name.clone())].into();
    let check = |a: &mut App, id, seq: &Sequence| {
        a.refresh_settings(
            snapshot.clone(),
            KeyRead::Scanned([(id, seq.clone())].into()),
        );
        a.needs_apply(Section::Keys)
    };
    assert!(check(&mut a, 18, &seq));
    assert!(!check(&mut a, 17, &seq));
    let mut changed = seq.clone();
    changed.steps.insert(1, Step::Delay(25));
    assert!(check(&mut a, 17, &changed));
    assert!(!check(&mut a, 17, &seq));
    a.refresh_settings(snapshot, KeyRead::Scanned(Default::default()));
    assert!(a.needs_apply(Section::Keys));
    assert_eq!(a.p.maps[&65].value, 0);

    // Loading a different local macro must queue a new check even if a
    // previous profile's scan is still in flight with valid button reports.
    let mut other = a.library.profiles[0].clone();
    other.name = "Other".into();
    other.macro_names.insert(65, "Second".into());
    a.set_editor(other.clone());
    assert!(!a.desk.scanned);
    a.refresh_settings(a.snap.clone(), KeyRead::Scanned([(17, seq)].into()));
    assert!(!a.desk.scanned);
    assert!(a.needs_apply(Section::Keys));
    a.desk.scanned = true;
    a.set_editor(other);
    assert!(a.desk.scanned);
}

#[test]
fn first_mouse_import_restores_bindings_and_removal_preserves_live_settings() {
    let mut a = connected();
    let mut p = Profile {
        name: "Game".into(),
        ..Default::default()
    };
    p.maps.insert(64, Binding::default());
    a.library.selected.insert(Target::Dock, "Desk".into());
    let before = a.library.clone();
    a.library.selected.insert(Target::Mouse, p.name.clone());
    a.library.profiles.push(p);
    a.restore_imported_profiles(&before);
    assert!(a.matches_restored_mouse());
    assert!(a.p.maps.contains_key(&64));
    let group = Group::Dedicated(Target::Mouse);
    a.p.sleep = 600;
    assert!(!a.matches_restored_mouse());
    assert!(!a.removal_discards_edits(group, "Game"));
    a.p.maps.get_mut(&64).unwrap().mods = 1;
    a.restore_imported_profiles(&before);
    assert_eq!(a.p.maps[&64].mods, 1);
    assert!(a.removal_discards_edits(group, "Game"));
    assert!(group.remove(&mut a.library, "Game"));
    a.profile_removed(group, "Game", true);
    assert!(a.p.maps.is_empty() && a.p.macro_names.is_empty());
    assert_eq!(a.p.sleep, 600);
}

#[test]
fn picker_distinguishes_live_settings_staged_profiles_and_missing_selections() {
    let mut a = connected();
    assert_eq!(a.profile_label(Target::Mouse), "On mouse");
    assert_eq!(a.profile_label(Target::Dock), "On dock");
    for name in ["First", "Second"] {
        a.library.profiles.push(Profile {
            name: name.into(),
            ..Default::default()
        });
    }
    a.library.selected.insert(Target::Mouse, "First".into());
    a.library.selected.insert(Target::Dock, "First".into());
    assert_eq!(a.profile_label(Target::Mouse), "First");
    assert_eq!(a.profile_label(Target::Dock), "On dock");
    // Assign in Customize may explicitly stage another editor without saving it.
    a.set_editor(a.library.profiles[1].clone());
    assert_eq!(a.profile_label(Target::Mouse), "Second");
    a.show_device_settings();
    assert_eq!(a.profile_label(Target::Mouse), "First");
    a.library.profiles.remove(0);
    assert_eq!(a.profile_label(Target::Mouse), "On mouse");
    a.library.selected.remove(&Target::Mouse);
    a.load_local_profile(Target::Mouse, None, false);
    assert_eq!(a.profile_label(Target::Mouse), "On mouse");
}

#[test]
fn profile_cards_follow_inventory_and_local_data_without_phantom_defaults() {
    let ctx = Context::default();
    let mut a = App::workspace(&ctx);
    let labels = |a: &mut App| {
        crate::ui::offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 1600.))),
                ..Default::default()
            },
            |ui| a.profiles(ui),
        )
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let empty = labels(&mut a);
    assert!(empty.iter().any(|s| s == "Import Razer profiles"));
    assert!(!empty.iter().any(|s| s.contains("NAGA")
        || s.contains("DOCK")
        || s.ends_with(".json")
        || s == "Remove"));
    a.hardware.discovered(Ok(vec![0x46]));
    assert!(a.hardware.editor_route().is_none());
    let other = labels(&mut a);
    assert!(other.iter().any(|s| s == "MAMBA TE"));
    assert!(
        !other
            .iter()
            .any(|s| s.contains("NAGA") || s.contains("DOCK"))
    );
    a.hardware.discovered(Ok(vec![DOCK]));
    assert!(a.hardware.editor_route().is_none());
    assert!(!a.has_profile_target(Target::Mouse));
    assert!(a.has_profile_target(Target::Dock));
    a.hardware.paired_routes.insert(DOCK);
    assert_eq!(a.hardware.editor_route().map(|r| r.id), Some(DOCK));
    assert!(a.has_profile_target(Target::Mouse));
    a.hardware.discovered(Ok(vec![]));
    a.library.products.entry(0x46).or_default();
    a.library.products.entry(NAGA_V2).or_default();
    for name in ["Default", "Old"] {
        a.library.profiles.push(Profile {
            target: Target::V2,
            name: name.into(),
            ..Default::default()
        });
    }
    let stored = labels(&mut a);
    assert_eq!(stored.iter().filter(|s| *s == "Remove").count(), 3);
    assert_eq!(stored.iter().filter(|s| *s == "Load").count(), 2);
    assert!(a.library.remove_product_profile(NAGA_V2, "Default"));
    assert!(a.library.remove_product_profile(NAGA_V2, "Old"));
    let after = labels(&mut a);
    assert!(!after.iter().any(|s| s.contains("NAGA")));
    assert_eq!(after.iter().filter(|s| *s == "Remove").count(), 1);
}

#[test]
fn removing_loaded_profiles_resets_only_the_matching_editor_after_confirmation() {
    let mut a = connected();
    let mouse = Group::Dedicated(Target::Mouse);
    let dock = Group::Dedicated(Target::Dock);
    let mut p = a.p.clone();
    p.name = "Test".into();
    p.maps.insert(
        64,
        Binding {
            kind: ActionKind::MacroRepeat,
            value: 0,
            ..Default::default()
        },
    );
    p.macro_names.insert(64, "Example".into());
    let mut d = a.desk.dock.clone();
    d.name = "Test".into();
    d.lights.get_mut(&DOCK_ZONE).unwrap().level = 25;
    for draft in [p, d] {
        a.library.selected.insert(draft.target, draft.name.clone());
        a.library.profiles.push(draft.clone());
        a.set_editor(draft);
    }
    a.select_button(64);
    assert_eq!(a.local_macro.as_deref(), Some("Example"));
    assert!(!a.removal_discards_edits(mouse, "Test"));
    a.p.edit_rate(WIRED, false);
    assert!(!a.removal_discards_edits(mouse, "Test"));
    a.p.sleep = 600;
    assert!(a.removal_discards_edits(mouse, "Test"));
    assert!(!a.removal_discards_edits(dock, "Test"));
    assert_eq!(a.p.sleep, 600);
    a.switching.local.insert(WIRED, "Test".into());
    a.switching.local.insert(DOCK, "Test".into());
    assert!(mouse.remove(&mut a.library, "Test"));
    a.profile_removed(mouse, "Test", false);
    assert!(!a.switching.local.contains_key(&WIRED));
    assert_eq!(a.switching.local[&DOCK], "Test");
    assert_eq!(a.p, a.live_profile(Target::Mouse));
    assert_eq!(a.profile_label(Target::Mouse), "On mouse");
    assert!(a.local_macro.is_none());
    assert_eq!(a.profile_label(Target::Dock), "Test");
    a.desk.dock.lights.get_mut(&DOCK_ZONE).unwrap().level = 30;
    assert!(a.removal_discards_edits(dock, "Test"));
    assert!(dock.remove(&mut a.library, "Test"));
    a.profile_removed(dock, "Test", false);
    assert!(!a.switching.local.contains_key(&DOCK));
    assert_eq!(a.desk.dock, a.live_profile(Target::Dock));
    assert_eq!(a.profile_label(Target::Dock), "On dock");
}

#[test]
fn reusing_a_deleted_profile_name_does_not_reactivate_it_on_any_transport() {
    let mut app = connected();
    let receiver = 0x00a8;
    let group = Group::Catalog(NAGA_V2);
    let set = app.library.products.entry(NAGA_V2).or_default();
    set.copy_active("Work".into(), false);
    app.hardware.connected.push(receiver);
    for pid in [NAGA_V2, receiver, WIRED] {
        app.switching.local.insert(pid, "Work".into());
    }
    assert!(app.live_catalog_profile(receiver));
    assert!(group.remove(&mut app.library, "Work"));
    app.profile_removed(group, "Work", true);
    group
        .change(&mut app.library, names::Action::Rename, "Default", "Work")
        .unwrap();
    assert!(!app.live_catalog_profile(receiver));
    assert!(!app.switching.local.contains_key(&NAGA_V2));
    assert_eq!(app.switching.local[&WIRED], "Work");
}

#[test]
fn removing_remembered_profile_does_not_touch_live_edits() {
    let mut a = connected();
    let group = Group::Dedicated(Target::Mouse);
    let p = Profile::default();
    let name = p.name.clone();
    a.library.profiles.push(p);
    a.library.selected.insert(Target::Mouse, name.clone());
    a.p.sleep = 600;
    assert_eq!(a.profile_label(Target::Mouse), name);
    assert!(!a.removal_discards_edits(group, &name));
    assert!(group.remove(&mut a.library, &name));
    a.profile_removed(group, &name, false);
    assert_eq!(a.profile_label(Target::Mouse), "On mouse");
    assert_eq!(a.p.sleep, 600);
}

#[test]
fn removing_a_dock_profile_keeps_same_named_mouse_and_catalog_profiles() {
    let mut a = connected();
    for target in [Target::Dock, Target::Mouse] {
        a.library.profiles.push(Profile {
            target,
            name: "Desk".into(),
            ..Default::default()
        });
        a.library.selected.insert(target, "Desk".into());
    }
    a.library
        .products
        .entry(0x46)
        .or_default()
        .copy_active("Desk".into(), true);
    let dock = Group::Dedicated(Target::Dock);
    assert!(dock.remove(&mut a.library, "Desk"));
    assert!(!dock.remove(&mut a.library, "Desk"));
    assert!(!a.library.selected.contains_key(&Target::Dock));
    assert_eq!(a.selected_profile(Target::Mouse).unwrap().name, "Desk");
    assert_eq!(a.library.products[&0x46].selected, "Desk");
}

#[test]
fn preview_of_active_mouse_keeps_buttons_and_settings_local_until_activation() {
    let mut app = connected();
    let saved = Profile {
        name: "Desk".into(),
        ..Profile::default()
    };
    app.library.profiles.push(saved.clone());
    app.library.remember_slot(1, saved).unwrap();
    app.library.selected.insert(Target::Mouse, "Desk".into());
    app.show_device_settings();
    assert!(app.linked_mouse());
    app.load_local_profile(Target::Mouse, Some(0), true);
    assert!(app.mouse_preview());
    let before = app.p.clone();
    app.p.maps.insert(65, Binding::default());
    app.queue_button(65).unwrap();
    assert!(!app.writes.in_progress());
    assert_eq!(app.p.name, before.name);
    app.slot_changed(app.snap.clone());
    assert!(!app.mouse_preview());
    assert!(app.linked_mouse());
}

fn dirty_mouse_button(a: &mut App) {
    a.page = Screen::Customize;
    a.edit_mouse_button(65);
    a.desk
        .changes
        .begin(Id::new(("mouse-assignment", 65u16)), &a.action, None);
    a.action = Binding {
        kind: ActionKind::Shortcut,
        value: 23,
        ..Default::default()
    };
    a.desk.changes.note(&a.action, None, false, true);
    assert!(a.assignment_pending());
}

#[test]
fn firmware_change_preserves_unsaved_button_and_pins_save_to_original_profile() {
    use assignment::MouseTarget;
    let mut a = connected();
    for (slot, name) in [(1, "Desk"), (2, "Game")] {
        let profile = Profile {
            name: name.into(),
            ..Default::default()
        };
        a.library.profiles.push(profile.clone());
        a.library.remember_slot(slot, profile).unwrap();
    }
    a.library.selected.insert(Target::Mouse, "Game".into());
    a.show_device_settings();
    let first = a.snap.clone();
    assert_eq!(a.assignment_profile(), Some("Desk"));
    dirty_mouse_button(&mut a);
    let second = Snapshot {
        slot: 2,
        named_slot: Some(Slot::named(2, "Game")),
        ..Default::default()
    };
    a.slot_changed(second.clone());
    assert_eq!(a.profile_label(Target::Mouse), "Game");
    assert_eq!(a.button_target(65), MouseTarget::Local("Desk"));
    assert!(a.desk.assignment && a.assignment_pending());
    assert_eq!(a.action.value, 23);
    let (_, lib) = a.edited_assignment(65, Some(a.action.clone())).unwrap();
    let lib = lib.unwrap();
    assert_eq!(lib.profiles[0].maps[&65], a.action);
    assert_eq!(lib.profiles[1], a.library.profiles[1]);
    assert_eq!(lib.selected, a.library.selected);
    assert!(a.edited_assignment(66, None).is_err());
    a.slot_changed(first);
    assert_eq!(a.button_target(65), MouseTarget::Current);
    a.slot_changed(second);
    a.library.profiles[0].maps.insert(65, Binding::default());
    assert_eq!(a.button_target(65), MouseTarget::Stale);
    assert!(a.edited_assignment(65, Some(a.action.clone())).is_err());
}

#[test]
fn late_connection_never_retargets_an_unnamed_edit() {
    use assignment::MouseTarget;
    let mut a = connected();
    dirty_mouse_button(&mut a);
    let first = a.snap.clone();
    let second = Snapshot {
        slot: 2,
        named_slot: Some(Slot::named(2, "Other")),
        ..Default::default()
    };
    a.connect_editor(a.pid, second, Ok(a.library.clone()));
    assert!(a.desk.assignment);
    assert_eq!(a.action.value, 23);
    assert_eq!(a.button_target(65), MouseTarget::Stale);
    assert!(a.edited_assignment(65, Some(a.action.clone())).is_err());
    a.slot_changed(first);
    assert_eq!(a.button_target(65), MouseTarget::Current);
    a.close_binding();
    assert!(!a.pinned_drawer());
}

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
fn same_slot_game_returns_the_active_local_profile_only_with_unchanged_approval()
-> anyhow::Result<()> {
    same_slot_scenarios(&[
        "return", "newer", "manual", "revoked", "replug", "slot", "nested",
    ])
}

#[test]
fn same_slot_return_rechecks_stage_options_even_when_dpi_is_unchanged() -> anyhow::Result<()> {
    same_slot_scenarios(&["table", "metadata"])
}

#[test]
fn editor_selection_survives_game_exit_and_late_switch_replies() -> anyhow::Result<()> {
    same_slot_scenarios(&["editor", "queued", "entry_pending", "return_pending"])
}

#[test]
fn dispatched_return_rechecks_saved_stage_options_and_approval() -> anyhow::Result<()> {
    same_slot_scenarios(&["pending_metadata", "pending_revoke", "pending_other"])
}

#[test]
fn a_game_reply_with_an_erased_original_discards_the_overlay() -> anyhow::Result<()> {
    same_slot_scenarios(&["erased"])
}

#[test]
fn an_ambiguous_route_during_a_named_game_preserves_the_suspended_overlay() -> anyhow::Result<()> {
    same_slot_scenarios(&["ambiguous", "exit_ambiguous"])
}

#[test]
fn a_failed_scan_during_a_named_game_preserves_the_suspended_overlay() -> anyhow::Result<()> {
    same_slot_scenarios(&["failed_scan"])
}

fn same_slot_scenarios(cases: &[&str]) -> anyhow::Result<()> {
    use crate::catalog::{PRODUCTS, Value};
    use crate::worker::script::same_slot_overlay;
    for &case in cases {
        let dir = tempfile::tempdir()?;
        with_library_root(dir.path(), || -> anyhow::Result<()> {
            let (mut app, script) = App::scripted(&Context::default());
            app.test_desktop(&dir);
            let pid = 0xa7;
            let unit = connect(&mut app, pid).unit;
            let p = &PRODUCTS[&pid];
            let model = p.model;
            let mut library = app.library.clone();
            let set = library.products.entry(model).or_default();
            set.onboard.insert(1, "Default".into());
            set.entries.insert("Desktop".into(), Default::default());
            set.entries.insert("Other".into(), Default::default());
            set.selected = "Desktop".into();
            set.settings
                .entry("Desktop".into())
                .or_default()
                .entry(pid)
                .or_default()
                .insert("DPI".into(), Value::Dpi(1200, 1200));
            if matches!(case, "metadata" | "table" | "pending_metadata") {
                set.settings
                    .get_mut("Desktop")
                    .unwrap()
                    .get_mut(&pid)
                    .unwrap()
                    .insert(
                        "DPI stages".into(),
                        Value::Stages {
                            active: 1,
                            count: 2,
                            dpi: [[1200, 1200], [2400, 2400], [0; 2], [0; 2], [0; 2]],
                        },
                    );
                set.stage_options
                    .entry("Desktop".into())
                    .or_default()
                    .insert(
                        pid,
                        crate::product::StageOptions {
                            split: vec![false, false],
                            ..Default::default()
                        },
                    );
            }
            app.commit_library(library)?;
            let verify_editor = |app: &App| -> anyhow::Result<()> {
                assert_eq!(app.library.products[&model].selected, "Other");
                assert_eq!(
                    Library::load(route(app.pid).model)?.products[&model].selected,
                    "Other"
                );
                assert!(app.games.pending_overlay(model).is_none());
                assert_eq!(app.active_catalog_slot(pid), Some(1));
                assert!(!app.live_catalog_profile(pid));
                Ok(())
            };
            app.catalog_slot(pid, 1, Some(key(1)));
            let plan = app.manual_plan(p, "Desktop")?.unwrap();
            assert!(
                app.game_overlay(pid).is_none(),
                "a preview cannot authorize a return"
            );
            app.live_buttons_applied(plan);
            assert!(app.game_overlay(pid).is_some());
            let game = Game {
                devices: [(model, key(1))].into(),
                ..Game::new_link()
            };
            assert!(app.save_game_links([("game.exe".into(), game)].into()));
            app.games.active.push("game.exe".into());
            let launch = app.next_game_slots().remove(0);
            app.begin_switch(launch);
            let Some((id, Job::Switch(ticket), arrival)) = script.next_request() else {
                panic!("game entry")
            };
            assert_eq!(arrival, Some(unit));
            assert!(ticket.overlay.is_some());
            assert_eq!(ticket.from.as_ref(), Some(&key(1)));
            let mut result = same_slot_overlay(unit, ticket)?;
            assert_eq!(result.previous, result.selected);
            if case == "erased" {
                let overlay = result.overlay.clone().unwrap();
                assert!(app.current_overlay(&overlay, pid));
                result.previous = Slot {
                    identity: Some([0; 16]),
                    ..key(2)
                };
                script.deliver(Some(id), Reply::Switched(Ok(result)));
                app.replies();
                app.games.active.clear();
                assert!(app.next_game_slots().is_empty());
                assert!(app.games.pending_overlay(model).is_none());
                assert!(!app.current_overlay(&overlay, pid));
                assert!(script.next_request().is_none());
                return Ok(());
            }
            if case == "nested" {
                let mut copy = State::default();
                let mut action = app.catalog_slot_selection(p, 1).unwrap();
                action.origin = Origin::Game("first".into());
                copy.confirmed(&action, &result);
                let mut second = unsynapsed_engine::simulation::mock_with_inventory();
                second.pid = pid;
                let mut inv = crate::catalog::onboard::inspect(&mut second)?;
                inv.slots.insert(2, "Second".into());
                let next = inv.key(2)?;
                action.origin = Origin::Game("second".into());
                action.slot = next.clone();
                copy.confirmed(
                    &action,
                    &Switched {
                        overlay: None,
                        previous: key(1),
                        selected: next.clone(),
                        active: crate::worker::profiles::Active::Catalog(inv),
                        warning: None,
                    },
                );
                let exit = copy
                    .transitions(BTreeMap::new(), &app.game_choices())
                    .remove(0);
                assert_eq!(exit.from, Some(next));
                assert_eq!(exit.slot, key(1));
                assert!(copy.pending_overlay(model).is_some());
            }
            if case == "entry_pending" {
                app.preview_catalog_profile(p, "Other");
            }
            script.deliver(Some(id), Reply::Switched(Ok(result)));
            app.replies();
            if case == "entry_pending" {
                verify_editor(&app)?;
                app.games.active.clear();
                assert!(app.next_game_slots().is_empty() && script.next_request().is_none());
                return Ok(());
            }
            assert!(!app.live_catalog_profile(pid));
            assert_eq!(app.library.products[&model].selected, "Default");
            assert!(script.next_request().is_none());
            let change_metadata = |app: &mut App| -> anyhow::Result<()> {
                let mut edited = app.library.clone();
                edited
                    .products
                    .get_mut(&model)
                    .unwrap()
                    .stage_options
                    .get_mut("Desktop")
                    .unwrap()
                    .get_mut(&pid)
                    .unwrap()
                    .split[1] = true;
                app.commit_library(edited)
            };
            match case {
                "metadata" => change_metadata(&mut app)?,
                "failed_scan" => {
                    app.hardware.refresh(Err("Scan failed".into()), false);
                    assert!(app.next_game_slots().is_empty());
                    let scan = crate::worker::Inventory {
                        arrivals: [(pid, unit)].into(),
                        usb: vec![pid],
                        ..Default::default()
                    };
                    app.hardware.refresh(Ok(scan), false);
                    assert!(app.next_game_slots().is_empty(), "repeated the game switch");
                }
                "ambiguous" | "exit_ambiguous" => {
                    let receiver = 0x00a8;
                    app.hardware.connected.push(receiver);
                    app.hardware
                        .arrivals
                        .insert(receiver, Unit::new(receiver, b"radio", 2));
                    assert!(app.next_game_slots().is_empty());
                    if case == "ambiguous" {
                        app.hardware.connected.pop();
                        app.hardware.arrivals.remove(&receiver);
                        assert!(app.next_game_slots().is_empty(), "repeated the game switch");
                    }
                }
                "editor" => app.preview_catalog_profile(p, "Other"),
                "manual" => app.games.manual(model),
                "newer" => {
                    app.library
                        .products
                        .get_mut(&model)
                        .unwrap()
                        .settings
                        .get_mut("Desktop")
                        .unwrap()
                        .get_mut(&pid)
                        .unwrap()
                        .insert("DPI".into(), Value::Dpi(1600, 1600));
                }
                "revoked" => app.clear_resume(pid),
                "replug" => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"game-slots", 12));
                }
                "slot" => {
                    app.switching.identities.insert(pid, key(2));
                }
                _ => {}
            }
            app.games.active.clear();
            let mut actions = app.next_game_slots();
            if case == "editor" {
                verify_editor(&app)?;
                assert!(actions.is_empty() && script.next_request().is_none());
                return Ok(());
            }
            if case == "manual" {
                assert!(actions.is_empty());
                return Ok(());
            }
            assert_eq!(actions.len(), 1);
            let back = actions.remove(0);
            assert_eq!(back.origin, Origin::Restore);
            assert_eq!(back.from.as_ref(), Some(&back.slot));
            if case == "queued" {
                app.request_switch(back);
                assert!(app.switching_busy());
                app.preview_catalog_profile(p, "Other");
                verify_editor(&app)?;
                assert!(!app.switching_busy() && script.next_request().is_none());
                return Ok(());
            }
            app.begin_switch(back);
            if !matches!(
                case,
                "return"
                    | "ambiguous"
                    | "exit_ambiguous"
                    | "failed_scan"
                    | "nested"
                    | "table"
                    | "return_pending"
                    | "pending_metadata"
                    | "pending_revoke"
                    | "pending_other"
            ) {
                assert!(
                    script.next_request().is_none(),
                    "{case} should cancel the return"
                );
                assert!(app.games.pending_overlay(model).is_none());
                return Ok(());
            }
            let Some((id, Job::Switch(ticket), arrival)) = script.next_request() else {
                panic!("expected return")
            };
            assert_eq!(arrival, Some(unit));
            match case {
                "pending_metadata" => change_metadata(&mut app)?,
                "pending_revoke" => app.clear_resume(pid),
                "pending_other" => {
                    let mut edited = app.library.clone();
                    edited
                        .products
                        .get_mut(&model)
                        .unwrap()
                        .settings
                        .entry("Other".into())
                        .or_default()
                        .entry(pid)
                        .or_default()
                        .insert("DPI".into(), Value::Dpi(1500, 1500));
                    app.commit_library(edited)?;
                }
                _ => {}
            }
            if matches!(case, "pending_metadata" | "pending_revoke") {
                let error = crate::worker::script::cancelled_same_slot_overlay(unit, ticket)
                    .err()
                    .expect("stale approvals must cancel before opening live settings");
                assert_eq!(error.to_string(), "The active local profile changed");
                script.deliver(Some(id), Reply::Switched(Err(error.to_string())));
                app.replies();
                assert!(app.games.pending_overlay(model).is_none());
                assert!(!app.live_catalog_profile(pid));
                assert_eq!(app.library.products[&model].selected, "Default");
                assert!(app.next_game_slots().is_empty() && script.next_request().is_none());
                return Ok(());
            }
            let result = same_slot_overlay(unit, ticket)?;
            assert!(result.overlay.as_ref().is_some_and(|o| o.restored()));
            if case == "return_pending" {
                app.preview_catalog_profile(p, "Other");
            }
            script.deliver(Some(id), Reply::Switched(Ok(result)));
            app.replies();
            if case == "return_pending" {
                verify_editor(&app)?;
                assert!(app.next_game_slots().is_empty() && script.next_request().is_none());
                return Ok(());
            }
            assert_eq!(app.library.products[&model].selected, "Desktop");
            assert_eq!(app.live_button_owner(pid), Some("Desktop"));
            assert!(app.live_catalog_profile(pid));
            assert!(app.next_game_slots().is_empty() && script.next_request().is_none());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn fresh_library_can_link_a_device_bank_across_restarts_and_restore_after_alt_tab() {
    for pid in [WIRED, DONGLE, DOCK, 0x00a7, 0x028d, 0x0290] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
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
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            assert_eq!(app.game_links().get(id), Some(&link));
            assert!(app.next_game_slots().is_empty());
            let reader = connect(&mut app, pid);
            assert_eq!(reader.model, model);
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
            assert!(app.game_owns_profile(pid));
            assert!(app.queued_game_slot_current(&launch));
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
            assert!(change.rule.is_none() && change.temporary && !change.resume_only);
            app.games.confirmed(
                &launch,
                &Switched {
                    overlay: None,
                    previous: key(1),
                    selected: key(3),
                    active: crate::worker::profiles::Active::Mouse(Box::default()),
                    warning: None,
                },
            );
            if pid == 0x00a7 {
                let receiver = 0x00a8;
                app.switching.observe(pid, 3, Some(key(3)));
                app.hardware.connected.push(receiver);
                app.hardware
                    .arrivals
                    .insert(receiver, Unit::new(receiver, b"radio", 1));
                assert!(app.slot_readers().is_empty());
                assert!(!app.queued_game_slot_current(&launch));
                assert!(app.next_game_slots().is_empty());
                assert!(app.game_owns_profile(pid));
                assert!(!app.game_owns_profile(receiver));
            }
            app.games.active.clear();
            let actions = app.next_game_slots();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].pid, pid);
            assert_eq!(actions[0].origin, Origin::Restore);
            assert_eq!(actions[0].from, Some(key(3)));
            assert_eq!(actions[0].slot, key(1));
            assert!(app.next_game_slots().is_empty());
            assert_eq!(app.library, library);
        });
    }
}

#[test]
fn an_erased_previous_bank_never_becomes_an_unnamed_game_return() {
    for pid in [WIRED, DONGLE, DOCK, 0x00a7, 0x028d, 0x0290, 0x0a4c] {
        let mut app = App::workspace(&Context::default());
        let reader = connect(&mut app, pid);
        let mut launch = reader.choice(&key(3));
        launch.origin = Origin::Game("game".into());
        for identity in [Some([0; 16]), Some([u8::MAX; 16]), None, key(2).identity] {
            let previous = Slot { identity, ..key(2) };
            app.games.confirmed(
                &launch,
                &Switched {
                    overlay: None,
                    previous: previous.clone(),
                    selected: key(3),
                    active: crate::worker::profiles::Active::Mouse(Box::default()),
                    warning: None,
                },
            );
            let actions = app.next_game_slots();
            if previous.identifies_bank() || pid == 0x0a4c && identity.is_none() {
                assert_eq!(actions.len(), 1);
                assert_eq!(actions[0].slot, previous);
                assert!(actions[0].name.is_empty());
            } else {
                assert!(actions.is_empty(), "{pid:04x} {identity:?}: {actions:?}");
            }
            assert!(app.next_game_slots().is_empty());
        }
    }
}

#[test]
fn a_known_erased_active_bank_blocks_a_game_switch_and_a_stale_return() {
    for pid in [WIRED, DOCK, 0x00a7, 0x028d, 0x0290] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let (mut app, script) = App::scripted(&Context::default());
            app.test_desktop(&dir);
            let reader = connect(&mut app, pid);
            let model = reader.model;
            let game = Game {
                devices: [(model, key(3))].into(),
                direct_slots: [model].into(),
                ..Game::new_link()
            };
            assert!(app.save_game_links([("game.exe".into(), game)].into()));
            app.games.active.push("game.exe".into());
            let launch = app.next_game_slots().remove(0);
            assert!(app.queued_game_slot_current(&launch));
            let erased = Slot {
                identity: Some([u8::MAX; 16]),
                ..key(2)
            };
            if model == WIRED {
                app.snap.slot = 2;
                app.snap.named_slot = Some(erased.clone());
            } else {
                app.switching.observe(pid, 2, Some(erased.clone()));
            }
            assert!(!app.queued_game_slot_current(&launch), "{pid:04x}");
            assert!(!app.game_owns_profile(pid));
            assert!(app.next_game_slots().is_empty());
            app.games.active.clear();
            // Even a return that reached the queue before cancellation
            // must check its target when no local name is available.
            if model == WIRED {
                app.snap.slot = 3;
                app.snap.named_slot = Some(key(3));
            } else {
                app.switching.observe(pid, 3, Some(key(3)));
            }
            let mut back = Selection {
                origin: Origin::Restore,
                from: Some(key(3)),
                slot: erased,
                ..launch
            };
            app.begin_switch(back.clone());
            assert!(
                script.next_request().is_none(),
                "stale restore on {pid:04x}"
            );
            assert!(!app.switching_busy());
            back.slot = key(2);
            app.begin_switch(back);
            let Some((_, Job::Switch(ticket), _)) = script.next_request() else {
                panic!("no valid restore on {pid:04x}");
            };
            assert_eq!(ticket.target, key(2));
            assert!(ticket.temporary);
        });
    }
}

#[test]
fn a_legacy_named_game_stays_active_after_the_device_reports_its_full_key() -> anyhow::Result<()> {
    named_game_session(true)
}

#[test]
fn an_ambiguous_route_during_a_named_game_preserves_the_original_return() -> anyhow::Result<()> {
    named_game_session(false)
}

fn named_game_session(legacy: bool) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    with_library_root(dir.path(), || -> anyhow::Result<()> {
        let (mut app, script) = App::scripted(&Context::default());
        app.test_desktop(&dir);
        let cable = 0x00a7;
        let receiver = 0x00a8;
        let reader = connect(&mut app, cable);
        let model = reader.model;
        let inv = onboard::Inventory::named_sample(cable)?;
        let first = inv.key(1)?;
        let selected = inv.key(2)?;
        assert!(selected.stable_identity().is_some());
        let mut library = app.library.clone();
        let set = library.products.entry(model).or_default();
        set.entries.entry(selected.label.clone()).or_default();
        set.onboard.insert(2, selected.label.clone());
        let saved = if legacy {
            Slot::named(2, &selected.label)
        } else {
            set.stored_slots.insert(2, selected.clone());
            selected.clone()
        };
        app.commit_library(library)?;
        app.catalog_slot(cable, 1, Some(first.clone()));
        let game = Game {
            devices: [(model, saved.clone())].into(),
            ..Game::new_link()
        };
        assert!(app.save_game_links([("game.exe".into(), game)].into()));
        app.games.active.push("game.exe".into());
        let launch = app.next_game_slots().remove(0);
        app.begin_switch(launch);
        let Some((id, Job::Switch(ticket), Some(unit))) = script.next_request() else {
            panic!("Expected game switch")
        };
        assert_eq!(unit, reader.unit);
        assert_eq!(ticket.target, saved);
        assert_eq!(ticket.from.as_ref(), Some(&first));
        let confirm = |id, previous: &Slot, target: &Slot| {
            let mut active = inv.clone();
            active.active = target.id;
            script.deliver(
                Some(id),
                Reply::Switched(Ok(Switched {
                    previous: previous.clone(),
                    selected: target.clone(),
                    active: crate::worker::profiles::Active::Catalog(active),
                    overlay: None,
                    warning: None,
                })),
            );
        };
        confirm(id, &first, &selected);
        app.replies();
        assert_eq!(app.switching.identities[&cable], selected);
        assert!(
            app.next_game_slots().is_empty(),
            "restored before game exit"
        );
        assert!(app.game_owns_profile(cable));
        if !legacy {
            app.hardware
                .arrivals
                .insert(receiver, Unit::new(receiver, b"radio", 1));
            for pair in [[cable, receiver], [receiver, cable]] {
                app.hardware.connected = pair.into();
                assert!(app.next_game_slots().is_empty());
                assert!(app.game_owns_profile(cable));
                assert!(!app.game_owns_profile(receiver));
            }
            app.hardware.connected = vec![cable];
            assert!(app.next_game_slots().is_empty(), "repeated the game switch");
        }
        app.games.active.clear();
        let mut actions = app.next_game_slots();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].origin, Origin::Restore);
        assert_eq!(actions[0].from.as_ref(), Some(&selected));
        assert_eq!(actions[0].slot, first);
        assert_eq!(actions[0].pid, cable);
        app.begin_switch(actions.remove(0));
        let Some((id, Job::Switch(ticket), Some(unit))) = script.next_request() else {
            panic!("Expected the confirmed return")
        };
        assert_eq!(unit, reader.unit);
        assert_eq!(ticket.from.as_ref(), Some(&selected));
        assert_eq!(ticket.target, first);
        confirm(id, &selected, &first);
        app.replies();
        assert!(app.next_game_slots().is_empty());
        if legacy {
            // A deliberate selection still records the actual USB identity.
            let choice = app.catalog_slot_selection(&PRODUCTS[&cable], 2).unwrap();
            assert_eq!(choice.slot, saved);
            app.begin_switch(choice);
            let Some((id, Job::Switch(ticket), _)) = script.next_request() else {
                panic!("Expected manual selection")
            };
            assert!(!ticket.temporary);
            confirm(id, &first, &selected);
            app.replies();
            assert_eq!(app.library.products[&model].stored_slots[&2], selected);
        }
        assert!(script.next_request().is_none());
        Ok(())
    })
}

#[test]
fn a_named_game_slot_requires_one_matching_connection_in_either_inventory_order() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let (mut app, script) = App::scripted(&Context::default());
        app.test_desktop(&dir);
        let cable = 0x00a7;
        let receiver = 0x00a8;
        let model = PRODUCTS[&cable].model;
        let saved = app.library.products.entry(model).or_default();
        saved.onboard.insert(2, "Default".into());
        saved.stored_slots.insert(2, key(2));
        let game = Game {
            devices: [(model, key(2))].into(),
            ..Game::new_link()
        };
        assert!(app.save_game_links([("game.exe".into(), game)].into()));
        app.games.active.push("game.exe".into());
        connect(&mut app, cable);
        let queued = app.next_game_slots().remove(0);
        assert_eq!(queued.pid, cable);
        assert!(app.queued_game_slot_current(&queued));
        app.hardware
            .arrivals
            .insert(receiver, Unit::new(receiver, b"radio", 3));
        for pair in [[cable, receiver], [receiver, cable]] {
            app.hardware.connected = pair.into();
            assert!(app.slot_readers().is_empty());
            assert!(app.game_choices().is_empty());
            assert!(!app.queued_game_slot_current(&queued));
            assert!(!app.game_owns_profile(cable) && !app.game_owns_profile(receiver));
            assert!(app.next_game_slots().is_empty());
        }
        let bluetooth = 0x00a9;
        app.hardware.connected.push(bluetooth);
        app.hardware
            .arrivals
            .insert(bluetooth, Unit::paired(bluetooth, b"paired"));
        let choices = app.game_choices();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].pid, bluetooth);
        assert_eq!(choices[0].slot, Slot::named(2, "Profile 2"));
        assert!(app.next_game_slots().is_empty());
        app.hardware.connected = vec![receiver];
        assert_eq!(app.next_game_slots().remove(0).pid, receiver);
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_physical_slot_change_cancels_only_that_devices_queued_game_switch() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let ctx = Context::default();
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        let mouse = 0x00a7;
        let keyboard = 0x028d;
        let mut game = Game::new_link();
        for pid in [mouse, keyboard] {
            let model = PRODUCTS[&pid].model;
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"game-slots", 11));
            app.switching.observe(pid, 1, Some(key(1)));
            game.devices.insert(model, key(3));
            game.direct_slots.insert(model);
        }
        assert!(app.save_game_links([("game.exe".into(), game)].into()));
        app.games.active.push("game.exe".into());
        let actions = app.next_game_slots();
        assert_eq!(actions.len(), 2);
        for s in actions {
            app.request_switch(s);
        }
        script.deliver(None, Reply::CatalogSlot(mouse, 2, Some(key(2))));
        script.deliver(None, Reply::CatalogSlot(keyboard, 1, Some(key(1))));
        app.replies();
        app.poll_switches(&ctx);
        let Some((_, Job::Switch(ticket), _)) = script.next_request() else {
            panic!("Expected the keyboard to switch");
        };
        assert_eq!((ticket.pid, ticket.target), (keyboard, key(3)));
        // A physical switch can race dispatch too. The worker must
        // compare the starting bank before issuing the slot change.
        assert_eq!(ticket.from, Some(key(1)));
        assert!(!app.game_owns_profile(mouse));
        assert!(app.game_owns_profile(keyboard));
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_physical_cycle_back_to_the_game_slot_cancels_its_automatic_return() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let (mut app, script) = App::scripted(&Context::default());
        app.test_desktop(&dir);
        let pid = 0x028d;
        let model = connect(&mut app, pid).model;
        let game = Game {
            devices: [(model, key(3))].into(),
            direct_slots: [model].into(),
            ..Game::new_link()
        };
        assert!(app.save_game_links([("game.exe".into(), game)].into()));
        app.games.active.push("game.exe".into());
        let launch = app.next_game_slots().remove(0);
        app.games.confirmed(
            &launch,
            &Switched {
                overlay: None,
                previous: key(1),
                selected: key(3),
                active: crate::worker::profiles::Active::Mouse(Box::default()),
                warning: None,
            },
        );
        app.switching.observe(pid, 3, Some(key(3)));
        for slot in [2, 3] {
            script.deliver(None, Reply::CatalogSlot(pid, slot, Some(key(slot))));
        }
        app.replies();
        assert!(app.next_game_slots().is_empty());
        app.games.active.clear();
        assert!(
            app.next_game_slots().is_empty(),
            "manual choice still armed a return"
        );
        assert!(script.next_request().is_none());
        app.games.active.push("game.exe".into());
        assert_eq!(app.next_game_slots().len(), 1);
    });
}

#[test]
fn an_unidentified_bank_during_a_game_cancels_the_return_without_a_retry() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        let pid = 0x028d;
        let model = connect(&mut app, pid).model;
        let game = Game {
            devices: [(model, key(3))].into(),
            direct_slots: [model].into(),
            ..Game::new_link()
        };
        assert!(app.save_game_links([("game.exe".into(), game)].into()));
        app.games.active.push("game.exe".into());
        let launch = app.next_game_slots().remove(0);
        app.games.confirmed(
            &launch,
            &Switched {
                overlay: None,
                previous: key(1),
                selected: key(3),
                active: crate::worker::profiles::Active::Mouse(Box::default()),
                warning: None,
            },
        );
        app.switching.observe(pid, 3, Some(key(3)));
        assert!(app.next_game_slots().is_empty());
        app.switching.observe(
            pid,
            2,
            Some(Slot {
                identity: Some([0; 16]),
                ..key(2)
            }),
        );
        let stale = app.next_game_slots();
        app.switching.observe(pid, 2, Some(key(2)));
        let retried = app.next_game_slots();
        assert!(
            stale.is_empty() && retried.is_empty(),
            "{stale:?} {retried:?}"
        );
        app.games.active.clear();
        assert!(app.next_game_slots().is_empty());
        app.games.active.push("game.exe".into());
        assert_eq!(app.next_game_slots().len(), 1);
    });
}

#[test]
fn named_game_choices_exclude_erased_usb_ids_even_after_a_matching_read() {
    for pid in [WIRED, DONGLE, DOCK, 0x00a7, 0x0290] {
        let model = if pid == DOCK {
            WIRED
        } else {
            PRODUCTS[&pid].model
        };
        let reader = Reader {
            model,
            pid,
            unit: Unit::new(pid, b"game-slots", 1),
        };
        for identity in [[0; 16], [u8::MAX; 16]] {
            let erased = Slot {
                identity: Some(identity),
                ..key(2)
            };
            let mut saved = reader.choice(&erased);
            saved.name = "Desk".into();
            let game = Game {
                devices: [(model, erased.clone())].into(),
                ..Game::new_link()
            };
            let choices = named_choices(vec![saved], None);
            let local = choices.iter().collect::<Vec<_>>();
            for listed in [Some(std::slice::from_ref(&erased)), None] {
                assert!(options(&game, model, &local, Some(reader), listed).is_empty());
            }
            assert!(choices.is_empty());
        }
    }
}

#[test]
fn named_game_choices_keep_defaults_legacy_labels_controller_presets_and_bluetooth_numbers() {
    let saved = |pid, slot| Selection {
        model: PRODUCTS[&pid].model,
        pid,
        name: "Desk".into(),
        slot,
        from: None,
        origin: Origin::Manual,
    };
    let choices = vec![
        saved(WIRED, key(1)),
        saved(WIRED, key(2)),
        saved(DONGLE, Slot::named(2, "Legacy")),
        saved(0x0a4c, Slot::named(2, "Preset")),
        saved(0x00a9, Slot::named(2, "Profile 2")),
    ];
    assert_eq!(named_choices(choices.clone(), None), choices);
    let mut library = Library::default();
    let mut erased = key(2);
    erased.identity = Some([0; 16]);
    library.onboard.insert(2, "Desk".into());
    library.stored_slots.insert(2, erased.clone());
    let paired = named_choices(Vec::new(), Some(&library));
    assert_eq!(paired[0].slot, erased);
    assert_eq!(paired[0].device_slot(), Slot::named(2, "Profile 2"));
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
        assert!(!app.game_owns_profile(DONGLE));
        let mut slot = reader.choice(&key(2));
        slot.origin = Origin::Game("test.exe".into());
        assert!(!app.direct_game_slot(&slot));
    });
}

#[test]
fn replacing_a_named_slot_releases_ownership_and_preserves_the_link_for_repair() {
    for pid in [WIRED, DONGLE, DOCK, 0x00a7, 0x0290] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let (mut app, script) = App::scripted(&Context::default());
            app.test_desktop(&dir);
            let model = connect(&mut app, pid).model;
            let old = key(2);
            let new = Slot {
                identity: Some([47; 16]),
                ..old.clone()
            };
            if model == WIRED {
                app.library.profiles.push(Profile {
                    name: "Desk".into(),
                    ..Default::default()
                });
                app.library.onboard.insert(2, "Desk".into());
                app.library.stored_slots.insert(2, old.clone());
            } else {
                let set = app.library.products.entry(model).or_default();
                set.entries.insert("Desk".into(), Default::default());
                set.onboard.insert(2, "Desk".into());
                set.stored_slots.insert(2, old.clone());
            }
            let game = Game {
                devices: [(model, old.clone())].into(),
                ..Game::new_link()
            };
            assert!(app.save_game_links([("play.exe".into(), game.clone())].into()));
            app.games.active = vec!["play.exe".into()];
            assert!(profile_linked(&game, &app.library, model, "Desk"));
            assert!(app.game_owns_profile(pid));
            let selection = app.next_game_slots().remove(0);
            assert_eq!(selection.slot, old);
            assert!(app.queued_game_slot_current(&selection));
            app.games.manual(model);
            assert!(!app.game_owns_profile(pid));
            assert!(!app.queued_game_slot_current(&selection));
            app.games.active.clear();
            assert!(app.next_game_slots().is_empty());
            app.games.active.push("play.exe".into());
            assert!(app.game_owns_profile(pid));
            if model == WIRED {
                app.library.stored_slots.insert(2, new.clone());
            } else {
                app.library
                    .products
                    .get_mut(&model)
                    .unwrap()
                    .stored_slots
                    .insert(2, new.clone());
            }
            assert!(!profile_linked(&game, &app.library, model, "Desk"));
            assert!(!app.game_owns_profile(pid));
            assert!(!app.queued_game_slot_current(&selection));
            assert!(app.next_game_slots().is_empty());
            assert_eq!(app.game_links()["play.exe"].devices[&model], old);
            if model == WIRED {
                app.snap.slot = 2;
                app.snap.named_slot = Some(new);
                app.remember_physical(pid);
                assert_eq!(app.active_profiles().len(), 1);
            }
            assert!(script.next_request().is_none());
        });
    }
}

#[test]
fn a_direct_link_ignores_the_library_but_releases_a_known_hardware_replacement() {
    let dir = tempfile::tempdir().unwrap();
    with_library_root(dir.path(), || {
        let mut app = App::workspace(&Context::default());
        app.test_desktop(&dir);
        connect(&mut app, WIRED);
        let game = Game {
            devices: [(WIRED, key(2))].into(),
            direct_slots: [WIRED].into(),
            ..Game::new_link()
        };
        assert!(app.save_game_links([("play.exe".into(), game)].into()));
        app.games.active = vec!["play.exe".into()];
        let selection = app.next_game_slots().remove(0);
        assert!(app.game_owns_profile(WIRED));
        app.snap.slot = 2;
        app.snap.named_slot = Some(Slot {
            identity: Some([99; 16]),
            ..key(2)
        });
        assert!(!app.game_owns_profile(WIRED));
        assert!(!app.direct_game_slot(&selection));
        assert!(!app.queued_game_slot_current(&selection));
        assert!(app.next_game_slots().is_empty());
    });
}

#[test]
fn local_input_blocks_a_legacy_slot_on_the_same_device_even_through_an_alias() {
    use crate::games::LocalKeys;
    let app = App::workspace(&Context::default());
    for (pid, model) in [
        (WIRED, WIRED),
        (switching::NAGA_BLE, WIRED),
        (0x00a7, 0x00a7),
    ] {
        let mut rule = Game {
            devices: [(model, key(2))].into(),
            mouse: Some(LocalKeys {
                model: pid,
                profile: "Local".into(),
            }),
            program: Some(std::env::temp_dir().join("game.exe")),
            ..Game::new_link()
        };
        assert!(rule.valid("game.exe"));
        assert!(rule.uses_local_device(model));
        let reader = Reader {
            model,
            pid: model,
            unit: Unit::new(model, b"key", 1),
        };
        let readers = [(model, reader)].into();
        rule.direct_slots.insert(model);
        assert!(!rule.valid("game.exe"));
        assert!(app.game_slot(&rule, model, &[], &readers).is_none());
        rule.mouse.as_mut().unwrap().model = if model == WIRED { 0x00a7 } else { WIRED };
        assert!(rule.valid("game.exe"));
        assert!(app.game_slot(&rule, model, &[], &readers).is_some());
    }
}

#[test]
fn a_catalog_bluetooth_pick_stays_number_only_without_degrading_a_usb_key() {
    let p = &PRODUCTS[&0x00a9]; // Naga V2 Pro
    assert!(onboard::bluetooth(p.pid));
    let mut app = App::workspace(&Context::default());
    app.hardware.connected = vec![p.pid];
    let set = app.library.products.entry(p.model).or_default();
    set.onboard.insert(2, "Default".into());
    set.stored_slots.insert(2, key(2));
    let number = Slot::named(2, "Profile 2");
    let choices = app.game_choices();
    let mut game = Game {
        devices: [(p.model, number.clone())].into(),
        ..Game::new_link()
    };
    assert_eq!(bank_name(&game, &app.library, p.model), Some("Default"));
    let pick = |game: &Game| app.game_slot(game, p.model, &choices, &BTreeMap::new());
    assert_eq!(pick(&game).unwrap().slot, number);
    game.mouse = Some(crate::games::LocalKeys {
        model: p.model,
        profile: "Separate".into(),
    });
    assert!(pick(&game).is_none());
    game.mouse = None;
    game.devices.insert(p.model, key(2));
    assert!(pick(&game).is_none());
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

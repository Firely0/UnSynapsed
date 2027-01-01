use super::*;

fn stored(name: &str, slot: u8) -> Choice {
    Choice {
        model: WIRED,
        name: name.into(),
        source: Source::Stored(Slot {
            id: slot,
            label: name.into(),
            identity: Some([slot; 16]),
        }),
    }
}

fn copies(app: &mut App, pid: u16, unit: Unit) -> (Choice, Choice) {
    let name = "Work";
    let model = if pid == WIRED {
        WIRED
    } else {
        PRODUCTS[&pid].model
    };
    app.hardware.arrivals.insert(pid, unit);
    app.hardware.connected.push(pid);
    let copy = |id| Choice {
        model,
        ..stored(name, id)
    };
    let slot = |id| match copy(id).source {
        Source::Stored(s) => s,
        _ => unreachable!(),
    };
    if model == WIRED {
        app.online = true;
        app.pid = pid;
        app.library.profiles.push(Profile {
            name: name.into(),
            ..Default::default()
        });
        for id in [2, 3] {
            app.library.onboard.insert(id, name.into());
            app.library.stored_slots.insert(id, slot(id));
        }
        app.snap.slot = 2;
        app.snap.named_slot = Some(slot(2));
        app.show_device_settings();
    } else {
        let set = app.library.products.entry(model).or_default();
        set.entries.insert(name.into(), Default::default());
        set.selected = name.into();
        for id in [2, 3] {
            set.onboard.insert(id, name.into());
            set.stored_slots.insert(id, slot(id));
        }
        app.switching.observe(pid, 2, Some(slot(2)));
    }
    (copy(2), copy(3))
}

#[test]
fn deferred_reopen_uses_the_remembered_copy_and_checks_again_at_dispatch() -> anyhow::Result<()> {
    for pid in [WIRED, NAGA_V2, 0x028d] {
        for case in 0..5 {
            let dir = tempfile::tempdir()?;
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let unit = Unit::new(pid, b"original", 1);
            let (previous, target) = copies(&mut app, pid, unit);
            let set = |app: &mut App, choice: Choice| {
                app.save_active_profiles(|book| {
                    book.insert(key(pid, unit), choice);
                });
            };
            set(&mut app, target);
            app.queue_resume(pid, unit);
            app.confirmation = Some(Job::Inspect(pid));
            app.poll_resume(&ctx);
            assert!(app.resume.waiting(pid));
            if case == 1 {
                set(&mut app, previous.clone());
            }
            app.confirmation = None;
            app.poll_resume(&ctx);
            assert!(!app.resume.waiting(pid));
            assert_eq!(app.switching_busy(), case != 1, "{pid:04x} case {case}");
            match case {
                2 => set(&mut app, previous),
                3 => {
                    app.hardware
                        .arrivals
                        .insert(pid, Unit::new(pid, b"original", 2));
                }
                4 => {
                    let changed = Slot {
                        id: 2,
                        label: "Work".into(),
                        identity: Some([9; 16]),
                    };
                    if pid == WIRED {
                        app.snap.named_slot = Some(changed);
                    } else {
                        app.switching.observe(pid, 2, Some(changed));
                    }
                }
                _ => {}
            }
            app.poll_switches(&ctx);
            if case == 0 {
                let Some((_, Job::Switch(request), Some(sent))) = script.next_request() else {
                    panic!("no switch for {pid:04x}")
                };
                assert_eq!(sent, unit);
                assert_eq!(request.target.id, 3);
                assert_eq!(request.from.unwrap().id, 2);
            } else {
                assert!(!app.switching_busy(), "{pid:04x} case {case}");
            }
            app.poll_resume(&ctx);
            app.poll_switches(&ctx);
            assert!(script.next_request().is_none());
        }
    }
    Ok(())
}

#[test]
fn erased_usb_banks_cannot_be_remembered_or_reopened_by_old_preferences() -> anyhow::Result<()> {
    for pid in [WIRED, NAGA_V2, 0x028d, 0x0290] {
        for identity in [Some([0; 16]), Some([255; 16]), None] {
            let dir = tempfile::tempdir()?;
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let unit = Unit::new(pid, b"device", 1);
            let (old, mut target) = copies(&mut app, pid, unit);
            let Source::Stored(slot) = &mut target.source else {
                unreachable!()
            };
            slot.identity = identity;
            let selection = if pid == WIRED {
                app.library.stored_slots.insert(3, slot.clone());
                app.mouse_slot_selection(3)
            } else {
                app.library
                    .products
                    .get_mut(&target.model)
                    .unwrap()
                    .stored_slots
                    .insert(3, slot.clone());
                app.catalog_slot_selection(&PRODUCTS[&pid], 3)
            }
            .expect("manual selection remains available");
            app.remember_choice(pid, Some(old));
            app.remember_stored(&selection, slot.clone());
            let remembered = !app.active_profiles().is_empty();
            // Simulate a preference saved before the identity guard existed.
            app.save_active_profiles(|book| {
                book.insert(key(pid, unit), target);
            });
            app.queue_resume(pid, unit);
            app.poll_resume(&ctx);
            app.poll_switches(&ctx);
            assert!(
                script.next_request().is_none(),
                "reopened {pid:04x} {identity:?}"
            );
            assert!(!remembered, "remembered {pid:04x} {identity:?}");
            assert!(!app.resume.waiting(pid));
            assert!(!app.switching_busy());
        }
    }
    let choice = Choice {
        model: WIRED,
        name: "Work".into(),
        source: Source::Stored(Slot::named(2, "Profile 2")),
    };
    assert!(choice.can_reopen(switching::NAGA_BLE));
    assert!(choice.can_reopen(0x00a9));
    assert!(
        Choice {
            model: 0x0a4c,
            source: Source::Stored(Slot::named(2, "Preset")),
            ..choice.clone()
        }
        .can_reopen(0x0a4c)
    );
    assert!(
        Choice {
            source: Source::Stored(Slot::named(1, "Default")),
            ..choice
        }
        .can_reopen(DOCK)
    );
    Ok(())
}

#[test]
fn memory_activation_supersedes_the_old_choice_only_after_confirmation() -> anyhow::Result<()> {
    use crate::catalog::onboard::{self, Request, Response};
    use unsynapsed_engine::simulation::{mock_with_inventory, with_library_root};
    for linked in [true, false] {
        for success in [true, false] {
            let dir = tempfile::tempdir()?;
            with_library_root(dir.path(), || -> anyhow::Result<()> {
                let pid = NAGA_V2;
                let unit = Unit::new(pid, b"catalog", 1);
                let ctx = Context::default();
                let (mut app, script) = App::scripted(&ctx);
                app.test_desktop(&dir);
                let (old, _) = copies(&mut app, pid, unit);
                app.hardware.inventory_current = true;
                let mut link = mock_with_inventory();
                link.pid = pid;
                let mut inv = onboard::inspect(&mut link)?;
                let target = inv.key(1)?;
                let set = app.library.products.get_mut(&old.model).unwrap();
                if linked {
                    set.entries.insert("Home".into(), Default::default());
                    set.onboard.insert(1, "Home".into());
                    set.stored_slots.insert(1, target.clone());
                }
                app.library
                    .save(route(app.pid).model, &Library::default())?;
                app.remember_choice(pid, Some(old.clone()));
                app.open_product(pid);
                inv.active = 2;
                inv.slots.insert(2, "Work".into());
                app.send(Job::Memory(Request::Activate(inv.clone(), 1)));
                let Some((id, Job::Memory(_), Some(sent))) = script.next_request() else {
                    panic!("expected a slot switch")
                };
                assert_eq!(sent, unit);
                inv.active = 1;
                let result = if success {
                    Ok(Response::Switched(inv))
                } else {
                    Err("rejected".into())
                };
                script.deliver(Some(id), Reply::Memory(pid, result));
                app.replies();
                let mut next = App::workspace(&ctx);
                next.test_desktop(&dir);
                let expected = if success {
                    linked.then_some(Choice {
                        model: old.model,
                        name: "Home".into(),
                        source: Source::Stored(target),
                    })
                } else {
                    Some(old)
                };
                assert!(next.active_profiles().get(&key(pid, unit)) == expected.as_ref());
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn a_saved_selection_never_overrides_startup_for_firmware_owned_controller_banks()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let (mut app, script) = App::scripted(&ctx);
    app.test_desktop(&dir);
    let mut models = std::collections::BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| crate::catalog::restore::firmware_profiles(p.model))
    {
        let pid = p.pid;
        models.insert(p.model);
        let unit = Unit::new(pid, b"controller", 1);
        let choice = Choice {
            model: p.model,
            ..stored("Work", 3)
        };
        app.save_active_profiles(|book| {
            book.insert(key(pid, unit), choice.clone());
        });
        let scan = crate::worker::Inventory {
            arrivals: [(pid, unit)].into(),
            usb: vec![pid],
            ..Default::default()
        };
        app.queue_catalog_resume(&scan, &Default::default());
        assert!(!app.resume.waiting(pid), "{pid:04x}");
        copies(&mut app, pid, unit);
        assert!(!app.resume_choice(pid, false, choice));
        assert!(!app.switching_busy() && script.next_request().is_none());
    }
    assert_eq!(models.len(), 8);
    Ok(())
}

#[test]
fn delayed_inspection_cannot_requeue_a_new_target() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let (mut app, script) = App::scripted(&ctx);
    app.test_desktop(&dir);
    let pid = NAGA_V2;
    let unit = Unit::new(pid, b"mouse", 1);
    app.hardware.arrivals.insert(pid, unit);
    app.hardware.connected.push(pid);
    app.library.products.entry(pid).or_default();
    app.save_active_profiles(|book| {
        book.insert(
            key(pid, unit),
            Choice {
                model: pid,
                name: "Default".into(),
                source: Source::Local([1; 32]),
            },
        );
    });
    app.queue_resume(pid, unit);
    app.poll_resume(&ctx);
    let Some((id, Job::Inspect(_), _)) = script.next_request() else {
        panic!()
    };
    app.switching
        .observe(pid, 1, Some(Slot::named(1, "Default")));
    app.save_active_profiles(|book| {
        book.insert(
            key(pid, unit),
            Choice {
                model: pid,
                ..stored("Work", 3)
            },
        );
    });
    script.deliver(Some(id), Reply::Controls(pid, Ok(vec![])));
    app.replies();
    assert!(!app.resume.waiting(pid));
    app.poll_resume(&ctx);
    assert!(!app.switching_busy() && script.next_request().is_none());
    Ok(())
}

#[test]
fn an_open_naga_session_does_not_save_a_wake_for_an_unrelated_reopen() -> anyhow::Result<()> {
    use crate::worker::Inventory;
    let mut app = App::workspace(&Context::default());
    let unit = Unit::new(DOCK, b"receiver", 1);
    let mut scan = Inventory {
        arrivals: [(DOCK, unit)].into(),
        usb: vec![DOCK],
        ..Default::default()
    };
    for awake in [true, false, true] {
        scan.receiver_slots.insert(
            DOCK,
            crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::dock([
                2,
                awake.into(),
                0,
                0xe8,
                0,
                255,
                255,
            ]))?,
        );
        scan.paired_routes = awake.then_some(DOCK).into_iter().collect();
        let starts = app.reconnect.inventory(&scan);
        app.queue_catalog_resume(&scan, &starts);
        app.hardware.refresh(Ok(scan.clone()), false);
        if !app.online {
            assert!(app.reconnect.mouse_arrived(DOCK, Some(unit)));
            app.online = true;
            app.pid = DOCK;
        }
    }
    assert!(!app.reconnect.mouse_arrived(DOCK, Some(unit)));
    assert!(app.pending.is_none() && !app.resume.waiting(DOCK));
    Ok(())
}

#[test]
fn a_receiver_profile_follows_only_the_verified_child_and_its_own_wake() -> anyhow::Result<()> {
    use crate::worker::Inventory;
    let dir = tempfile::tempdir()?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    let unit = Unit::new(DOCK, b"receiver", 1);
    let pid = 0xe3;
    app.save_active_profiles(|book| {
        book.insert(
            key(pid, unit),
            Choice {
                model: PRODUCTS[&pid].model,
                name: "Office".into(),
                source: Source::Local([1; 32]),
            },
        );
    });
    let awake = Inventory {
        arrivals: [(DOCK, unit)].into(),
        usb: vec![DOCK],
        radios: [(pid, DOCK)].into(),
        receiver_slots: [(
            DOCK,
            crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::dock([
                2, 1, 0, 0xe3, 0, 255, 255,
            ]))?,
        )]
        .into(),
        ..Default::default()
    };
    let observe = |app: &mut App, scan: &Inventory| {
        for id in app.hardware.lost_connections(scan) {
            app.disconnect_catalog(id);
        }
        let starts = app.reconnect.inventory(scan);
        app.queue_catalog_resume(scan, &starts);
        app.hardware.refresh(Ok(scan.clone()), false);
    };
    observe(&mut app, &awake);
    assert_eq!(app.resume.due.get(&pid).map(|job| &job.unit), Some(&unit));
    // A failed scan suspends the pending selection. If recovery finds
    // competing receivers, revoke it even though the old route still exists.
    app.hardware.refresh(Err("Scan failed".into()), false);
    app.poll_resume(&Context::default());
    assert_eq!(app.resume.due.get(&pid).map(|job| &job.unit), Some(&unit));
    observe(&mut app, &awake);
    assert_eq!(app.resume.due.get(&pid).map(|job| &job.unit), Some(&unit));
    app.hardware.refresh(Err("Scan failed".into()), false);
    let mut duplicate = awake.clone();
    duplicate.usb.push(crate::pairing::DOCK_PRO);
    observe(&mut app, &duplicate);
    assert!(!app.resume.waiting(pid));
    observe(&mut app, &awake);
    assert!(!app.resume.waiting(pid));
    let mut lost = awake.clone();
    lost.radios.clear();
    lost.receiver_slots.clear();
    observe(&mut app, &lost);
    observe(&mut app, &awake);
    assert!(!app.resume.waiting(pid));
    let mut asleep = lost;
    asleep.receiver_slots.insert(
        DOCK,
        crate::pairing::Inventory::read(&mut unsynapsed_engine::simulation::dock([
            2, 0, 0, 0xe3, 0, 255, 255,
        ]))?,
    );
    observe(&mut app, &asleep);
    observe(&mut app, &awake);
    assert_eq!(app.resume.due.get(&pid).map(|job| &job.unit), Some(&unit));
    app.released_radio(unit, pid);
    observe(&mut app, &awake);
    assert!(!app.resume.waiting(pid));
    let mut replacement = awake;
    replacement
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"different dock", 2));
    observe(&mut app, &replacement);
    assert!(!app.resume.waiting(pid));
    let returned = Unit::new(DOCK, b"receiver", 3);
    replacement.arrivals.insert(DOCK, returned);
    observe(&mut app, &replacement);
    assert_eq!(
        app.resume.due.get(&pid).map(|job| &job.unit),
        Some(&returned)
    );
    Ok(())
}

#[test]
fn computers_restore_their_own_verified_selection_and_ignore_other_units() {
    let dock = Unit::new(DOCK, b"dock", 2);
    let returned = Unit::new(DOCK, b"dock", 3);
    let other = Unit::new(DOCK, b"second", 3);
    let mut app = App::workspace(&Context::default());
    app.online = true;
    app.pid = DOCK;
    app.hardware.arrivals.insert(DOCK, returned);
    app.snap.slot = 1;
    let mut library = Library::default();
    for (name, id) in [("Work", 2), ("Games", 3)] {
        let Source::Stored(slot) = stored(name, id).source else {
            unreachable!()
        };
        library.profiles.push(Profile {
            name: name.into(),
            ..Default::default()
        });
        library.onboard.insert(id, name.into());
        library.stored_slots.insert(id, slot);
    }
    for (name, id) in [("Work", 2), ("Games", 3)] {
        let preferences = Book::from([(key(DOCK, dock), stored(name, id))]);
        let reopened: Book =
            serde_json::from_slice(&serde_json::to_vec(&preferences).unwrap()).unwrap();
        assert!(!reopened.contains_key(&key(DOCK, other)));
        assert!(!reopened.contains_key(&key(DONGLE, returned)));
        let choice = reopened[&key(DOCK, returned)].clone();
        app.library = library.clone();
        app.library.selected.insert(Target::Mouse, name.into());
        app.show_device_settings();
        app.preview_mouse = true;
        assert!(!app.resume_choice(DOCK, true, choice.clone()));
        app.preview_mouse = false;
        app.library.stored_slots.get_mut(&id).unwrap().identity = Some([9; 16]);
        assert!(!app.resume_choice(DOCK, true, choice.clone()));
        app.library.stored_slots.clone_from(&library.stored_slots);
        assert!(app.resume_choice(DOCK, true, choice));
        assert!(app.switching_busy());
        assert!(app.pending.is_none());
        assert_eq!(app.snap.slot, 1);
        app.switching = Default::default();
    }
}

#[test]
fn a_physical_switch_updates_this_computer_but_never_an_unrecognized_slot() {
    let dir = tempfile::tempdir().unwrap();
    let unit = Unit::new(DOCK, b"receiver", 1);
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    app.pid = DOCK;
    app.online = true;
    app.hardware.arrivals.insert(DOCK, unit);
    let choice = stored("Work", 2);
    let Source::Stored(slot) = choice.source.clone() else {
        unreachable!()
    };
    app.library.profiles.push(Profile {
        name: "Work".into(),
        ..Default::default()
    });
    app.library.onboard.insert(2, "Work".into());
    app.library.stored_slots.insert(2, slot.clone());
    app.library.selected.insert(Target::Mouse, "Games".into());
    app.snap.slot = 2;
    app.snap.named_slot = Some(slot.clone());
    app.show_device_settings();
    app.remember_physical(DOCK);
    let saved = app.active_profiles().get(&key(DOCK, unit)).unwrap().clone();
    assert!(saved == choice);
    let mut next = App::workspace(&Context::default());
    next.test_desktop(&dir);
    next.pid = DOCK;
    next.online = true;
    next.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"receiver", 2));
    next.library = app.library;
    next.snap.slot = 1;
    next.show_device_settings();
    next.queue_mouse_resume();
    next.poll_resume(&Context::default());
    assert!(
        next.switching_busy(),
        "The prior slot on this PC should be restored"
    );
    next.switching = Default::default();
    next.snap.slot = 2;
    next.snap.named_slot = Some(Slot {
        identity: Some([42; 16]),
        ..slot
    });
    next.remember_physical(DOCK);
    assert!(next.active_profiles().is_empty());
}

#[test]
fn a_software_selection_survives_restart_without_new_playback_permissions() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut first = App::workspace(&Context::default());
    first.test_desktop(&dir);
    let p = &PRODUCTS[&0x22b];
    let unit = Unit::new(p.pid, b"keypad", 1);
    first.hardware.connected.push(p.pid);
    first.hardware.arrivals.insert(p.pid, unit);
    let set = first.library.products.entry(p.model).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert("KEY_1".into(), Default::default());
    let mut plan = crate::catalog::onboard::local::Automatic::default();
    plan.record(p, &first.library, false, &["KEY_1"])?;
    assert!(first.save_local_approval(p.pid, plan.clone()));
    first.select_catalog_profile(p, "Default");
    let choice = first.active_profiles()[&key(p.pid, unit)].clone();
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    app.hardware.connected.push(p.pid);
    app.hardware
        .arrivals
        .insert(p.pid, Unit::new(p.pid, b"keypad", 2));
    app.library = first.library;
    assert!(app.resume_choice(p.pid, false, choice.clone()));
    assert!(app.live_catalog_profile(p.pid));
    assert!(app.pending.is_none() && app.playback.is_empty());
    assert_eq!(app.local_approvals()[&p.pid], plan);
    app.switching.local.clear();
    plan.paused = true;
    assert!(app.save_local_approval(p.pid, plan));
    assert!(!app.resume_choice(p.pid, false, choice));
    assert!(!app.live_catalog_profile(p.pid));
    Ok(())
}

#[test]
fn previewing_another_approved_keypad_profile_does_not_change_the_resume_target()
-> anyhow::Result<()> {
    use crate::{bindings::Binding, catalog::onboard::local::Automatic, product::Assignment};
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut first = App::workspace(&ctx);
    first.test_desktop(&dir);
    let p = &PRODUCTS[&0x022b];
    let unit = Unit::new(p.pid, b"keypad", 1);
    first.hardware.connected.push(p.pid);
    first.hardware.arrivals.insert(p.pid, unit);
    let mut lib = first.library.clone();
    let mut plan = Automatic::default();
    for (name, key) in [("Review", 5), ("Default", 4)] {
        let set = lib.products.entry(p.model).or_default();
        set.selected = name.into();
        set.entries.entry(name.into()).or_default()[0].insert(
            "KEY_1".into(),
            Assignment {
                binding: Binding {
                    value: key,
                    ..Default::default()
                },
                name: None,
            },
        );
        plan.record(p, &lib, false, &["KEY_1"])?;
    }
    first.commit_library(lib)?;
    assert!(first.save_local_approval(p.pid, plan.clone()));
    first.select_catalog_profile(p, "Default");
    let choice = first.active_profiles()[&key(p.pid, unit)].clone();
    first.open_product(p.pid);
    first.preview_catalog_profile(p, "Review");
    assert!(first.catalog_preview(p.pid));
    assert_eq!(first.library.products[&p.model].selected, "Review");
    assert_eq!(first.playback_choice(p).unwrap().name, "Default");
    assert!(!first.resume_choice(p.pid, false, choice.clone()));
    first.open_product(0x0244);
    assert!(!first.catalog_preview(p.pid));
    assert_eq!(first.local_approvals()[&p.pid], plan);
    assert_eq!(first.playback_choice(p).unwrap().name, "Default");

    let mut next = App::workspace(&ctx);
    next.test_desktop(&dir);
    next.library = Library::load(route(first.pid).model)?;
    next.hardware.connected.push(p.pid);
    next.hardware
        .arrivals
        .insert(p.pid, Unit::new(p.pid, b"keypad", 2));
    assert_eq!(next.library.products[&p.model].selected, "Review");
    assert_eq!(next.local_approvals()[&p.pid].selection(), Some("Default"));
    let initial = next.library.clone();
    next.library
        .products
        .get_mut(&p.model)
        .unwrap()
        .entries
        .get_mut("Default")
        .unwrap()[0]
        .get_mut("KEY_1")
        .unwrap()
        .binding
        .value = 6;
    assert!(!next.resume_choice(p.pid, false, choice.clone()));
    assert!(next.playback_choice(p).is_none());
    next.library = initial;
    assert!(next.resume_choice(p.pid, false, choice));
    assert_eq!(next.switching.local[&p.pid], "Default");
    assert!(!next.local_playback_inactive(p.pid));
    assert!(next.pending.is_none() && next.playback.is_empty());
    next.select_catalog_profile(p, "Review");
    assert_eq!(next.playback_choice(p).unwrap().name, "Review");
    assert_eq!(next.local_approvals()[&p.pid].selection(), Some("Review"));
    Ok(())
}

#[test]
fn first_preview_keeps_a_legacy_approval_bound_to_the_original_profile() -> anyhow::Result<()> {
    use crate::catalog::onboard::local::Automatic;
    let dir = tempfile::tempdir()?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    let p = &PRODUCTS[&0x022b];
    let mut lib = app.library.clone();
    let set = lib.products.entry(p.model).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert("KEY_1".into(), Default::default());
    set.entries.insert("Review".into(), Default::default());
    app.commit_library(lib)?;
    let mut plan = Automatic::default();
    plan.record(p, &app.library, false, &["KEY_1"])?;
    let mut old = serde_json::to_value(&plan)?;
    old.as_object_mut().unwrap().remove("selection");
    assert!(app.save_local_approval(p.pid, serde_json::from_value(old)?));
    app.preview_catalog_profile(p, "Review");
    assert_eq!(app.library.products[&p.model].selected, "Review");
    assert_eq!(app.local_approvals()[&p.pid], plan);
    assert_eq!(app.playback_choice(p).unwrap().name, "Default");
    Ok(())
}

#[test]
fn a_delayed_resume_keeps_playback_failures_until_reconnect() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let p = &PRODUCTS[&0x022b];
    let unit = Unit::new(p.pid, b"keypad", 1);
    app.hardware.connected.push(p.pid);
    app.hardware.arrivals.insert(p.pid, unit);
    let set = app.library.products.entry(p.model).or_default();
    set.entries.get_mut("Default").unwrap()[0].insert("KEY_1".into(), Default::default());
    let mut plan = crate::catalog::onboard::local::Automatic::default();
    plan.record(p, &app.library, false, &["KEY_1"])?;
    assert!(app.save_local_approval(p.pid, plan.clone()));
    app.remember_playback(p);

    app.queue_resume(p.pid, unit);
    app.confirmation = Some(Job::Inspect(p.pid));
    app.poll_resume(&ctx);
    assert!(app.resume.waiting(p.pid));
    let failure = "Could not verify restoration of the original input mode.";
    app.playback_failed(p.pid, failure.into());
    app.confirmation = None;
    app.poll_resume(&ctx);
    assert!(!app.resume.waiting(p.pid));
    assert!(!app.live_catalog_profile(p.pid));
    assert_eq!(app.playback_errors[&p.pid].1, failure);
    assert!(app.pending.is_none() && app.playback.is_empty());

    // A new arrival can restore the same selection without gaining permissions.
    app.disconnect_catalog(p.pid);
    let returned = Unit::new(p.pid, b"keypad", 2);
    app.hardware.arrivals.insert(p.pid, returned);
    app.queue_resume(p.pid, returned);
    app.poll_resume(&ctx);
    assert!(app.live_catalog_profile(p.pid));
    assert!(!app.playback_errors.contains_key(&p.pid));
    assert_eq!(app.local_approvals()[&p.pid], plan);
    assert!(app.pending.is_none() && app.playback.is_empty());
    Ok(())
}

#[test]
fn a_replacement_cannot_inherit_a_late_activation_or_its_restart_choice() {
    for with_macro in [false, true] {
        for replaced in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            unsynapsed_engine::simulation::with_library_root(dir.path(), || {
                let (mut app, script) = App::scripted(&Context::default());
                app.test_desktop(&dir);
                let p = &PRODUCTS[&0x85];
                let unit = Unit::new(p.pid, b"original", 1);
                app.hardware.connected.push(p.pid);
                app.hardware.arrivals.insert(p.pid, unit);
                app.hardware.inventory_current = true;
                let mut layers = crate::product::Layers::default();
                let binding = if with_macro {
                    app.library.macros.push(Sequence {
                        name: "Tap".into(),
                        steps: vec![Step::Down(4), Step::Up(4)],
                    });
                    Binding {
                        value: 0,
                        ..Binding::new(ActionKind::MacroRepeat)
                    }
                } else {
                    Binding::from_report(&[2, 2, 0, 33, 0, 0, 0]).unwrap()
                };
                layers[0].insert(
                    "Button4".into(),
                    crate::product::Assignment {
                        binding,
                        name: with_macro.then(|| "Tap".to_owned()),
                    },
                );
                let set = app.library.products.entry(p.model).or_default();
                set.entries.insert("Work".into(), layers);
                app.library
                    .save(route(app.pid).model, &Library::default())
                    .unwrap();
                let original = app.library.clone();
                let plan = app.manual_plan(p, "Work").unwrap().unwrap();
                app.activate_catalog_inputs(plan);
                let (id, job, _) = script.next_request().unwrap();
                let verified = match job {
                    Job::LiveButtons(request) if !with_macro => request.plan,
                    Job::ActivateButtons(request) if with_macro => request.plan().clone(),
                    _ => panic!("expected a scripted assignment activation"),
                };
                let choice = Choice::plan(&verified).unwrap();
                if replaced {
                    app.hardware
                        .arrivals
                        .insert(p.pid, Unit::new(p.pid, b"replacement", 2));
                    app.hardware.message = "Replacement panel".into();
                }
                script.deliver(Some(id), Reply::LiveButtons(Ok(verified)));
                app.replies();
                assert!(app.pending.is_none() && script.next_request().is_none());
                assert!(app.playback.is_empty() && app.local_approvals().is_empty());
                if replaced {
                    assert!(app.active_profiles().is_empty());
                    assert!(!app.live_catalog_profile(p.pid));
                    assert_eq!(app.library, original);
                    assert_eq!(app.hardware.message, "Replacement panel");
                    assert!(app.last_save_summary(p.pid, None).is_none());
                } else {
                    assert!(app.active_profiles().get(&key(p.pid, unit)) == Some(&choice));
                    assert!(app.live_catalog_profile(p.pid));
                    assert_eq!(app.library.products[&p.model].selected, "Work");
                }
            });
        }
    }
}

#[test]
fn a_live_button_save_advances_only_the_confirmed_assignment() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = App::workspace(&Context::default());
    app.test_desktop(&dir);
    let p = &PRODUCTS[&0xa7];
    let unit = Unit::new(p.pid, b"mouse", 1);
    let target = buttons::Target {
        pid: p.pid,
        id: 81,
        shift: false,
    };
    app.hardware.connected.push(p.pid);
    app.hardware.plates.insert(p.pid, 6);
    app.hardware.arrivals.insert(p.pid, unit);
    let bind = |lib: &mut Library, id: &str, key: u8| {
        let set = lib.products.entry(p.model).or_default();
        set.entries.get_mut("Default").unwrap()[0].insert(
            id.into(),
            crate::product::Assignment {
                binding: Binding::from_report(&[2, 2, 0, key, 0, 0, 0]).unwrap(),
                name: None,
            },
        );
    };
    bind(&mut app.library, "side-2-KEY_2", 33);
    let original = app.manual_plan(p, "Default")?.unwrap();
    app.switching.local.insert(p.pid, "Default".into());
    app.remember_catalog_plan(&original);
    let old = Choice::plan(&original).unwrap();
    let mut next = app.library.clone();
    bind(&mut next, "side-2-KEY_2", 34);
    let mut unrelated = next.clone();
    bind(&mut unrelated, "side-2-KEY_3", 35);
    assert!(app.active_revision(p, &unrelated, Some(target)).is_none());
    assert!(app.active_revision(p, &next, None).is_none());
    app.resume.revision = app.active_revision(p, &next, Some(target));
    assert!(app.resume.revision.is_some());
    app.confirm_revision(&Reply::Button(target, Err("missing".into()), true, None));
    assert!(app.active_profiles()[&key(p.pid, unit)] == old);
    app.resume.revision = app.active_revision(p, &next, Some(target));
    app.library = next;
    app.confirm_revision(&Reply::Button(
        target,
        Ok([2, 2, 0, 34, 0, 0, 0]),
        true,
        None,
    ));
    let updated = app.manual_plan(p, "Default")?.unwrap();
    assert!(app.active_profiles()[&key(p.pid, unit)] != old);
    assert!(Choice::plan(&updated).as_ref() == app.active_profiles().get(&key(p.pid, unit)));
    let mut next = app.library.clone();
    next.products
        .get_mut(&p.model)
        .unwrap()
        .settings
        .entry("Default".into())
        .or_default()
        .entry(p.pid)
        .or_default()
        .insert("DPI".into(), crate::catalog::Value::Dpi(1200, 1200));
    let revision = app.active_revision(p, &next, None).unwrap();
    assert_eq!(revision.plan.dpi, Some([1200, 1200]));
    app.resume.revision = Some(revision);
    app.library = next;
    app.confirm_revision(&Reply::Controls(p.pid, Ok(vec![])));
    assert!(Choice::plan(&updated).as_ref() == app.active_profiles().get(&key(p.pid, unit)));
    Ok(())
}

#[test]
fn changing_live_inputs_invalidates_replay_even_when_the_name_is_unchanged() {
    let mut ticket = Local {
        pid: DOCK,
        from: Slot::named(1, "Default"),
        profile: Profile {
            name: "Office".into(),
            ..Default::default()
        },
        macros: vec![],
    };
    let old = Choice::mouse(&ticket).unwrap();
    ticket.from = Slot::named(2, "A different slot");
    assert!(Choice::mouse(&ticket).as_ref() == Some(&old));
    ticket
        .profile
        .maps
        .insert(65, Binding::new(ActionKind::SavedSetting));
    let dependent = Choice::mouse(&ticket);
    assert!(dependent.is_none(), "this bank lacks an identifier");
    ticket.from = Slot::named(1, "Default");
    assert!(Choice::mouse(&ticket) != dependent);
    ticket
        .profile
        .maps
        .insert(65, Binding::new(ActionKind::MacroRepeat));
    ticket.profile.macro_names.insert(65, "Work".into());
    assert!(
        Choice::mouse(&ticket).is_none(),
        "numeric macro IDs can be reused"
    );
    ticket.profile.maps.get_mut(&65).unwrap().value = 0;
    ticket.macros.push(Sequence {
        name: "Work".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    });
    assert!(Choice::mouse(&ticket).is_some());
    ticket.profile.macro_names.clear();
    ticket.macros.clear();
    ticket.profile.maps.insert(65, Binding::default());
    assert!(Choice::mouse(&ticket).as_ref() != Some(&old));
    ticket.profile.maps.clear();
    ticket.profile.stages[ticket.profile.active] = [3137, 3137];
    assert!(Choice::mouse(&ticket).as_ref() != Some(&old));
    ticket.profile.stages.clear();
    assert!(Choice::mouse(&ticket).is_none());
}

#[test]
fn dpi_must_confirm_its_own_row_before_revising_local_replay() -> anyhow::Result<()> {
    use crate::catalog::{Change, Control, Value};
    for case in 0..5 {
        let dir = tempfile::tempdir()?;
        let ctx = Context::default();
        let (mut app, script) = App::scripted(&ctx);
        app.test_desktop(&dir);
        let pid = 0xa7;
        let p = &PRODUCTS[&pid];
        let unit = Unit::new(pid, b"mouse", 1);
        let dpi = Control::Dpi { tx: 31, max: 30000 };
        let stages = Control::Stages { tx: 31, max: 30000 };
        assert!(p.controls.contains(&dpi) && p.controls.contains(&stages));
        let previous = Value::Dpi(800, 800);
        let next = Value::Dpi(1200, 1200);
        let table = Value::Stages {
            active: 1,
            count: 2,
            dpi: [[1200, 1200], [2400, 2400], [0; 2], [0; 2], [0; 2]],
        };
        app.hardware.connected.push(pid);
        app.hardware.plates.insert(pid, 6);
        app.hardware.arrivals.insert(pid, unit);
        let local = |lib: &mut Library, v| {
            let set = lib.products.entry(p.model).or_default();
            set.settings
                .entry("Default".into())
                .or_default()
                .entry(pid)
                .or_default()
                .insert("DPI".into(), v);
        };
        local(&mut app.library, previous);
        app.open_product(pid);
        app.catalog_slot(pid, 1, Some(Slot::named(1, "Default")));
        app.hardware.started(pid);
        app.hardware
            .received(pid, Ok(vec![(dpi, Ok(previous)), (stages, Ok(table))]));
        let before = app.manual_plan(p, "Default")?.unwrap();
        app.switching.local.insert(pid, "Default".into());
        app.remember_catalog_plan(&before);
        assert!(app.live_catalog_profile(pid) && !app.catalog_preview(pid));
        let mut draft = app.library.clone();
        local(&mut draft, next);
        let revision = app.active_revision(p, &draft, None).unwrap();
        let wanted = Choice::plan(&revision.plan).unwrap();
        assert_eq!(revision.plan.dpi, Some([1200, 1200]));
        app.library = draft;
        app.send(Job::Change(Change {
            pid,
            control: dpi,
            previous,
            next,
        }));
        app.resume.revision = Some(revision);
        let Some((id, Job::Change(c), arrival)) = script.next_request() else {
            panic!()
        };
        assert_eq!((c.control, arrival), (dpi, Some(unit)));
        let mut rows = vec![(stages, Ok(table))];
        match case {
            0 => rows.push((dpi, Ok(next))),
            1 => rows.push((dpi, Ok(previous))),
            2 => rows.push((dpi, Err("Read timed out".into()))),
            3 => rows.extend([(dpi, Ok(next)), (dpi, Ok(previous))]),
            _ => {}
        }
        script.deliver(Some(id), Reply::Controls(pid, Ok(rows)));
        app.replies();
        assert!(script.next_request().is_none());
        let summary = app.last_save_summary(pid, None).unwrap();
        let approved = app.active_profiles().get(&key(pid, unit)) == Some(&wanted);
        assert_eq!(approved, case == 0, "wrong approval: {summary}");
        app.switching.local.clear();
        let choice = app.active_profiles()[&key(pid, unit)].clone();
        assert_eq!(
            app.resume_choice(pid, false, choice),
            case == 0,
            "{summary}"
        );
        if case == 0 {
            let Some((_, Job::LiveButtons(replay), Some(arrival))) = script.next_request() else {
                panic!("Expected one verified replay")
            };
            assert_eq!((arrival, replay.plan.dpi), (unit, Some([1200, 1200])));
        }
        assert!(script.next_request().is_none());
    }
    Ok(())
}

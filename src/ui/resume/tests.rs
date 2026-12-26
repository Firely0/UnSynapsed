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

#[test]
fn computers_restore_their_own_verified_selection_and_ignore_other_units() {
    let dock = Unit::new(DOCK, b"dock", 2);
    let returned = Unit::new(DOCK, b"dock", 3);
    let other = Unit::new(DOCK, b"second", 3);
    let mut app = App::workspace(&Context::default());
    app.online = true;
    app.pid = DOCK;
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

    app.resume.due.insert(p.pid, unit);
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
    app.resume.due.insert(p.pid, returned);
    app.poll_resume(&ctx);
    assert!(app.live_catalog_profile(p.pid));
    assert!(!app.playback_errors.contains_key(&p.pid));
    assert_eq!(app.local_approvals()[&p.pid], plan);
    assert!(app.pending.is_none() && app.playback.is_empty());
    Ok(())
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
    ticket.from = Slot::named(1, "Default");
    assert!(Choice::mouse(&ticket) != dependent);
    ticket.profile.maps.insert(65, Binding::default());
    assert!(Choice::mouse(&ticket).as_ref() != Some(&old));
    ticket.profile.maps.clear();
    ticket.profile.stages[ticket.profile.active] = [3137, 3137];
    assert!(Choice::mouse(&ticket).as_ref() != Some(&old));
    ticket.profile.stages.clear();
    assert!(Choice::mouse(&ticket).is_none());
}

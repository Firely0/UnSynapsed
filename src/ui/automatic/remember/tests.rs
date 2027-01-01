use super::*;
use anyhow::Result;
fn workspace(epoch: u64, snap: Snapshot) -> App {
    let mut app = App::workspace(&Context::default());
    app.pid = DOCK;
    app.online = true;
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"receiver A", epoch));
    app.snap = snap;
    app.show_device_settings();
    app
}

fn apply(job: Job, l: &mut crate::link::Link) -> Result<()> {
    let Job::Edit(pid, target, area, p, fields) = job else {
        panic!()
    };
    let check = l.prepare_edit(area, &p, fields, pid, &target)?;
    l.apply_prepared(check, &p)
}

#[test]
fn ambiguous_or_released_radio_cancels_only_its_pending_reconnect() -> Result<()> {
    use crate::ui::switching::{Origin, Selection};
    for ambiguous in [false, true] {
        let mut link = unsynapsed_engine::simulation::mock_with_inventory();
        let mut app = workspace(1, link.snapshot(false)?);
        let owner = app.owner_of(Target::Mouse).unwrap();
        let unit = owner.unit;
        app.request_switch(Selection {
            model: WIRED,
            pid: DOCK,
            name: "Work".into(),
            slot: owner.slot.clone().unwrap(),
            from: None,
            origin: Origin::Reopen(unit),
        });
        app.remembered.due.push_back((owner, Section::Lights));
        app.queue_mouse_resume();
        app.snap.profile.smart = true;
        app.snap.rules.insert(Target::Dock, Default::default());
        app.released_radio(Unit::new(DOCK, b"receiver A", 2), DOCK);
        assert!(app.switching_busy() && app.resume.waiting(DOCK));
        assert!(app.snap.profile.smart && !app.remembered.due.is_empty());
        if ambiguous {
            let scan = crate::worker::Inventory {
                arrivals: [(DOCK, unit)].into(),
                usb: vec![DOCK],
                ..Default::default()
            };
            let starts = app.reconnect.inventory(&scan);
            app.queue_catalog_resume(&scan, &starts);
        } else {
            app.released_radio(unit, DOCK);
            assert!(app.snap.rules.is_empty() && !app.snap.profile.smart);
            assert!(app.snap.hz.is_none());
        }
        assert!(!app.switching_busy() && !app.resume.waiting(DOCK));
        assert!(app.remembered.due.is_empty() && app.pending.is_none());
    }
    Ok(())
}

fn local_macro(profile: &mut Profile) -> Sequence {
    profile.maps.insert(
        64,
        Binding {
            value: 0,
            ..Binding::new(ActionKind::MacroRepeat)
        },
    );
    profile.macro_names.insert(64, "Save".into());
    Sequence {
        name: "Save".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    }
}

#[test]
fn a_verified_overlay_edit_cannot_approve_another_failed_button() -> Result<()> {
    for dpi in [false, true] {
        for (failed, changed_macro) in [(false, false), (true, false), (false, true)] {
            let dir = tempfile::tempdir()?;
            let mut link = unsynapsed_engine::simulation::mock_with_inventory();
            let mut app = workspace(1, link.snapshot(false)?);
            app.test_desktop(&dir);
            let name = "Work";
            let slot = app.current_mouse_slot().unwrap();
            let mut profile = Profile {
                name: name.into(),
                ..Default::default()
            };
            profile.stages[profile.active] = app.snap.dpi;
            if changed_macro {
                app.library.macros.push(local_macro(&mut profile));
            }
            app.library.profiles.push(profile.clone());
            app.library.selected.insert(Target::Mouse, name.into());
            let ticket = app.local_mouse_request(name)?;
            app.activated_mouse(ticket, app.snap.clone(), KeyRead::Unchanged);
            assert!(app.live_mouse());
            let before = app.active_profiles().clone();
            assert_eq!(before.len(), 1);
            if changed_macro {
                app.library.macros[0].steps.insert(1, Step::Delay(40));
            }
            let button = |key| {
                Job::Assign(
                    Box::new(Assignment {
                        pid: DOCK,
                        target: EditTarget::Overlay(slot.clone()),
                        key,
                        binding: Binding::new(ActionKind::Disabled),
                        name: None,
                        local: None,
                    }),
                    false,
                )
            };
            if failed {
                profile.maps.insert(65, Binding::new(ActionKind::Disabled));
                app.library.profiles[0] = profile.clone();
                app.remembered.pending = app.mouse_edit(&button(65));
                app.confirm_mouse_edit(&Reply::Error("rejected".into()));
            }
            let mut snap = app.snap.clone();
            let (job, keys) = if dpi {
                snap.dpi = [1234; 2];
                profile.stages[profile.active] = snap.dpi;
                (
                    Job::Edit(
                        DOCK,
                        EditTarget::Overlay(slot.clone()),
                        Section::Sensor,
                        Box::new(profile.clone()),
                        Fields {
                            dpi: true,
                            ..Default::default()
                        },
                    ),
                    KeyRead::Unchanged,
                )
            } else {
                let binding = Binding::new(ActionKind::Disabled);
                profile.maps.insert(66, binding.clone());
                (
                    button(66),
                    KeyRead::Assigned {
                        key: 66,
                        binding,
                        local: None,
                    },
                )
            };
            app.library.profiles[0] = profile.clone();
            app.remembered.pending = app.mouse_edit(&job);
            app.confirm_mouse_edit(&Reply::Updated(Box::new(snap), String::new(), None, keys));
            let refused = failed || changed_macro;
            assert_eq!(*app.active_profiles() == before, refused);

            let mut next = workspace(2, link.snapshot(false)?);
            let (worker, script) = Worker::scripted();
            next.worker = worker;
            next.test_desktop(&dir);
            next.library = app.library;
            next.queue_mouse_resume();
            next.poll_resume(&Context::default());
            assert_eq!(
                matches!(script.next_request(), Some((_, Job::Activate(_, false), _))),
                !refused
            );
        }
    }
    Ok(())
}

#[test]
fn slot_approvals_use_the_prepared_buttons_and_the_reviewed_macro_revision() -> Result<()> {
    let dir = tempfile::tempdir()?;
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let mut link = unsynapsed_engine::simulation::mock_with_inventory();
        let mut app = workspace(1, link.snapshot(false)?);
        app.test_desktop(&dir);
        let mut profile = Profile {
            name: "Work".into(),
            ..Default::default()
        };
        profile.maps.insert(14, Binding::new(ActionKind::Disabled));
        let macros = vec![local_macro(&mut profile)];
        let review = link.review_onboard(crate::device::OnboardRequest {
            profile: profile.clone(),
            macros: macros.clone(),
            slot: 1,
            cycle: true,
            expected: None,
        })?;
        app.library.profiles.push(profile);
        app.library.macros = macros.clone();
        app.library.macros[0].steps.insert(1, Step::Delay(40));
        app.library
            .save(route(app.pid).model, &Library::default())?;
        app.remember_onboard(review);
        app.show_device_settings();
        let owner = app.owner_of(Target::Mouse).unwrap();
        let Some(Job::RestoreKeys(_, _, restored, sequences)) =
            app.restored_buttons(&owner, app.mouse_settings())
        else {
            panic!("missing cycle buttons")
        };
        assert_eq!(restored.maps.keys().copied().collect::<Vec<_>>(), [14, 128]);
        assert!(
            restored
                .maps
                .values()
                .all(|binding| binding.kind == ActionKind::Profile)
        );
        assert!(sequences.is_empty());
        app.library.macros = macros.clone();
        let Some(Job::RestoreKeys(_, _, restored, sequences)) =
            app.restored_buttons(&owner, app.mouse_settings())
        else {
            panic!("missing approved macro")
        };
        assert!(restored.maps.contains_key(&64));
        assert_eq!(sequences, macros);
        Ok(())
    })
}

#[test]
fn one_restart_restores_all_confirmed_areas_exactly_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    let mut app = workspace(1, link.snapshot(false)?);
    app.test_desktop(&dir);
    let o = app.owner_of(Target::Mouse).unwrap();
    let p = &app.snap.profile;
    let sleep = p.sleep;
    let low = if p.low == 20 { 10 } else { 20 };
    let speed = if p.speed == 3 { 2 } else { 3 };
    let level = if p.lights[&4].level == 45 { 10 } else { 45 };
    let rate = if p.hz == 500 { 1000 } else { 500 };
    app.save_mouse_settings(|book| {
        o.record(
            book,
            vec![
                Value::Threshold(low),
                Value::Rate(rate),
                Value::Level(4, false, level),
                Value::Speed(speed),
            ],
        )
    });
    drop(app);
    let mut app = workspace(2, link.snapshot(false)?);
    app.test_desktop(&dir);
    app.queue_settings(Target::Mouse);
    assert_eq!(app.remembered.due.len(), 4);
    let (values, buttons) = app.mouse_restore_review(Target::Mouse);
    assert_eq!((values.len(), buttons), (4, 0));
    assert!(values.contains(&Value::Rate(rate)));
    assert_eq!(app.remembered.due.len(), 4);
    let mut applied = 0;
    while let Some((owner, area)) = app.remembered.due.pop_front() {
        let edit = app
            .restored_edit(&owner, area, app.mouse_settings())
            .unwrap();
        let mut job = edit.job(&app.snap)?;
        let Job::Edit(_, _, _, _, ref mut f) = job else {
            panic!()
        };
        f.restoring = true;
        app.remembered.pending = app.mouse_edit(&job);
        apply(job, &mut link)?;
        let next = link.snapshot(false)?;
        app.confirm_mouse_edit(&Reply::Updated(
            Box::new(next.clone()),
            String::new(),
            None,
            crate::worker::KeyRead::Unchanged,
        ));
        app.refresh_settings(next, crate::worker::KeyRead::Unchanged);
        applied += 1;
    }
    assert_eq!(applied, 4);
    assert_eq!(
        (
            app.p.sleep,
            app.p.low,
            app.p.speed,
            app.p.lights[&4].level,
            app.p.hz
        ),
        (sleep, low, speed, level, rate)
    );
    let mut next = workspace(3, link.snapshot(false)?);
    next.test_desktop(&dir);
    next.queue_settings(Target::Mouse);
    assert_eq!(next.remembered.due.len(), 4);
    for (owner, area) in &next.remembered.due {
        assert!(
            next.restored_edit(owner, *area, next.mouse_settings())
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn unlinked_mouse_edits_and_replays_keep_the_bank_seen_in_the_editor() -> Result<()> {
    let ctx = Context::default();
    let (mut app, script) = App::scripted(&ctx);
    let dir = tempfile::tempdir()?;
    app.test_desktop(&dir);
    app.pid = DOCK;
    app.online = true;
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"receiver A", 1));
    let key = Slot {
        id: 2,
        label: "Second".into(),
        identity: Some([47; 16]),
    };
    app.snap.slot = key.id;
    app.snap.named_slot = Some(key.clone());
    let mut profile = app.snap.editor(Target::Mouse);
    profile.name = "Work".into();
    profile.maps.insert(65, Binding::new(ActionKind::Disabled));
    app.library
        .selected
        .insert(Target::Mouse, profile.name.clone());
    app.library.profiles.push(profile);
    app.show_device_settings();
    assert_eq!(app.editing_profile(Target::Mouse), Some("Work"));
    assert!(!app.mouse_preview() && !app.live_mouse() && !app.linked_mouse());

    let before = app.p.clone();
    app.p.stages[app.p.active] = [1750; 2];
    app.queue_edit(Section::Sensor, before);
    let Some(Pending::Controls(edit)) = app.writes.waiting.pop_front() else {
        panic!("Expected a live sensitivity edit")
    };
    let Job::Edit(_, target, _, _, fields) = edit.clone().job(&app.snap)? else {
        panic!()
    };
    assert_eq!(target, EditTarget::Live(key.clone()));
    assert!(fields.dpi && !fields.restoring);
    std::mem::take(&mut app.profile_edits).apply(&mut app.library)?;

    let owner = app.owner_of(Target::Mouse).unwrap();
    let value = Value::Stages(app.p.stages.clone(), app.p.active);
    app.save_mouse_settings(|book| owner.record(book, vec![value]));
    app.queue_settings(Target::Mouse);
    app.poll_mouse_settings(&ctx);
    let Some((_, Job::Edit(_, replay, _, _, fields), _)) = script.next_request() else {
        panic!("Expected a sensitivity replay")
    };
    assert_eq!(replay, target);
    assert!(fields.dpi && fields.restoring);

    app.queue_button(65)?;
    let Some(Pending::Button(request)) = app.writes.waiting.pop_front() else {
        panic!()
    };
    assert_eq!(request.target, target);
    app.snap.named_slot.as_mut().unwrap().identity = Some([48; 16]);
    assert!(edit.job(&app.snap).is_err());
    assert!(!app.current_assignment(&request));
    app.snap.named_slot = None;
    assert!(app.edit_target(Target::Mouse).is_none());
    assert_eq!(app.edit_target(Target::Dock), Some(EditTarget::Dock(2)));
    Ok(())
}

#[test]
fn restoring_desktop_polling_looks_through_the_policy_but_respects_temporary_rates() {
    let mut app = workspace(
        1,
        Snapshot {
            slot: 1,
            hz: Some(1000),
            stored_hz: Some(1000),
            ..Default::default()
        },
    );
    let owner = app.owner_of(Target::Mouse).unwrap();
    let mut book = Book::new();
    owner.record(&mut book, vec![Value::Rate(8000)]);
    app.snap.profile.hz = 8000;
    app.snap.profile.smart = true;
    let restoring = |app: &App| app.restored_edit(&owner, Section::Sensor, &book);
    let edit = restoring(&app).unwrap();
    let Job::Edit(_, EditTarget::Stored(_), _, p, fields) = edit.job(&app.snap).unwrap() else {
        panic!()
    };
    assert!(fields.rate && !fields.policy && !fields.dpi);
    assert_eq!((fields.stored_hz, p.hz), (Some(1000), 8000));
    app.snap.stored_hz = Some(8000);
    assert!(restoring(&app).is_none());
    app.snap.profile.smart = false;
    app.snap.profile.eco = true;
    assert!(restoring(&app).is_none());
    app.snap.profile.eco = false;
    assert!(restoring(&app).is_some());
    app.snap.stored_hz = None;
    assert!(restoring(&app).is_none());
}

#[test]
fn only_a_successfully_saved_button_survives_reopen_and_replacing_it_revokes_the_record()
-> Result<()> {
    use crate::worker::KeyRead;
    let dir = tempfile::tempdir()?;
    let other_pc = tempfile::tempdir()?;
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    let snap = link.snapshot(false)?;
    let slot = snap.active_key().unwrap();
    let mut data = Library::default();
    data.onboard.insert(slot.id, "Work".into());
    data.stored_slots.insert(slot.id, slot.clone());
    let mut profile = Profile {
        name: "Work".into(),
        ..snap.editor(Target::Mouse)
    };
    let binding = Binding::new(ActionKind::Disabled);
    profile.maps.insert(65, binding.clone());
    // A second action in the file has never been confirmed.
    profile.maps.insert(66, binding.clone());
    data.profiles.push(profile);
    let open = |epoch, dir: &tempfile::TempDir| {
        let mut app = workspace(epoch, snap.clone());
        app.test_desktop(dir);
        app.library = data.clone();
        app.show_device_settings();
        app
    };
    let mut first = open(1, &dir);
    let owner = first.owner_of(Target::Mouse).unwrap();
    let save = Job::Assign(
        Box::new(Assignment {
            pid: first.pid,
            key: 65,
            binding: binding.clone(),
            name: None,
            local: None,
            target: EditTarget::Stored(slot.clone()),
        }),
        false,
    );
    first.remembered.pending = first.mouse_edit(&save);
    first.confirm_mouse_edit(&Reply::Updated(
        Box::new(snap.clone()),
        String::new(),
        None,
        KeyRead::Assigned {
            key: 65,
            binding,
            local: None,
        },
    ));
    assert!(
        first
            .restored_buttons(&owner, first.mouse_settings())
            .is_some()
    );
    let other = open(2, &other_pc);
    let other_key = other.owner_of(Target::Mouse).unwrap();
    assert!(
        other
            .restored_buttons(&other_key, other.mouse_settings())
            .is_none()
    );
    let mut next = open(3, &dir);
    next.queue_settings(Target::Mouse);
    let (new_owner, area) = next.remembered.due.pop_front().unwrap();
    assert_eq!(area, Section::Keys);
    let Some(Job::RestoreKeys(_, saved, p, macros)) =
        next.restored_buttons(&new_owner, next.mouse_settings())
    else {
        panic!()
    };
    assert_eq!(saved, slot);
    assert_eq!(p.maps.keys().copied().collect::<Vec<_>>(), [65]);
    assert!(macros.is_empty());
    next.library.profiles[0].maps.insert(65, Binding::default());
    assert!(
        next.restored_buttons(&new_owner, next.mouse_settings())
            .is_none()
    );
    Ok(())
}

#[test]
fn two_computers_keep_their_confirmed_edits_to_the_same_named_slot() -> Result<()> {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    let s = link.snapshot(false)?;
    let mut local = Library::default();
    local.onboard.insert(s.slot, "Work".into());
    local.stored_slots.insert(s.slot, s.active_key().unwrap());
    local.profiles.push(Profile {
        name: "Work".into(),
        ..s.editor(Target::Mouse)
    });
    let mut libraries = [local.clone(), local];
    for (epoch, index) in [0, 1, 0, 1, 1].into_iter().enumerate() {
        let (dir, rate, level) = [(&first, 8000, 10), (&second, 1000, 45)][index];
        let mut app = workspace(epoch as u64 + 1, link.snapshot(false)?);
        app.test_desktop(dir);
        app.library = serde_json::from_slice(&serde_json::to_vec(&libraries[index])?)?;
        app.show_device_settings();
        assert!(app.linked_mouse());
        app.queue_settings(Target::Mouse);
        let editing = epoch < 2;
        if editing {
            // Another PC's copy of the profile doesn't authorize a write.
            assert!(app.remembered.due.is_empty());
            let before = app.p.clone();
            app.p.hz = rate;
            app.queue_edit(Section::Sensor, before);
            let before = app.p.clone();
            app.p.lights.get_mut(&4).unwrap().level = level;
            app.queue_edit(Section::Lights, before);
            std::mem::take(&mut app.profile_edits).apply(&mut app.library)?;
            libraries[index] = app.library.clone();
        }
        let mut applied = 0;
        loop {
            let edit = if let Some(Pending::Controls(e)) = app.writes.waiting.pop_front() {
                *e
            } else if let Some((owner, area)) = app.remembered.due.pop_front() {
                let Some(e) = app.restored_edit(&owner, area, app.mouse_settings()) else {
                    continue;
                };
                e
            } else {
                break;
            };
            let mut job = edit.job(&app.snap)?;
            let Job::Edit(_, EditTarget::Stored(_), _, _, ref mut fields) = job else {
                panic!("expected just the linked profile")
            };
            fields.restoring = !editing;
            app.remembered.pending = app.mouse_edit(&job);
            apply(job, &mut link)?;
            let next = link.snapshot(false)?;
            app.confirm_mouse_edit(&Reply::Updated(
                Box::new(next.clone()),
                String::new(),
                None,
                crate::worker::KeyRead::Unchanged,
            ));
            app.refresh_settings(next, crate::worker::KeyRead::Unchanged);
            applied += 1;
        }
        assert_eq!(applied, if epoch == 4 { 0 } else { 2 });
        let next = link.snapshot(false)?;
        assert_eq!(next.active_key(), s.active_key());
        assert_eq!((next.hz, next.stored_hz), (Some(rate), Some(rate)));
        assert_eq!(next.profile.lights[&4].level, level);
        assert_eq!(next.stored_lights[&4].level, level);
        let saved = app.selected_profile(Target::Mouse).unwrap();
        assert_eq!((saved.hz, saved.lights[&4].level), (rate, level));
    }
    Ok(())
}

#[test]
fn sleep_lighting_reopens_only_for_the_chosen_output_without_a_device_edit() -> Result<()> {
    for target in [Target::Dock, Target::Mouse] {
        let mut link = unsynapsed_engine::simulation::mock_with_inventory();
        let mut app = workspace(1, link.snapshot(false)?);
        let before = app.snap.editor(target);
        let mut after = before.clone();
        after.options.sleep_off = true;
        let edit = Edit {
            rate_due: None,
            pid: DOCK,
            target: app.edit_target(target),
            area: Section::Lights,
            before,
            after,
        };
        let pending = app.mouse_edit(&edit.job(&app.snap)?).unwrap();
        assert!(matches!(
            pending.edits.as_slice(),
            [Value::SleepLighting(true)]
        ));
        let mut book = Book::new();
        pending.owner.record(&mut book, pending.edits);
        let book: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
        let fresh = workspace(2, link.snapshot(false)?);
        for output in [Target::Dock, Target::Mouse] {
            let owner = fresh.owner_of(output).unwrap();
            let saved = fresh.restored_edit(&owner, Section::Lights, &book);
            if output != target {
                assert!(saved.is_none());
                continue;
            }
            let restored = saved.unwrap();
            let timer = restored.before.sleep;
            let Job::Edit(_, _, Section::Lights, p, f) = restored.job(&fresh.snap)? else {
                panic!()
            };
            assert!(f.sleep_off && p.options.sleep_off);
            assert_eq!(p.sleep, timer);
            assert!(!f.sleep && !f.idle && !f.display && !f.dim && f.zones == 0);
            assert!(
                !reviewed_lighting(&p, true)
                    .iter()
                    .any(|v| matches!(v, Value::SleepLighting(_)))
            );
        }
    }
    Ok(())
}

#[test]
fn dedicated_dock_battery_recovers_the_live_effect_without_the_mouse_profile() -> Result<()> {
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    let mut app = workspace(1, link.snapshot(false)?);
    let before = app.snap.editor(Target::Dock);
    let mut after = before.clone();
    after.lights.get_mut(&DOCK_ZONE).unwrap().effect = 7;
    let edit = Edit {
        rate_due: None,
        pid: DOCK,
        target: app.edit_target(Target::Dock),
        area: Section::Lights,
        before,
        after,
    };
    let mut book = Book::new();
    let pending = app.mouse_edit(&edit.job(&app.snap)?).unwrap();
    pending.owner.record(&mut book, pending.edits);
    let book: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    let fresh = workspace(2, link.snapshot(false)?);
    let dock = fresh.owner_of(Target::Dock).unwrap();
    let resumed = fresh.restored_edit(&dock, Section::Lights, &book).unwrap();
    assert_eq!(resumed.after.lights[&DOCK_ZONE].effect, 7);
    assert_eq!(
        resumed.after.lights[&DOCK_ZONE].level,
        resumed.before.lights[&DOCK_ZONE].level
    );
    let mouse = fresh.owner_of(Target::Mouse).unwrap();
    assert!(
        fresh
            .restored_edit(&mouse, Section::Lights, &book)
            .is_none()
    );
    Ok(())
}

#[test]
fn two_pcs_can_restore_different_brightness_without_overwriting_color_or_other_zones() -> Result<()>
{
    let mut link = unsynapsed_engine::simulation::mock_with_inventory();
    let mut app = workspace(1, link.snapshot(false)?);
    let mut a = Book::new();
    let mut b = Book::new();
    for (index, book, level) in [(1, &mut a, 10), (2, &mut b, 45)] {
        let before = app.snap.editor(Target::Dock);
        let mut after = before.clone();
        after.lights.get_mut(&DOCK_ZONE).unwrap().level = level;
        let edit = Edit {
            rate_due: None,
            pid: DOCK,
            target: app.edit_target(Target::Dock),
            area: Section::Lights,
            before,
            after,
        };
        let job = edit.job(&app.snap)?;
        let pending = app.mouse_edit(&job).unwrap();
        assert_eq!(pending.edits.len(), 1);
        apply(job, &mut link)?;
        let next = link.snapshot(false)?;
        assert_eq!(next.profile.lights[&DOCK_ZONE].level, level);
        pending.owner.record(book, pending.edits);
        app = workspace(index + 1, next);
    }
    let before = app.snap.editor(Target::Dock);
    let mut after = before.clone();
    let color = after.lights.get_mut(&DOCK_ZONE).unwrap();
    color.effect = 1;
    color.rgb = [0, 20, 255];
    let edit = Edit {
        rate_due: None,
        pid: DOCK,
        target: app.edit_target(Target::Dock),
        area: Section::Lights,
        before,
        after,
    };
    apply(edit.job(&app.snap)?, &mut link)?;
    for (index, book, level) in [(4, a, 10), (5, b, 45)] {
        let book: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
        let fresh = workspace(index, link.snapshot(false)?);
        let owner = fresh.owner_of(Target::Dock).unwrap();
        let before = fresh.snap.editor(Target::Mouse);
        let edit = fresh.restored_edit(&owner, Section::Lights, &book).unwrap();
        apply(edit.job(&fresh.snap)?, &mut link)?;
        let next = link.snapshot(false)?;
        let actual = next.profile.lights[&DOCK_ZONE];
        assert_eq!(
            (actual.level, actual.effect, actual.rgb),
            (level, 1, [0, 20, 255])
        );
        assert_eq!(next.editor(Target::Mouse), before);
        let mut wake = workspace(index + 10, next);
        let new_owner = wake.owner_of(Target::Dock).unwrap();
        assert!(
            wake.restored_edit(&new_owner, Section::Lights, &book)
                .is_none()
        );
        assert!(wake.restored_edit(&owner, Section::Lights, &book).is_none());
        wake.hardware.lighting_disabled = true;
        wake.snap.profile.lights.get_mut(&DOCK_ZONE).unwrap().level = 90;
        assert!(
            wake.restored_edit(&new_owner, Section::Lights, &book)
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn scope_preserves_deliberate_edits_while_import_replacement_and_unknown_slots_do_not_authorize_writes()
-> Result<()> {
    let slot = Slot {
        id: 2,
        label: "Profile".into(),
        identity: Some([9; 16]),
    };
    let mut app = workspace(
        1,
        Snapshot {
            slot: 2,
            named_slot: Some(slot.clone()),
            hz: Some(1000),
            stored_hz: Some(1000),
            ..Default::default()
        },
    );
    let mut saved = app.snap.editor(Target::Mouse);
    saved.name = "Games".into();
    saved.sleep = 600;
    saved.low = 20;
    saved.hz = 8000;
    saved.mode = 1;
    saved.options.dim = false;
    saved.lights.insert(
        4,
        Light {
            level: 10,
            ..Light::default()
        },
    );
    app.library.profiles.push(saved.clone());
    app.library.onboard.insert(2, saved.name.clone());
    app.library.stored_slots.insert(2, slot.clone());
    app.show_device_settings();
    let owner = app.owner_of(Target::Mouse).unwrap();
    assert_eq!(owner.name.as_deref(), Some("Games"));
    let mut book = Book::new();
    assert!(app.restored_edit(&owner, Section::Power, &book).is_none());
    owner.record(
        &mut book,
        vec![
            Value::Threshold(15),
            Value::Rate(8000),
            Value::Wheel(1),
            Value::Level(4, false, 10),
            Value::Dimming(false, 1),
        ],
    );
    owner.record(&mut book, vec![Value::Threshold(20)]);
    let book: Book = serde_json::from_slice(&serde_json::to_vec(&book)?)?;
    assert_eq!(owner.read(&book).unwrap().len(), 5);
    let Job::Edit(_, target, _, power, fields) = app
        .restored_edit(&owner, Section::Power, &book)
        .unwrap()
        .job(&app.snap)?
    else {
        panic!()
    };
    assert!(!fields.sleep && fields.low && !fields.cap);
    assert_eq!((power.sleep, power.low), (app.snap.profile.sleep, 20));
    assert_eq!(target, EditTarget::Stored(slot));
    let Job::Edit(_, _, _, sensor, f) = app
        .restored_edit(&owner, Section::Sensor, &book)
        .unwrap()
        .job(&app.snap)?
    else {
        panic!()
    };
    assert!(f.rate && !f.dpi && !f.policy);
    assert_eq!(f.stored_hz, Some(1000));
    assert_eq!(sensor.hz, 8000);
    app.library.profiles[0].low = 10;
    assert!(app.restored_edit(&owner, Section::Power, &book).is_none());
    app.snap.native_dim = Some((true, 1));
    app.snap.profile.lights.insert(
        4,
        Light {
            level: 90,
            ..Light::default()
        },
    );
    app.snap.stored_lights = app.snap.profile.lights.clone();
    let Job::Edit(_, _, _, p, f) = app
        .restored_edit(&owner, Section::Lights, &book)
        .unwrap()
        .job(&app.snap)?
    else {
        panic!()
    };
    assert!(!p.options.dim && f.dim);
    assert_eq!(f.zones, 1 << 4);
    app.snap.named_slot.as_mut().unwrap().identity = Some([5; 16]);
    assert!(app.restored_edit(&owner, Section::Sensor, &book).is_none());
    let replacement = app.owner_of(Target::Mouse).unwrap();
    assert!(replacement.read(&book).is_none());
    Ok(())
}

#[test]
fn an_erased_named_bank_cannot_authorize_replay_on_another_arrival() {
    for blank in [0, u8::MAX] {
        let slot = Slot {
            id: 2,
            label: "Games".into(),
            identity: Some([blank; 16]),
        };
        let current = |epoch| {
            workspace(
                epoch,
                Snapshot {
                    slot: 2,
                    named_slot: Some(slot.clone()),
                    profile: Profile {
                        low: 5,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )
        };
        let original = current(1);
        let owner = original.owner_of(Target::Mouse).unwrap();
        // An older build may already have recorded this value.
        let legacy = vec![Saved {
            key: owner.key(),
            edits: vec![Value::Threshold(20)],
        }];
        let replacement = current(2);
        let active = replacement.owner_of(Target::Mouse).unwrap();
        assert!(
            replacement
                .restored_edit(&active, Section::Power, &legacy)
                .is_none()
        );
        let mut book = Book::new();
        owner.record(&mut book, vec![Value::Threshold(20)]);
        assert!(book.is_empty());
    }
}

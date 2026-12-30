//! A queued mouse change and its final snapshot must refer to the same edit.
use super::*;
use crate::worker::KeyRead;

fn threshold(app: &mut App, ctx: &Context, script: &Script) -> RequestId {
    app.page = Screen::Power;
    app.hardware.connected = vec![DOCK];
    app.hardware.paired_routes.insert(DOCK);
    app.hardware.inventory_current = true;
    let old = app.p.clone();
    app.p.low = 20;
    app.queue_edit(Section::Power, old);
    app.flush_edits(ctx);
    let Some((id, Job::Edit(_, _, Section::Power, _, fields), _)) = script.next_request() else {
        panic!("expected one power edit");
    };
    assert!(fields.low);
    id
}

#[test]
fn a_dedicated_profile_preview_expires_when_the_receiver_child_changes() {
    for while_reading in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&Context::default(), &dir);
            app.hardware.connected = vec![DOCK];
            app.hardware.paired_routes.insert(DOCK);
            app.hardware.inventory_current = true;
            app.hardware
                .receiver_slots
                .insert(DOCK, receiver(DONGLE, true));
            app.review_changed_mouse("Private name", 1);
            let Some((id, Job::ReviewOnboard(request), _)) = script.next_request() else {
                panic!("expected a scripted profile review")
            };
            let preview = unsynapsed_engine::simulation::mock_with_inventory()
                .review_onboard(*request)
                .unwrap();
            let replace = |app: &mut App| {
                app.hardware
                    .receiver_slots
                    .insert(DOCK, receiver(DONGLE, false));
                app.recheck_device_context();
                app.hardware
                    .receiver_slots
                    .insert(DOCK, receiver(DONGLE, true));
            };
            if while_reading {
                replace(&mut app);
            }
            script.deliver(Some(id), Reply::OnboardReview(Box::new(preview)));
            app.replies();
            if !while_reading {
                assert!(app.onboard.is_some() && app.msg.starts_with("Review the destination"));
                replace(&mut app);
            }
            assert!(app.onboard.is_none());
            assert!(app.pending.is_none() && script.next_request().is_none());
        });
    }
}

#[test]
fn only_the_reviewed_receiver_child_can_gain_an_onboard_profile_link() {
    for replaced in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&Context::default(), &dir);
            app.hardware.connected = vec![DOCK];
            app.hardware.paired_routes.insert(DOCK);
            app.hardware.inventory_current = true;
            app.hardware
                .receiver_slots
                .insert(DOCK, receiver(DONGLE, true));
            let mut link = unsynapsed_engine::simulation::mock_with_inventory();
            let review = link
                .review_onboard(crate::device::OnboardRequest {
                    profile: app.library.profiles[0].clone(),
                    slot: 2,
                    cycle: false,
                    expected: None,
                    macros: Vec::new(),
                })
                .unwrap();
            let original = app.library.clone();
            app.send(Job::StoreOnboard(Box::new(review)));
            let Some((id, Job::StoreOnboard(mut plan), _)) = script.next_request() else {
                panic!("expected a scripted slot transfer")
            };
            plan.key = Some(Slot::named(2, "Private name"));
            script.deliver(None, Reply::OnboardStored(plan.clone()));
            app.replies();
            assert_eq!(app.library, original);
            assert!(app.pending.is_some());
            if replaced {
                app.hardware
                    .receiver_slots
                    .insert(DOCK, receiver(DONGLE, false));
                app.recheck_device_context();
                app.hardware
                    .receiver_slots
                    .insert(DOCK, receiver(DONGLE, true));
            }
            script.deliver(Some(id), Reply::OnboardStored(plan));
            app.replies();
            if replaced {
                assert!(!app.library.onboard.contains_key(&2));
                assert_eq!(app.library, original);
                assert!(!app.msg.starts_with("Saving and verifying"));
            } else {
                assert_eq!(app.library.onboard[&2], "Private name");
            }
            assert!(app.pending.is_none() && script.next_request().is_none());
        });
    }
}

#[test]
fn only_a_verified_edit_can_be_remembered_for_reconnect() {
    let ctx = Context::default();
    for result in [
        SaveResult::Matched,
        SaveResult::Different(Difference::Threshold(20, 5)),
        SaveResult::Unconfirmed,
    ] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            let id = threshold(&mut app, &ctx, &script);
            let mut snap = app.snap.clone();
            snap.save = Some(result);
            snap.profile.low = if result.verified() { 20 } else { 5 };
            let message = result.message().unwrap_or("Setting updated and verified");
            let suffix = "Automatic polling stopped. Check the original profile's rate.";
            script.deliver(
                Some(id),
                Reply::Updated(
                    Box::new(snap),
                    format!("{message} {suffix}"),
                    None,
                    KeyRead::Unchanged,
                ),
            );
            app.replies();
            let summary = app.last_save_summary(DOCK, Some(Target::Mouse)).unwrap();
            assert!(summary.starts_with("Saved on this computer\n"), "{summary}");
            assert!(app.msg.contains(suffix));
            assert_eq!(app.msg.matches(suffix).count(), 1);
            assert_eq!(app.mouse_review().is_some(), result.failed());
            assert_eq!(app.mouse_settings().is_empty(), result.failed());
            assert!(app.snap.save.is_none());
            if let SaveResult::Different(_) = result {
                assert!(summary.contains("Requested 20% · Device reported 5%"));
            }
            if result.failed() {
                assert!(!app.msg.contains("verified"));
                assert_eq!(app.desk.message.as_deref(), Some(app.msg.as_str()));
            }
            assert!(script.next_request().is_none());
        });
    }
}

#[test]
fn a_replaced_slot_plate_or_child_retires_the_wait_without_accepting_the_reply() {
    enum Replaced {
        Slot,
        Plate,
        Child,
    }
    let ctx = Context::default();
    for changed in [Replaced::Slot, Replaced::Plate, Replaced::Child] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            app.hardware
                .receiver_slots
                .insert(DOCK, receiver(DONGLE, true));
            let id = threshold(&mut app, &ctx, &script);
            let mut snap = app.snap.clone();
            let old = snap.profile.low;
            snap.save = Some(SaveResult::Matched);
            snap.profile.low = 20;
            match changed {
                Replaced::Slot => snap.slot = 2,
                Replaced::Plate => {
                    app.hardware.plates.insert(DOCK, 6);
                    assert!(app.recheck_saves());
                    app.hardware.plates.remove(&DOCK);
                }
                Replaced::Child => {
                    app.hardware
                        .receiver_slots
                        .insert(DOCK, receiver(DONGLE, false));
                    app.recheck_device_context();
                    app.hardware
                        .receiver_slots
                        .insert(DOCK, receiver(DONGLE, true));
                }
            }
            script.deliver(
                Some(id),
                Reply::Updated(
                    Box::new(snap),
                    "Setting updated and verified".into(),
                    None,
                    KeyRead::Unchanged,
                ),
            );
            app.replies();
            assert_eq!(app.snap.profile.low, old);
            assert_eq!(
                app.msg,
                "The device or profile changed. Read controls again."
            );
            assert!(app.mouse_settings().is_empty());
            assert!(app.last_save_summary(DOCK, Some(Target::Mouse)).is_none());
            assert!(script.next_request().is_none());
        });
    }
}

#[test]
fn a_macro_upload_prompt_expires_with_the_reviewed_receiver_child() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let (mut app, script) = mouse(&Context::default(), &dir);
        app.hardware.connected = vec![DOCK];
        app.hardware.paired_routes.insert(DOCK);
        app.hardware.inventory_current = true;
        app.hardware
            .receiver_slots
            .insert(DOCK, receiver(DONGLE, true));
        let old = app.library.clone();
        let mut next = old.profiles[0].clone();
        next.name = "Second".into();
        next.maps.insert(
            52,
            Binding {
                value: 0,
                ..Binding::new(ActionKind::MacroRepeat)
            },
        );
        next.macro_names.insert(52, "Tap".into());
        app.library.macros.push(Sequence {
            name: "Tap".into(),
            steps: vec![Step::Down(4), Step::Up(4)],
        });
        app.library.profiles.push(next);
        app.library.save(route(DOCK).model, &old).unwrap();
        app.activate_mouse("Second");
        let Some((id, Job::Activate(ticket, false), _)) = script.next_request() else {
            panic!("expected a scripted activation")
        };
        assert_eq!(ticket.macros.len(), 1);
        script.deliver(Some(id), Reply::ActivationUpload(ticket));
        app.replies();
        assert!(matches!(app.confirmation, Some(Job::Activate(_, true))));
        app.hardware
            .receiver_slots
            .insert(DOCK, receiver(DONGLE, false));
        app.recheck_device_context();
        app.hardware
            .receiver_slots
            .insert(DOCK, receiver(DONGLE, true));
        assert!(app.confirmation.is_none());
        assert_ne!(app.msg, "Waiting for device…");
        assert!(app.active_profiles().is_empty());
        assert!(app.pending.is_none() && script.next_request().is_none());
    });
}

#[test]
fn a_disputed_local_activation_cannot_select_a_profile_or_run_its_settings() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let (mut app, script) = mouse(&ctx, &dir);
        let old = app.library.clone();
        let mut next = old.profiles[0].clone();
        next.name = "Second".into();
        next.stages[0] = [1200, 1200];
        next.active = 0;
        app.library.profiles.push(next);
        app.library.save(route(DOCK).model, &old).unwrap();
        app.activate_mouse("Second");
        let Some((id, Job::Activate(ticket, false), _)) = script.next_request() else {
            panic!("expected an activation")
        };
        let mut snap = app.snap.clone();
        snap.dpi = [800, 800];
        snap.save = Some(SaveResult::Different(Difference::Dpi(
            [1200, 1200],
            snap.dpi,
        )));
        script.deliver(
            Some(id),
            Reply::Activated(ticket, Box::new(snap), KeyRead::Unchanged),
        );
        app.replies();
        assert!(!app.live_mouse());
        assert!(
            app.msg
                .contains("Requested 1200 DPI · Device reported 800 DPI")
        );
        assert_eq!(app.library.selected, old.selected);
        assert!(app.active_profiles().is_empty());
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_mouse_mismatch_exposes_one_fresh_read_in_every_language() {
    let ctx = Context::default();
    style::configure(&ctx);
    ctx.global_style_mut(|s| s.animation_time = 0.);
    let initial = Language::current();
    for &language in Language::ALL {
        language.activate();
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            let id = threshold(&mut app, &ctx, &script);
            let mut snap = app.snap.clone();
            snap.save = Some(SaveResult::Different(Difference::Threshold(20, 5)));
            script.deliver(
                Some(id),
                Reply::Updated(
                    Box::new(snap),
                    "The device reported a different value.".into(),
                    None,
                    KeyRead::Unchanged,
                ),
            );
            app.replies();
            assert!(app.mouse_review().is_some());
            // The menu can open over the dashboard if the device was
            // selected from the tray. The failure still owns both actions.
            let mut frame = |events| {
                offscreen_frame(
                    &ctx,
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 330.))),
                        events,
                        ..Default::default()
                    },
                    |ui| app.info_dialog(ui.ctx()),
                )
            };
            for _ in 0..3 {
                frame(vec![]);
            }
            let (mut read, mut copy, mut comparison) = (None, false, false);
            for clipped in frame(vec![]).shapes {
                if let Shape::Text(t) = clipped.shape {
                    let text = t.galley.text();
                    let rect = t.visual_bounding_rect();
                    if text == tr("Read controls") {
                        read = Some(rect.center());
                    }
                    if text == tr("Copy device report") {
                        copy = true;
                    }
                    if text.contains("20%") && text.contains("5%") {
                        comparison = true;
                    }
                    assert!(
                        clipped.clip_rect.expand(2.).contains_rect(rect),
                        "{language:?} {text}: {rect:?} clipped by {:?}",
                        clipped.clip_rect
                    );
                }
            }
            assert!(comparison && copy, "{language:?}");
            assert!(script.next_request().is_none());
            let pos = read.expect("missing Read controls button");
            for pressed in [true, false] {
                frame(vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            assert!(
                matches!(script.next_request(), Some((_, Job::ReadKeys(DOCK, _), _))),
                "{language:?}"
            );
            assert!(script.next_request().is_none());
            assert!(app.desk.message.is_none());
        });
    }
    initial.activate();
}

#[test]
fn a_late_mouse_failure_cannot_clear_a_replacement_units_polling_or_message() {
    let ctx = Context::default();
    for failure in [
        Reply::RateStopped("Old receiver".into()),
        Reply::WriteFailed("Old receiver".into()),
        Reply::Error("Old receiver".into()),
    ] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            let slot = app.current_mouse_slot().unwrap();
            let mut profile = app.snap.editor(Target::Mouse);
            profile.hz = 500;
            app.send(Job::Edit(
                DOCK,
                crate::device::EditTarget::Stored(slot),
                Section::Sensor,
                Box::new(profile),
                crate::device::Fields {
                    rate: true,
                    stored_hz: app.snap.stored_hz,
                    ..Default::default()
                },
            ));
            let (id, Job::Edit(..), _) = script.next_request().unwrap() else {
                panic!("expected one rate edit")
            };
            app.hardware
                .arrivals
                .insert(DOCK, Unit::new(DOCK, b"other receiver", 12));
            app.snap.hz = Some(500);
            app.snap.profile.smart = true;
            app.snap.profile.eco = true;
            app.snap.cap_threshold = Some(10);
            app.msg = "Replacement mouse".into();
            app.hardware.message = "Replacement controls".into();
            script.deliver(Some(id), failure);
            app.replies();
            assert!(app.pending.is_none());
            assert!(app.mouse_settings().is_empty());
            assert_eq!(app.snap.hz, Some(500));
            assert!(app.snap.profile.smart && app.snap.profile.eco);
            assert_eq!(app.snap.cap_threshold, Some(10));
            assert_eq!(app.msg, "Replacement mouse");
            assert_eq!(app.hardware.message, "Replacement controls");
            assert!(app.desk.message.is_none());
            assert!(app.last_save_summary(DOCK, Some(Target::Mouse)).is_none());
            assert!(script.next_request().is_none());
        });
    }
}

//! Exercise saves and explicit retries through the desktop queues. The
//! fixtures never open a device or run a local playback session.
use super::*;
use crate::worker::script::Script;
mod dedicated;

fn receiver(pid: u16, first: bool) -> crate::pairing::Inventory {
    let [hi, lo] = pid.to_be_bytes();
    let mut dock = unsynapsed_engine::simulation::dock(if first {
        [2, 1, hi, lo, 0, 255, 255]
    } else {
        [2, 0, 255, 255, 1, hi, lo]
    });
    let directory = crate::pairing::Inventory::read(&mut dock).unwrap();
    assert_eq!(directory.awake_slot(pid), Some((usize::from(!first), 2)));
    directory
}

#[test]
fn wheel_and_oled_replies_cannot_repopulate_a_replacement_editor() {
    for (pid, job) in [
        (NAGA_V2, Job::Wheel(NAGA_V2, None)),
        (
            0x02b3,
            Job::Oled(Box::new(crate::catalog::oled::Request::read(0x02b3, None))),
        ),
    ] {
        let (mut app, script) = App::scripted(&Context::default());
        let dir = tempfile::tempdir().unwrap();
        app.test_desktop(&dir);
        let unit = Unit::new(pid, b"same port", 1);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        app.hardware.inventory_current = true;
        app.open_product(pid);
        app.send(job);
        let Some((id, sent, Some(arrival))) = script.next_request() else {
            panic!("missing scoped editor request");
        };
        assert_eq!(arrival, unit);
        app.hardware
            .arrivals
            .insert(pid, Unit::new(pid, b"same port", 2));
        app.hardware.message = "New device".into();
        let reply = match sent {
            Job::Wheel(..) => Reply::Wheel(pid, Err("old device".into()), false, Some(pid)),
            Job::Oled(r) => {
                app.hardware.oled_progress = Some(r.progress);
                app.hardware.oled_profile = Some((pid, "Old".into()));
                Reply::Oled(pid, true, Err("old device".into()))
            }
            _ => panic!("different editor"),
        };
        script.deliver(Some(id), reply);
        app.replies();
        assert!(app.pending.is_none());
        assert!(app.wheel_monitor.is_none());
        assert!(app.hardware.oled_profile.is_none() && app.hardware.oled_progress.is_none());
        assert_eq!(app.hardware.message, "New device");
    }
}

#[test]
fn stale_catalog_completions_retire_only_the_original_waiting_message() {
    use crate::catalog::polling::{Rule, Status};
    let pid = 0x006e;
    let rule = Rule {
        pid,
        desktop: 1000,
        fullscreen: 500,
    };
    let status = Status {
        rule,
        slot: 0,
        rate: Some(1000),
        live_selector: true,
    };
    for replacement in [None, Some("New mouse")] {
        for (pid, job, reply) in [
            (
                NAGA_V2,
                Job::Wheel(NAGA_V2, None),
                Reply::Wheel(NAGA_V2, Err("Old wheel".into()), false, None),
            ),
            (
                pid,
                Job::Polling(rule, None),
                Reply::Error("The device reconnected. Read the settings again.".into()),
            ),
            (
                pid,
                Job::ReviseRate(
                    status,
                    Rule {
                        desktop: 500,
                        ..rule
                    },
                ),
                Reply::Polling(pid, vec![], "Old rate failure".into()),
            ),
        ] {
            let (mut app, script) = App::scripted(&Context::default());
            app.hardware.select(pid);
            app.hardware.connected.push(pid);
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"device", 1));
            app.send(job);
            let (id, _, _) = script.next_request().unwrap();
            app.hardware
                .arrivals
                .insert(pid, Unit::new(pid, b"device", 2));
            app.msg = "New overview".into();
            if let Some(message) = replacement {
                app.hardware.message = message.into();
            }
            script.deliver(Some(id), reply);
            app.replies();

            assert!(app.pending.is_none() && script.next_request().is_none());
            assert!(app.last_save_summary(pid, None).is_none());
            assert_eq!(app.msg, "New overview");
            assert_eq!(
                app.hardware.message,
                replacement.unwrap_or("The device or profile changed. Read controls again.")
            );
        }
    }
}

#[test]
fn only_the_reviewed_catalog_unit_can_gain_an_onboard_profile_link() {
    use crate::catalog::onboard::{Request, Response};
    use unsynapsed_engine::simulation::{
        mock_with_inventory, with_control_links, with_library_root,
    };
    for replaced in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let (mut app, script) = App::scripted(&Context::default());
            app.test_desktop(&dir);
            let pid = NAGA_V2;
            let unit = Unit::new(pid, b"catalog", 1);
            app.hardware.connected.push(pid);
            app.hardware.arrivals.insert(pid, unit);
            app.hardware.inventory_current = true;
            app.open_product(pid);
            let profiles = app.library.products.entry(pid).or_default();
            let name = profiles.selected.clone();
            profiles.entries.get_mut(&name).unwrap()[0].insert(
                "ScrollButton".into(),
                crate::product::Assignment {
                    binding: Binding::default(),
                    name: None,
                },
            );
            app.library
                .save(route(app.pid).model, &Library::default())
                .unwrap();
            let original = app.library.clone();
            let source =
                product_page::memory::named_source(&app.library, &PRODUCTS[&pid], &name).unwrap();
            let mut mock = mock_with_inventory();
            mock.pid = pid;
            let result = with_control_links(vec![mock], || {
                crate::catalog::Session::default().memory(
                    &Default::default(),
                    Request::Review(Box::new(source), 1, false),
                )
            })
            .unwrap();
            let Response::Preview(plan) = result else {
                panic!("expected a mock preview")
            };
            app.send(Job::Memory(Request::Store(plan)));
            let Some((id, Job::Memory(Request::Store(plan)), _)) = script.next_request() else {
                panic!("expected a scripted slot transfer")
            };
            script.deliver(
                None,
                Reply::Memory(
                    pid,
                    Ok(Response::Stored {
                        inventory: plan.inventory.clone(),
                        name: name.clone(),
                        slot: 1,
                        keymap: None,
                        partial: false,
                    }),
                ),
            );
            app.replies();
            assert_eq!(app.library, original);
            assert!(app.pending.is_some());
            if replaced {
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"catalog", 2));
                app.recheck_device_context();
                app.hardware.arrivals.insert(pid, unit);
            }
            script.deliver(
                Some(id),
                Reply::Memory(
                    pid,
                    Ok(Response::Stored {
                        inventory: plan.inventory,
                        name: name.clone(),
                        slot: 1,
                        keymap: None,
                        partial: false,
                    }),
                ),
            );
            app.replies();
            if replaced {
                assert!(app.library.products[&pid].onboard.is_empty());
                assert_eq!(app.library, original);
                assert_ne!(app.hardware.message, "Waiting for the device…");
            } else {
                assert_eq!(app.library.products[&pid].onboard[&1], name);
            }
            assert!(app.pending.is_none() && script.next_request().is_none());
        });
    }
}

#[test]
fn a_catalog_button_reply_cannot_repopulate_a_replaced_receiver_child() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let (mut app, script) = App::scripted(&Context::default());
        app.test_desktop(&dir);
        let pid = 0xea;
        let unit = Unit::new(DOCK, b"receiver", 1);
        app.hardware.refresh(
            Ok(crate::worker::Inventory {
                usb: vec![DOCK],
                arrivals: [(DOCK, unit)].into(),
                radios: [(pid, DOCK)].into(),
                receiver_slots: [(DOCK, receiver(pid, true))].into(),
                ..Default::default()
            }),
            false,
        );
        app.open_product(pid);
        app.hardware.select(pid);
        app.catalog_slot(pid, 1, Some(Slot::named(1, "Default")));
        app.hardware.started(pid);
        app.hardware.received(pid, Ok(vec![]));
        let target = buttons::Target {
            pid,
            id: 4,
            shift: false,
        };
        let old = [2, 2, 0, 30, 0, 0, 0];
        let next = [2, 2, 0, 31, 0, 0, 0];
        for write in [false, true] {
            let edit = write.then(|| buttons::Edit {
                old,
                binding: Binding::from_report(&next).unwrap(),
                sequence: None,
                upload: None,
                profile: "Default".into(),
                overlay: None,
            });
            app.send_catalog_button(Job::Button(target, edit, None));
            let Some((id, Job::Button(..), Some(arrival))) = script.next_request() else {
                panic!("expected button request")
            };
            assert_eq!(arrival, unit);
            app.hardware
                .receiver_slots
                .insert(DOCK, receiver(pid, false));
            app.recheck_device_context();
            app.hardware
                .receiver_slots
                .insert(DOCK, receiver(pid, true));
            script.deliver(Some(id), Reply::Button(target, Ok(next), write, None));
            app.replies();
            assert!(!app.product.current_button(target, next));
            assert!(app.last_save_summary(pid, None).is_none());
            assert_eq!(
                app.hardware.message,
                "The device or profile changed. Read controls again."
            );
            assert!(app.pending.is_none());
        }
        app.send_catalog_button(Job::Button(target, None, None));
        let (id, _, _) = script.next_request().unwrap();
        script.deliver(Some(id), Reply::Button(target, Ok(old), false, None));
        app.replies();
        assert!(app.product.current_button(target, old));
        assert!(app.last_save_summary(pid, None).is_none());
        app.hardware
            .receiver_slots
            .insert(DOCK, receiver(pid, false));
        app.recheck_device_context();
        assert!(!app.product.current_button(target, old));
        app.hardware
            .receiver_slots
            .insert(DOCK, receiver(pid, true));
        app.recheck_device_context();
        assert!(!app.product.current_button(target, old));
        assert!(script.next_request().is_none());
    });
}

fn editor(ctx: &Context, dir: &tempfile::TempDir) -> (App, Script, Change) {
    let (mut app, script) = App::scripted(ctx);
    app.test_desktop(dir);
    let pid = 0x0228;
    let c = Change {
        pid,
        control: Control::Brightness {
            tx: 31,
            extended: true,
            zone: 5,
        },
        previous: Value::Brightness(255),
        next: Value::Brightness(56),
    };
    app.hardware.connected.push(pid);
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"keyboard", 1));
    app.open_product(pid);
    app.catalog_slot(pid, 1, Some(Slot::named(1, "Private slot")));
    app.hardware.started(pid);
    app.hardware
        .received(pid, Ok(vec![(c.control, Ok(c.previous))]));
    (app, script, c)
}

fn submit(app: &mut App, script: &Script, c: Change) -> RequestId {
    app.send(Job::Change(c));
    let Some((id, Job::Change(actual), arrival)) = script.next_request() else {
        panic!("No edit submitted")
    };
    assert_eq!(
        (actual.pid, actual.control, actual.next),
        (c.pid, c.control, c.next)
    );
    assert_eq!(arrival, app.hardware.arrival(c.pid));
    id
}

#[test]
fn a_live_wheel_color_cannot_verify_a_slot_save() {
    let pid = 0x00b9;
    // The live GET can match the requested color even when the slot is
    // inaccessible. Only a verified addressed write can produce Stored.
    let readings = || {
        Ok(vec![(
            Control::Effect {
                tx: 0x1f,
                zone: 1,
                mask: 0x10b,
            },
            Ok(Value::Effect(1, [1, 2, 3])),
        )])
    };
    let mut event = crate::worker::Delivery {
        completed: None,
        status: None,
        write: Some(WriteEvidence::Sent),
        reply: Reply::UnverifiedLighting(pid, Some(1), readings()),
    };
    assert_eq!(
        Operation::Acknowledge.result(pid, &event),
        Some(Outcome::Acknowledged)
    );
    assert_eq!(Operation::StaticColor(1).result(pid, &event), None);
    event.reply = Reply::QuickLighting(pid, Some(1), readings());
    assert_eq!(
        Operation::StaticColor(1).result(pid, &event),
        Some(Outcome::Stored(1))
    );
    event.reply = Reply::UnverifiedLighting(pid, Some(1), Err("Connection lost".into()));
    event.write = None;
    assert_eq!(
        Operation::Acknowledge.result(pid, &event),
        Some(Outcome::Uncertain)
    );
}

#[test]
fn local_brightness_and_the_device_result_remain_distinct() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    let set = app
        .library
        .products
        .entry(PRODUCTS[&c.pid].model)
        .or_default();
    set.settings
        .entry(set.selected.clone())
        .or_default()
        .entry(c.pid)
        .or_default()
        .insert(crate::catalog::saved::setting_key(c.control), c.next);
    let edited = app.library.clone();
    for actual in [c.previous, c.next] {
        let id = submit(&mut app, &script, c);
        script.deliver(
            Some(id),
            Reply::Controls(c.pid, Ok(vec![(c.control, Ok(actual))])),
        );
        app.replies();
        let summary = app.last_save_summary(c.pid, None).unwrap();
        assert!(
            summary.contains("Saved on this computer") && summary.contains("22%"),
            "{summary}"
        );
        assert_eq!(summary.contains("Device confirmed"), actual == c.next);
        assert_eq!(summary.contains("100%"), actual == c.previous);
        assert!(!summary.contains("Private slot"));
        assert_eq!(app.hardware.readings[0].1, Ok(actual));
        assert!(app.library == edited);
        assert!(app.pending.is_none() && script.next_request().is_none());
    }
}

#[test]
fn two_distinct_thresholds_remain_visible_when_the_slider_shows_the_same_percentage() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (app, _, _) = editor(&ctx, &dir);
    let receipt = Receipt {
        scope: Scope::catalog(&app, 0xaa),
        outcome: Outcome::Different {
            control: Control::Threshold(31),
            requested: Value::Threshold(13),
            actual: Value::Threshold(14),
            saved_rate: None,
        },
        on_disk: true,
        since: Instant::now(),
    };
    let message = receipt.summary();
    assert!(
        message.contains("13/255") && message.contains("14/255"),
        "{message}"
    );
}

#[test]
fn recovery_read_or_a_device_error_never_confirms_an_edit() {
    use WriteEvidence::*;
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    let message = "USB timeout · no private text in the summary";
    for (evidence, expected) in [
        (None, Outcome::Uncertain),
        (Some(NotSent), Outcome::NotSent),
        (Some(Sent), Outcome::Unavailable),
        (
            Some(Different(c.previous)),
            Outcome::Different {
                control: c.control,
                requested: c.next,
                actual: c.previous,
                saved_rate: None,
            },
        ),
    ] {
        let id = submit(&mut app, &script, c);
        script.deliver_with(
            Some(id),
            Reply::Controls(c.pid, Err(message.into())),
            evidence,
        );
        app.replies();
        assert_eq!(app.saves.last.as_ref().unwrap().outcome, expected);
        assert!(
            !app.last_save_summary(c.pid, None)
                .unwrap()
                .contains("private")
        );
        assert_eq!(app.hardware.message, message);
        assert!(script.next_request().is_none());
    }
    let id = submit(&mut app, &script, c);
    script.deliver(
        Some(id),
        Reply::RefreshedAfterError(c.pid, vec![(c.control, Ok(c.next))], message.into()),
    );
    app.replies();
    assert_eq!(app.saves.last.as_ref().unwrap().outcome, Outcome::Uncertain);
    assert_eq!(app.hardware.message, message);
    assert_eq!(app.hardware.readings[0].1, Ok(c.next));
}

#[test]
fn old_panel_cannot_replace_a_new_keyboard_slot_or_profile() {
    let ctx = Context::default();
    for case in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, script, c) = editor(&ctx, &dir);
        let id = submit(&mut app, &script, c);
        let pid = c.pid;
        match case {
            0 => {
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"keyboard", 2));
            }
            1 => {
                app.hardware
                    .arrivals
                    .insert(pid, Unit::new(pid, b"second keyboard", 1));
            }
            2 => app.catalog_slot(pid, 2, Some(Slot::named(2, "Private slot"))),
            3 => app.catalog_slot(pid, 1, Some(Slot::named(1, "Replacement"))),
            4 => {
                app.library
                    .products
                    .entry(PRODUCTS[&pid].model)
                    .or_default()
                    .selected = "Other".into();
            }
            _ => {
                app.hardware.arrivals.remove(&pid);
            }
        }
        script.deliver(
            Some(id),
            Reply::Controls(pid, Ok(vec![(c.control, Ok(c.next))])),
        );
        app.replies();
        assert!(app.last_save_summary(pid, None).is_none(), "case {case}");
        assert!(
            app.hardware
                .readings
                .iter()
                .all(|(_, v, _)| *v != Ok(c.next)),
            "case {case}"
        );
        assert!(app.pending.is_none() && script.next_request().is_none());
    }
}

#[test]
fn headerless_backlight_needs_an_identified_unit_bank_and_exact_readback() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _, c) = editor(&ctx, &dir);
    app.catalog_slot(c.pid, 1, None);
    let scope = Scope::catalog(&app, c.pid);
    assert!(!scope.identified());
    let level = (c.control, Ok(c.next));
    let check = |rows| Operation::compare(&[c], &rows);
    assert!(scope.current_backlight(check(vec![level.clone()])));
    for rows in [
        vec![],
        vec![level.clone(), level.clone()],
        vec![(c.control, Err("timeout".into()))],
        vec![(c.control, Ok(c.previous))],
    ] {
        assert!(!scope.current_backlight(check(rows)));
    }
    assert!(!scope.current_backlight(Outcome::Stored(1)));
    for slot in [0, 6] {
        app.catalog_slot(c.pid, slot, None);
        assert!(!Scope::catalog(&app, c.pid).current_backlight(check(vec![level.clone()])));
    }
    app.catalog_slot(c.pid, 1, None);
    app.hardware.arrivals.remove(&c.pid);
    assert!(!Scope::catalog(&app, c.pid).current_backlight(check(vec![level])));
}

#[test]
fn a_multi_zone_save_needs_each_requested_value_in_the_fresh_panel() {
    let mut checked = 0;
    for p in PRODUCTS.values() {
        let edits = p
            .controls
            .iter()
            .filter(|c| matches!(c, Control::Brightness { .. } | Control::BladeBrightness))
            .map(|&control| Change {
                pid: p.pid,
                control,
                previous: Value::Brightness(255),
                next: Value::Brightness(56),
            })
            .collect::<Vec<_>>();
        if edits.is_empty() {
            continue;
        }
        let mut rows = edits
            .iter()
            .map(|c| (c.control, Ok(c.next)))
            .collect::<Readings>();
        assert!(
            matches!(Operation::compare(&edits, &rows), Outcome::Confirmed(_)),
            "{:04X}",
            p.pid
        );
        rows[0].1 = Err("Unsupported".into());
        assert_eq!(Operation::compare(&edits, &rows), Outcome::Unavailable);
        rows[0].1 = Ok(edits[0].previous);
        assert!(matches!(
            Operation::compare(&edits, &rows),
            Outcome::Different { .. }
        ));
        checked += 1;
    }
    assert!(checked > 100);
}

#[test]
fn app_only_playback_is_scoped_to_this_computer_and_profile() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    app.saved_locally(c.pid, true);
    let message = app.last_save_summary(c.pid, None).unwrap();
    assert!(message.contains("Keep UnSynapsed running"));
    assert!(app.last_save_summary(c.pid, Some(Target::Mouse)).is_none());
    assert!(app.last_save_summary(0xffff, None).is_none());
    app.library
        .products
        .entry(PRODUCTS[&c.pid].model)
        .or_default()
        .selected = "Other".into();
    assert!(app.last_save_summary(c.pid, None).is_none());
    assert!(script.next_request().is_none());
}

fn notice_frame(ctx: &Context, app: &mut App, events: Vec<Event>) -> FullOutput {
    crate::ui::offscreen_frame(
        ctx,
        RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(380., 350.))),
            ..Default::default()
        },
        |ui| app.save_notice(ui.ctx()),
    )
}

#[test]
fn a_mismatch_offers_one_explicit_read_and_never_repeats_the_write() {
    let ctx = Context::default();
    style::configure(&ctx);
    ctx.global_style_mut(|s| s.animation_time = 0.);
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    // Disabling short successful notifications must not hide a discrepancy.
    app.desk.hide_notices = true;
    let id = submit(&mut app, &script, c);
    script.deliver(
        Some(id),
        Reply::Controls(c.pid, Ok(vec![(c.control, Ok(c.previous))])),
    );
    app.replies();
    let lang = Language::current();
    let mut pos = None;
    for &language in Language::ALL {
        language.activate();
        for _ in 0..2 {
            notice_frame(&ctx, &mut app, vec![]);
        }
        let frame = notice_frame(&ctx, &mut app, vec![]);
        let mut summary = false;
        let mut read = None;
        for shape in frame.shapes {
            if let Shape::Text(t) = shape.shape {
                let txt = t.galley.text();
                let rect = t.visual_bounding_rect();
                assert!(
                    shape.clip_rect.expand(2.).contains_rect(rect),
                    "{language:?} {txt} {rect:?} clipped by {:?}",
                    shape.clip_rect
                );
                if txt == tr("Read controls") {
                    read = Some(rect.center());
                }
                if txt.contains("22%") && txt.contains("100%") {
                    summary = true;
                }
            }
        }
        assert!(summary && read.is_some(), "{language:?}");
        pos = read;
        assert!(script.next_request().is_none());
    }
    let pos = pos.unwrap();
    for pressed in [true, false] {
        notice_frame(
            &ctx,
            &mut app,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
    }
    lang.activate();
    let Some((id, Job::Inspect(pid), unit)) = script.next_request() else {
        panic!("expected the explicit retry")
    };
    assert_eq!(pid, c.pid);
    assert_eq!(unit, app.hardware.arrival(pid));
    script.deliver(
        Some(id),
        Reply::Controls(pid, Ok(vec![(c.control, Ok(c.previous))])),
    );
    app.replies();
    assert!(app.saves.last.is_none());
    assert!(script.next_request().is_none());
}

#[test]
fn a_success_is_quiet_when_notices_are_disabled_or_have_expired() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    let id = submit(&mut app, &script, c);
    script.deliver(
        Some(id),
        Reply::Controls(c.pid, Ok(vec![(c.control, Ok(c.next))])),
    );
    app.replies();
    for hidden in [true, false] {
        app.desk.hide_notices = hidden;
        if !hidden {
            app.saves.last.as_mut().unwrap().since -= Duration::from_secs(10);
        }
        for _ in 0..2 {
            assert!(
                notice_frame(&ctx, &mut app, vec![])
                    .shapes
                    .iter()
                    .all(|s| !matches!(s.shape, Shape::Text(_)))
            );
        }
    }
    assert!(app.last_save_summary(c.pid, None).is_some());
    assert!(script.next_request().is_none());
}

fn mouse(ctx: &Context, dir: &tempfile::TempDir) -> (App, Script) {
    let (mut app, script) = App::scripted(ctx);
    app.test_desktop(dir);
    app.pid = DOCK;
    app.online = true;
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"receiver", 11));
    app.snap = unsynapsed_engine::simulation::mock_with_inventory()
        .snapshot(false)
        .unwrap();
    app.library.onboard.insert(1, "Private name".into());
    app.library
        .stored_slots
        .insert(1, app.snap.active_key().unwrap());
    app.library.profiles.push(Profile {
        name: "Private name".into(),
        ..app.snap.editor(Target::Mouse)
    });
    app.show_device_settings();
    app.library
        .save(route(DOCK).model, &Library::default())
        .unwrap();
    (app, script)
}

#[test]
fn a_manual_mouse_switch_needs_the_same_dock_and_a_verified_slot() {
    use crate::ui::switching::{Origin, Selection};
    use crate::worker::profiles::{Active, Switched};
    let ctx = Context::default();
    for case in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            let previous = app.snap.active_key().unwrap();
            let slot = Slot {
                id: 2,
                identity: Some([42; 16]),
                label: "Private name".into(),
            };
            let previous_file = app.library.clone();
            app.library.onboard.insert(2, slot.label.clone());
            app.library.stored_slots.insert(2, slot.clone());
            app.library.save(route(DOCK).model, &previous_file).unwrap();
            app.begin_switch(Selection {
                model: WIRED,
                pid: DOCK,
                name: slot.label.clone(),
                slot: slot.clone(),
                from: Some(previous.clone()),
                origin: Origin::Manual,
            });
            let Some((id, Job::Switch(_), arrival)) = script.next_request() else {
                panic!("missing switch")
            };
            assert_eq!(arrival, app.hardware.arrival(DOCK));
            if case == 1 {
                app.switching.tray_request = Some(id);
            }
            let mut active = app.snap.clone();
            active.slot = 2;
            active.named_slot = Some(slot.clone());
            let mut result = Switched {
                overlay: None,
                previous,
                selected: slot,
                active: Active::Mouse(Box::new(active)),
                warning: None,
            };
            match case {
                1 => {
                    app.hardware
                        .arrivals
                        .insert(DOCK, Unit::new(DOCK, b"receiver", 12));
                }
                2 => result.selected.identity = Some([13; 16]),
                3 => result.warning = Some("Receiver was not confirmed".into()),
                4 | 5 => {
                    let Active::Mouse(snap) = &mut result.active else {
                        unreachable!()
                    };
                    if case == 4 {
                        snap.named_slot.as_mut().unwrap().identity = Some([13; 16]);
                    } else {
                        snap.slot = 1;
                    }
                }
                _ => {}
            }
            script.deliver(Some(id), Reply::Switched(Ok(result)));
            app.replies();
            assert!(!app.switching_busy());
            if case == 0 {
                assert!(app.desk.message.is_none(), "{:?}", app.desk.message);
            } else if case == 1 {
                assert!(app.switching.tray_request.is_none());
                assert_eq!(
                    app.desk.message.as_deref(),
                    Some("The device or profile changed. Read controls again.")
                );
            }
            assert!(app.pending.is_none() && script.next_request().is_none());
            assert_eq!(app.snap.slot, if matches!(case, 0 | 3) { 2 } else { 1 });
            let summary = app.last_save_summary(DOCK, Some(Target::Mouse));
            assert_eq!(
                summary.as_deref(),
                (case == 0).then_some("Onboard slot 2 is active.")
            );
            assert!(app.last_save_summary(DOCK, Some(Target::Dock)).is_none());
            assert!(app.last_save_summary(DOCK, None).is_none());
            if let Some(s) = app.snap.named_slot.as_mut() {
                s.identity = Some([13; 16]);
            }
            assert!(app.last_save_summary(DOCK, Some(Target::Mouse)).is_none());
        });
    }
}

#[test]
fn a_late_read_cannot_repopulate_a_replacement_unit() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, c) = editor(&ctx, &dir);
    app.send(Job::Inspect(c.pid));
    let Some((id, Job::Inspect(pid), _)) = script.next_request() else {
        panic!("expected a read")
    };
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"second keyboard", 17));
    app.hardware.readings = vec![(
        c.control,
        Ok(Value::Brightness(34)),
        Some(Value::Brightness(34)),
    )];
    app.hardware.message = "New keyboard".into();
    script.deliver(
        Some(id),
        Reply::Controls(pid, Ok(vec![(c.control, Ok(c.next))])),
    );
    app.replies();
    assert_eq!(app.hardware.readings[0].1, Ok(Value::Brightness(34)));
    assert_eq!(app.hardware.message, "New keyboard");
    assert!(!app.hardware.pending_read(pid));
    assert!(app.saves.last.is_none());
    assert!(script.next_request().is_none());
}

#[test]
fn named_edits_report_disk_and_device_results_independently() {
    let ctx = Context::default();
    for conflict in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let (mut app, script) = mouse(&ctx, &dir);
            let model = route(DOCK).model;
            let before = app.p.clone();
            assert_ne!(before.sleep, 420);
            if conflict {
                let mut external = app.library.clone();
                external.profiles[0].sleep = 480;
                external.save(model, &app.library).unwrap();
            }
            app.p.sleep = 420;
            app.queue_edit(Section::Power, before);
            app.flush_edits(&ctx);
            if conflict {
                assert_eq!(Library::load(model).unwrap().profiles[0].sleep, 480);
                assert!(app.desk.message.is_some());
                assert!(app.last_save_summary(DOCK, Some(Target::Mouse)).is_none());
                assert!(script.next_request().is_none());
                return;
            }
            let Some((id, Job::Edit(_, _, Section::Power, ..), _)) = script.next_request() else {
                panic!("expected one reviewed edit, got {:?}", app.desk.message)
            };
            assert_eq!(Library::load(model).unwrap().profiles[0].sleep, 420);
            script.deliver_with(
                Some(id),
                Reply::WriteFailed("Read timed out".into()),
                Some(WriteEvidence::NotSent),
            );
            app.replies();
            let summary = app.last_save_summary(DOCK, Some(Target::Mouse)).unwrap();
            assert_eq!(
                summary,
                "Saved on this computer\nThe requested change was not sent."
            );
            assert_eq!(app.desk.message, Some(format!("Read timed out\n{summary}")));
            assert!(script.next_request().is_none());
        });
    }
}

#[test]
fn a_duplicate_polling_row_does_not_authorize_saving_the_draft() {
    use crate::catalog::polling::{Rule, Status};
    let rule = Rule {
        pid: 0x0059,
        desktop: 1000,
        fullscreen: 4000,
    };
    let status = Status {
        rule,
        slot: 2,
        rate: Some(1000),
        live_selector: true,
    };
    assert!(polling_edit::confirmed_rule(&[status], 2, rule));
    assert!(!polling_edit::confirmed_rule(&[status, status], 2, rule));
    assert!(!polling_edit::confirmed_rule(&[status], 1, rule));
    assert!(!polling_edit::confirmed_rule(
        &[Status {
            rate: None,
            ..status
        }],
        2,
        rule
    ));
}

#[test]
fn missing_report_of_a_rule_change_without_a_set_cannot_claim_sent() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script, mut c) = editor(&ctx, &dir);
    c.control = Control::GameMode { live: false };
    c.previous = Value::GameOnly;
    c.next = Value::Toggle(false);
    use WriteEvidence::{NotSent, RuleStopped};
    for (result, evidence, expected) in [
        (
            Ok(vec![(c.control, Err("timeout".into()))]),
            NotSent,
            Outcome::NotSent,
        ),
        (Err("timeout".into()), NotSent, Outcome::NotSent),
        (
            Err("timeout".into()),
            RuleStopped { sent: false },
            Outcome::NotSent,
        ),
        (
            Err("timeout".into()),
            RuleStopped { sent: true },
            Outcome::Unavailable,
        ),
        (Ok(vec![(c.control, Ok(c.next))]), NotSent, Outcome::NoWrite),
    ] {
        let id = submit(&mut app, &script, c);
        script.deliver_with(Some(id), Reply::Controls(c.pid, result), Some(evidence));
        app.replies();
        assert_eq!(app.saves.last.as_ref().unwrap().outcome, expected);
        assert!(script.next_request().is_none());
    }
}

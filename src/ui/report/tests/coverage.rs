//! A failed foreground action replaces the previous reading. No endpoint,
//! preset, profile, macro or receiver child is copied from its payload.
use super::*;
use crate::catalog::{ble::pod::Destination, emote, levels, onboard::pod, sensitivity};
use crate::product::boss;
use crate::worker::script::Script;

const PRIVATE: &str = "private path · device status 5";

fn after_brightness_save(check: impl FnOnce(&mut App, &Script, u16, String)) {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let pid = 0x0228;
        let (mut app, script) = crate::ui::reconnect::workflows::editor(
            &context(),
            &dir,
            Unit::new(pid, b"keyboard", 1),
        );
        app.open_product(pid);
        app.catalog_slot(pid, 1, Some(Slot::named(1, PRIVATE)));
        let change = brightness(pid);
        app.hardware.started(pid);
        app.hardware
            .received(pid, Ok(vec![(change.control, Ok(change.previous))]));
        app.send(Job::Change(change));
        let Some((id, Job::Change(_), _)) = script.next_request() else {
            panic!("expected brightness change")
        };
        script.deliver(
            Some(id),
            Reply::Controls(pid, Ok(vec![(change.control, Ok(change.next))])),
        );
        app.replies();
        app.preview_device_report(Some(Device::Catalog(pid)));
        let saved = app.report.preview.take().unwrap();
        assert!(saved.text.contains("Write = matched readback"));
        assert!(saved.summary.unwrap().contains("22%"));

        check(&mut app, &script, pid, saved.text);
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_local_edit_does_not_replace_save_details_in_a_device_report() {
    after_brightness_save(|app, _, pid, text| {
        // A local playback change gets its own notice, never a hardware result.
        // The last device report can still be copied without the newer notice.
        app.saved_locally(pid, true);
        assert!(app.last_save_summary(pid, None).is_some());
        app.preview_device_report(Some(Device::Catalog(pid)));
        let reopened = app.report.preview.take().unwrap();
        assert_eq!(reopened.text, text);
        assert!(reopened.summary.is_none());
    });
}

#[test]
fn a_failed_reread_does_not_display_an_earlier_save_confirmation() {
    after_brightness_save(|app, script, pid, _| {
        app.send(Job::Inspect(pid));
        let Some((id, Job::Inspect(_), _)) = script.next_request() else {
            panic!("expected control inspection")
        };
        script.deliver(Some(id), Reply::Controls(pid, Err(PRIVATE.into())));
        app.replies();
        app.preview_device_report(Some(Device::Catalog(pid)));
        let failed = app.report.preview.as_ref().unwrap();
        assert!(
            failed
                .text
                .contains("Operation = read controls\nResult = failed")
        );
        assert!(!failed.text.contains(PRIVATE));
        assert!(failed.summary.is_none(), "{:?}", failed.summary);
    });
}

#[test]
fn a_failed_product_action_cannot_inherit_a_successful_inspection() {
    let mut app = App::workspace(&context());
    let audio = 0x0567;
    let flow = levels::Flow::Playback;
    for (pid, job, reply, expected) in [
        (
            audio,
            Job::SystemAudio(levels::Request {
                pid: audio,
                flow,
                edit: None,
            }),
            Reply::SystemAudio(audio, flow, Err(PRIVATE.into())),
            "system audio",
        ),
        (
            audio,
            Job::SampleRate(
                levels::rates::Request {
                    pid: audio,
                    edit: None,
                },
                Some(PRIVATE.into()),
            ),
            Reply::SampleRate(audio, Some(PRIVATE.into()), Err(PRIVATE.into())),
            "audio sample rate",
        ),
        (
            audio,
            Job::MicSource(levels::outputs::routing::MicRequest {
                pid: audio,
                select: None,
            }),
            Reply::MicSource(audio, Err(PRIVATE.into())),
            "microphone source",
        ),
        (
            emote::PID,
            Job::Emote(Some(emote::Animation::default())),
            Reply::Emote(Err(PRIVATE.into())),
            "update display",
        ),
        (
            boss::MODEL,
            Job::Boss(boss::Change {
                next: boss::Action::Lock.shortcut().unwrap(),
                previous: vec![],
            }),
            Reply::Boss(Err(PRIVATE.into())),
            "change Boss Key",
        ),
        (
            pod::PID,
            Job::Pod(Destination::Audio, std::time::Instant::now()),
            Reply::Pod(Err(PRIVATE.into())),
            "change Control Pod mode",
        ),
    ] {
        let unit = if PRODUCTS[&pid].bluetooth {
            Unit::paired(pid, b"private")
        } else {
            Unit::new(pid, b"private", 1)
        };
        app.hardware.refresh(
            Ok(Inventory {
                usb: vec![pid],
                arrivals: [(pid, unit)].into(),
                ..Default::default()
            }),
            false,
        );
        app.hardware.select(pid);
        deliver(
            &mut app,
            Job::Inspect(pid),
            Reply::Controls(pid, Ok(Vec::new())),
        );
        assert!(report(&app, pid).contains("Operation = read controls"));
        deliver(&mut app, job, reply);
        let text = report(&app, pid);
        assert!(
            text.contains(&format!(
                "Operation = {expected}\nResult = failed\nDevice status = unknown"
            )),
            "{text}"
        );
        assert!(!text.contains("private"));
    }
}

#[test]
fn secondary_audio_reads_retire_only_matching_failures() {
    let mut app = App::workspace(&context());
    let pid = 0x0567;
    connect(&mut app, pid, 1);
    let read = |app: &mut App, flow, result| {
        deliver(
            app,
            Job::SystemAudio(levels::Request {
                pid,
                flow,
                edit: None,
            }),
            Reply::SystemAudio(pid, flow, result),
        )
    };
    read(&mut app, levels::Flow::Playback, Err(PRIVATE.into()));
    read(&mut app, levels::Flow::Capture, Ok(Vec::new()));
    assert!(report(&app, pid).contains("Operation = system audio\nResult = failed"));
    read(&mut app, levels::Flow::Playback, Ok(Vec::new()));
    assert!(report(&app, pid).contains("Operation = system audio\nResult = completed"));
}

#[test]
fn a_partial_onboard_export_shares_the_warning_state_without_private_details() {
    use crate::catalog::onboard;
    let mut app = App::workspace(&context());
    connect(&mut app, DONGLE, 1);
    app.online = true;
    app.pid = DONGLE;
    app.snap.slot = 1;
    let (library, warnings) = crate::device::simulated_mouse(3, false)
        .export_onboard(3)
        .unwrap();
    assert!(!warnings.is_empty() && !library.macros.is_empty());
    deliver(
        &mut app,
        Job::ExportOnboard(DONGLE, 3),
        Reply::OnboardExport(3, Box::new(library), warnings),
    );
    let text = report(&app, DONGLE);
    assert!(
        text.contains("Operation = export onboard profile\nResult = completed, warning"),
        "{text}"
    );
    assert!(!text.contains("Hypershift") && !text.contains("Work") && !text.contains("Tap"));
    let pid = 0x0065;
    connect(&mut app, pid, 2);
    let mut link = unsynapsed_engine::simulation::mock(false);
    link.pid = pid;
    let inv = onboard::inspect(&mut link).unwrap();
    for warnings in [vec![PRIVATE.to_owned()], vec![]] {
        let warned = !warnings.is_empty();
        deliver(
            &mut app,
            Job::Memory(onboard::Request::Export(inv.clone(), 1)),
            Reply::Memory(
                pid,
                Ok(onboard::Response::Exported(
                    inv.clone(),
                    Box::default(),
                    warnings,
                )),
            ),
        );
        let text = report(&app, pid);
        assert_eq!(
            text.contains("Result = completed, warning"),
            warned,
            "{text}"
        );
        assert!(
            text.contains("Result = completed") && !text.contains(PRIVATE),
            "{text}"
        );
    }
}

#[test]
fn onboard_file_and_sensor_failures_keep_their_own_connection_only() {
    let mut app = App::workspace(&context());
    let pid = WIRED;
    connect(&mut app, pid, 1);
    app.online = true;
    app.pid = pid;
    app.snap.slot = 2;
    for (job, label) in [
        (Job::Import(0xabcd), "read onboard macro"),
        (Job::PrepareDelete(0xabcd), "review onboard macro removal"),
        (Job::ExportOnboard(pid, 2), "export onboard profile"),
        (
            Job::Sensitivity(sensitivity::Request {
                sensor: sensitivity::Sensor::new(pid).unwrap(),
                action: sensitivity::Action::Next,
                trigger: sensitivity::Trigger::Manual([100; 2], [200; 2]),
                expected: Some(2),
                expected_key: None,
                power_generation: 0,
            }),
            "change sensitivity",
        ),
    ] {
        deliver(&mut app, job, Reply::Error(PRIVATE.into()));
        let text = report(&app, pid);
        assert!(
            text.contains(&format!(
                "Operation = {label}\nResult = failed\nDevice status = unknown"
            )),
            "{text}"
        );
        assert!(!text.contains("private") && !text.contains("43981"));
        assert!(!report(&app, DOCK).contains(label));
    }
}

#[test]
fn an_unknown_radio_is_reported_as_unavailable_without_its_identifier() {
    let mut app = App::workspace(&context());
    let pid = crate::pairing::DOCK_PRO;
    connect(&mut app, pid, 1);
    let mut link = unsynapsed_engine::simulation::dock([2, 0, 0xbe, 0xef, 0, 255, 255]);
    link.pid = pid;
    let slots = crate::pairing::Inventory::read(&mut link).unwrap();
    assert!(!slots.known());
    deliver(&mut app, Job::InspectDock(pid), Reply::Dock(Ok(slots)));
    let text = report(&app, pid);
    assert!(text.contains("Result = controls unavailable"), "{text}");
    assert!(!text.contains("BEEF"));
}

#[test]
fn an_onboard_memory_error_can_be_reported_without_retrying_the_read() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let pid = 0x0228;
        let p = &PRODUCTS[&pid];
        let (mut app, script) =
            crate::ui::reconnect::workflows::editor(&ctx, &dir, Unit::new(pid, b"keyboard", 1));
        app.open_product(pid);
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1170., 640.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut header = child(ui, ui.max_rect().with_max_y(126.), "header");
                    app.product_header(&mut header, Pos2::ZERO, p);
                    let mut body = child(ui, ui.max_rect().with_min_y(126.), "body");
                    app.product_page(&mut body);
                    app.report.show(ui.ctx());
                },
            )
        };
        draw(&mut app, vec![]);
        click(&mut app, pos2(333., 101.), draw);
        let Some((id, Job::Memory(crate::catalog::onboard::Request::Inspect(target)), _)) =
            script.next_request()
        else {
            panic!("expected one onboard memory read")
        };
        assert_eq!(target, pid);
        script.deliver(Some(id), Reply::Memory(pid, Err(PRIVATE.into())));
        app.replies();
        draw(&mut app, vec![]);
        let failed = draw(&mut app, vec![]);
        assert!(app.product.memory_busy());
        let refresh = label(&failed, "Refresh");
        let button = label(&failed, "Copy device report");
        assert!((button.center().y - refresh.center().y).abs() < 4.);
        let opened = click(&mut app, button.center(), draw);
        assert!(opened.platform_output.commands.is_empty());
        let preview = &app.report.preview.as_ref().unwrap().text;
        assert!(preview.contains("Result = failed") && !preview.contains(PRIVATE));
        draw(&mut app, vec![]);
        let shown = draw(&mut app, vec![]);
        click(&mut app, label(&shown, "Close").center(), draw);
        assert!(app.product.memory_busy() && !app.report.showing());
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_receiver_failure_can_be_previewed_inside_pairing_without_another_probe() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(910., 676.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.wireless_dialogs(ui.ctx());
                    app.report.show(ui.ctx());
                },
            )
        };
        for &(pid, _) in crate::pairing::RECEIVERS {
            let mut app = App::workspace(&ctx);
            let (worker, script) = Worker::scripted();
            app.worker = worker;
            app.test_desktop(&dir);
            connect(&mut app, pid, 1);
            app.pair.receiver_for(pid);
            draw(&mut app, vec![]);
            let shown = draw(&mut app, vec![]);
            click(&mut app, label(&shown, "Check receiver").center(), draw);
            let (id, Job::InspectDock(target), _) = script.next_request().expect("one inspection")
            else {
                panic!("unexpected job")
            };
            assert_eq!(target, pid);
            script.deliver(Some(id), Reply::Dock(Err(PRIVATE.into())));
            app.replies();
            assert!(report(&app, pid).contains("Operation = read receiver\nResult = failed"));
            draw(&mut app, vec![]);
            let failed = draw(&mut app, vec![]);
            let open = click(
                &mut app,
                label(&failed, "Copy device report").center(),
                draw,
            );
            assert!(open.platform_output.commands.is_empty());
            let preview = &app.report.preview.as_ref().unwrap().text;
            assert!(
                preview.contains("Operation = read receiver\nResult = failed")
                    && !preview.contains("private")
            );
            assert!(script.next_request().is_none());
        }
    });
}

#[test]
fn a_tray_switch_failure_names_the_requested_device_over_another_editor() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let (mut app, script) =
            crate::ui::reconnect::workflows::editor(&ctx, &dir, Unit::new(WIRED, b"mouse", 1));
        app.online = true;
        app.pid = WIRED;
        app.snap.slot = 1;
        app.library.profiles = vec![Profile {
            name: "Work".into(),
            ..Default::default()
        }];
        app.library.onboard.insert(2, "Work".into());
        let keyboard = 0x0228;
        app.hardware.connected.push(keyboard);
        app.hardware
            .arrivals
            .insert(keyboard, Unit::new(keyboard, b"keyboard", 2));
        app.open_product(keyboard);
        app.hardware.started(keyboard);
        app.hardware.received(keyboard, Ok(vec![]));
        let item = app
            .tray_items()
            .into_iter()
            .find(|i| i.pid == WIRED && matches!(i.action, crate::tray::Action::Stored(_)))
            .unwrap();
        app.choose_tray_item(item);
        let Some((id, Job::Switch(ticket), _)) = script.next_request() else {
            panic!("expected a stored mouse profile")
        };
        assert_eq!(ticket.pid, WIRED);
        script.deliver(Some(id), Reply::Switched(Err(PRIVATE.into())));
        app.replies();
        assert_eq!(app.page, Screen::Product);
        assert_eq!(app.hardware.selected, Some(keyboard));
        assert_eq!(app.desk.message.as_deref(), Some(PRIVATE));
        assert!(report(&app, WIRED).contains("Operation = switch profile\nResult = failed"));
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(486., 540.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.info_dialog(ui.ctx());
                    app.report.show(ui.ctx());
                },
            )
        };
        draw(&mut app, vec![]);
        let failed = draw(&mut app, vec![]);
        click(
            &mut app,
            label(&failed, "Copy device report").center(),
            draw,
        );
        let preview = &app.report.preview.as_ref().unwrap().text;
        assert_eq!(preview, &report(&app, WIRED));
        assert!(!preview.contains(PRIVATE) && !preview.contains("Work"));
        draw(&mut app, vec![]);
        let shown = draw(&mut app, vec![]);
        let copy = click(&mut app, label(&shown, "Copy report").center(), draw);
        assert!(matches!(copy.platform_output.commands.as_slice(),
            [OutputCommand::CopyText(text)] if text == &report(&app, WIRED)));
        app.report.preview = None;
        app.info("Keyboard help");
        assert_eq!(app.report_device(None), Some(Device::Catalog(keyboard)));
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_failed_legacy_audio_channel_can_be_previewed_or_retried_separately() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let pid = 0x0501;
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        app.test_desktop(&dir);
        connect(&mut app, pid, 1);
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(406., 525.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.system_audio_panel(ui, &PRODUCTS[&pid]);
                    app.report.show(ui.ctx());
                },
            )
        };
        for (flow, result) in [
            (levels::Flow::Playback, Err(PRIVATE.into())),
            (levels::Flow::Capture, Ok(Vec::new())),
        ] {
            draw(&mut app, vec![]);
            let (id, Job::SystemAudio(request), _) =
                script.next_request().expect("one channel lookup")
            else {
                panic!("unexpected request")
            };
            assert_eq!((request.pid, request.flow), (pid, flow));
            assert!(request.edit.is_none());
            script.deliver(Some(id), Reply::SystemAudio(pid, flow, result));
            app.replies();
        }
        let failed = draw(&mut app, vec![]);
        assert!(report(&app, pid).contains("Operation = system audio\nResult = failed"));
        let action = label(&failed, "Copy device report");
        let retry = label(&failed, "Refresh channels");
        assert!(action.top() > retry.bottom() && action.bottom() < 525.);
        click(&mut app, action.center(), draw);
        let preview = &app.report.preview.as_ref().unwrap().text;
        assert!(
            preview.contains("Operation = system audio\nResult = failed")
                && !preview.contains("private")
        );
        assert!(script.next_request().is_none());
        app.report.preview = None;
        draw(&mut app, vec![]);
        click(&mut app, retry.center(), draw);
        assert!(matches!(
            script.next_request(),
            Some((
                _,
                Job::SystemAudio(levels::Request {
                    pid: 0x0501,
                    flow: levels::Flow::Playback,
                    edit: None
                }),
                _
            ))
        ));
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_failed_switch_cannot_present_the_previous_bank_as_current() {
    use crate::catalog::WriteEvidence;
    use crate::worker::profiles::Switch;
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        for (pid, mouse) in [(WIRED, true), (0x0228, false)] {
            let (mut app, script) = crate::ui::reconnect::workflows::editor(
                &context(),
                &dir,
                Unit::new(pid, b"port", 1),
            );
            let from = Slot::named(1, "Default");
            if mouse {
                app.online = true;
                app.pid = pid;
                app.snap.slot = 1;
            } else {
                app.switching.observe(pid, 1, Some(from.clone()));
            }
            assert!(report(&app, pid).contains("Active slot = 1"));
            for progress in [
                Some(WriteEvidence::NotSent),
                None,
                Some(WriteEvidence::Sent),
            ] {
                app.send(Job::Switch(Switch {
                    overlay: None,
                    pid,
                    mouse,
                    from: Some(from.clone()),
                    target: Slot::named(2, PRIVATE),
                    resume_only: false,
                    rule: None,
                }));
                let Some((id, Job::Switch(_), _)) = script.next_request() else {
                    panic!("expected a single switch")
                };
                assert!(report(&app, pid).contains("Active slot = unknown"));
                script.deliver_with(
                    Some(id),
                    Reply::Switched(Err(PRIVATE.into())),
                    mouse.then_some(progress).flatten(),
                );
                app.replies();
                let text = report(&app, pid);
                assert!(
                    text.contains(
                        "Active slot = unknown\nOperation = switch profile\nResult = failed"
                    ),
                    "{text}"
                );
                let expected = match (mouse, progress) {
                    (true, Some(WriteEvidence::NotSent)) => "not sent",
                    (true, Some(WriteEvidence::Sent)) => {
                        "device command acknowledged, slot unconfirmed"
                    }
                    _ => "unknown",
                };
                assert!(text.contains(&format!("Write = {expected}")), "{text}");
                assert!(!text.contains(PRIVATE) && script.next_request().is_none());
            }
            if mouse {
                app.snap.slot = 2;
            } else {
                app.switching.observe(pid, 2, Some(Slot::named(2, PRIVATE)));
            }
            let refreshed = report(&app, pid);
            assert!(refreshed.contains("Active slot = 2") && !refreshed.contains("switch profile"));
        }
    });
}

#[test]
fn a_failed_onboard_read_opens_the_mouse_report_from_the_macro_page() {
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let mut app = App::workspace(&ctx);
        let (worker, script) = Worker::scripted();
        app.worker = worker;
        app.test_desktop(&dir);
        connect(&mut app, WIRED, 1);
        app.online = true;
        app.pid = WIRED;
        app.snap.slot = 2;
        app.page = Screen::Macro;
        app.send(Job::Import(0xabcd));
        let (id, Job::Import(_), _) = script.next_request().expect("one macro read") else {
            panic!("unexpected request")
        };
        script.deliver(Some(id), Reply::Error(PRIVATE.into()));
        app.replies();
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(405., 468.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.info_dialog(ui.ctx());
                    app.report.show(ui.ctx());
                },
            )
        };
        draw(&mut app, vec![]);
        let failed = draw(&mut app, vec![]);
        assert!(report(&app, WIRED).contains("Operation = read onboard macro\nResult = failed"));
        click(
            &mut app,
            label(&failed, "Copy device report").center(),
            draw,
        );
        let preview = &app.report.preview.as_ref().unwrap().text;
        assert!(preview.contains("Operation = read onboard macro\nResult = failed"));
        assert!(!preview.contains("private") && !preview.contains("43981"));
        app.report.preview = None;
        app.info("Unrelated macro help");
        assert!(!app.failed_onboard_macro_report());
        assert!(script.next_request().is_none());
    });
}

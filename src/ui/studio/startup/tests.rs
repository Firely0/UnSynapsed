use super::*;

const PID: u16 = 0x28d;
const KEYBOARD: Output = Output::Product(PID);

fn keyboard(app: &mut App, unit: Unit, slot: Slot) {
    app.hardware.connected = vec![PID];
    app.hardware.arrivals.insert(PID, unit);
    app.studio.panels.insert(
        PID,
        (
            unit,
            Ok(Panel::static_sample(PID, 5).with_sample_slot(slot)),
        ),
    );
}

fn key(identity: u8) -> Slot {
    Slot {
        identity: Some([identity; 16]),
        ..Slot::named(2, "Desk")
    }
}

fn armed(ctx: &Context, dir: &tempfile::TempDir, local: bool) -> App {
    let mut app = App::workspace(ctx);
    app.test_desktop(dir);
    app.save_test_timeline("Stars", Default::default());
    keyboard(&mut app, Unit::new(PID, b"keyboard", 1), key(1));
    if local {
        app.library.products.entry(PID).or_default();
        app.switching.local.insert(PID, "Default".into());
    }
    let program = Program::Layers(app.timelines()["Stars"].clone());
    let approval = app.startup_approval(KEYBOARD, "Stars", &program).unwrap();
    assert_eq!(approval.scope.local, local);
    assert!(app.save_startup_lighting(KEYBOARD, Some(approval)));
    assert!(app.studio.startup.is_empty());
    let mut reboot = App::workspace(ctx);
    reboot.test_desktop(dir);
    assert!(reboot.studio.startup.contains_key(&KEYBOARD));
    reboot
}

#[test]
fn restart_waits_for_the_approved_connection_and_a_fresh_panel() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = armed(&ctx, &dir, false);
    let first = Unit::new(PID, b"other keyboard", 2);
    app.hardware.connected.push(PID);
    app.hardware.arrivals.insert(PID, first);
    app.poll_panels(&ctx);
    assert!(app.studio.probing.is_none());
    keyboard(&mut app, first, key(1));
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none());

    let approved = Unit::new(PID, b"keyboard", 3);
    app.hardware.arrivals.insert(PID, approved);
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none(), "stale panel");
    app.devices.current = Some((first, 1));
    app.poll_panels(&ctx);
    assert!(app.studio.probing.is_none(), "different numbered editor");
    app.devices.current = Some((approved, 2));
    app.poll_panels(&ctx);
    assert_eq!(app.studio.probing, Some((PID, approved)));
    app.pending = None;
    app.panel_result(
        PID,
        Ok(Panel::static_sample(PID, 5).with_sample_slot(key(1))),
    );
    app.poll_startup_lighting(&ctx);
    let Some(Pending::Start(_, run)) = &app.studio.pending else {
        panic!("missing startup")
    };
    assert_eq!(run.title, "Stars");
    assert_eq!(run.routes, [(KEYBOARD, (PID, approved))].into());
    app.pending = None;
    app.scene_result(Err("preflight failed".into()));
    assert!(!app.studio.panels.contains_key(&PID));
    app.desk.message = None;
    keyboard(&mut app, Unit::new(PID, b"keyboard", 4), key(1));
    app.poll_startup_lighting(&ctx);
    assert!(
        app.studio.pending.is_none(),
        "a failed launch must not retry"
    );
}

#[test]
fn a_held_wheel_defers_both_startup_probe_and_playback_until_release() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = armed(&ctx, &dir, false);
    let unit = Unit::new(PID, b"keyboard", 2);
    app.hardware.connected.push(PID);
    app.hardware.arrivals.insert(PID, unit);

    app.poll_studio_lighting(&ctx, true);
    assert!(app.pending.is_none() && app.studio.probing.is_none());
    assert!(app.studio.startup.contains_key(&KEYBOARD));
    app.poll_studio_lighting(&ctx, false);
    assert_eq!(app.studio.probing, Some((PID, unit)));
    app.pending = None;
    app.panel_result(
        PID,
        Ok(Panel::static_sample(PID, 5).with_sample_slot(key(1))),
    );

    app.poll_studio_lighting(&ctx, true);
    assert!(app.pending.is_none() && app.studio.pending.is_none());
    assert!(app.studio.startup.contains_key(&KEYBOARD));
    app.poll_studio_lighting(&ctx, false);
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
    assert!(app.studio.startup.is_empty());
    app.pending = None;
    app.scene_result(Ok(()));
    app.poll_studio_lighting(&ctx, false);
    assert!(app.playing_on(KEYBOARD));
    assert!(app.pending.is_none());
}

#[cfg(windows)]
#[test]
fn a_hybrid_transition_consumes_only_the_affected_startup_attempt() {
    for (pid, holding_wheel) in [(0x02b3, false), (0x02b4, true)] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = armed(&ctx, &dir, false);
        let target = Output::Product(0x02b3);
        let unit = Unit::new(pid, b"hybrid", 1);
        app.hardware.connected.push(pid);
        app.hardware.arrivals.insert(pid, unit);
        let panel = Panel::static_sample(pid, 5).with_sample_slot(key(1));
        app.studio.panels.insert(pid, (unit, Ok(panel.clone())));
        let program = Program::Layers(app.timelines()["Stars"].clone());
        let grant = app.startup_approval(target, "Stars", &program).unwrap();
        assert!(app.save_startup_lighting(target, Some(grant)));
        app.test_desktop(&dir);
        app.studio.panels.clear();
        assert!(app.startup_panel_due(&ctx, target, pid, unit));
        assert!(app.stop_hybrid_before_change(pid, crate::catalog::Value::Toggle(false)));
        assert!(!app.hybrid_blocks_startup(Unit::new(pid, b"hybrid", 2)));
        assert!(!app.startup_panel_due(&ctx, target, pid, unit));
        app.poll_studio_lighting(&ctx, holding_wheel);
        assert!(app.pending.is_none() && app.studio.probing.is_none());
        assert_eq!(app.studio.startup, [(KEYBOARD, None)].into());

        app.retire_hybrid_arrival(unit);
        app.studio.panels.insert(pid, (unit, Ok(panel)));
        app.poll_studio_lighting(&ctx, false);
        assert!(app.pending.is_none() && app.studio.pending.is_none());
        assert!(app.startup_lighting().contains_key(&target));
    }
}

#[test]
fn a_failed_startup_probe_or_existing_power_rule_cannot_trigger_a_later_takeover() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = armed(&ctx, &dir, false);
    let unit = Unit::new(PID, b"keyboard", 2);
    app.hardware.connected.push(PID);
    app.hardware.arrivals.insert(PID, unit);
    app.hardware.power_rules.insert(
        PID,
        crate::catalog::system::follow::Status {
            profile: "Default".into(),
            controls: vec![],
            shutoff: true,
        },
    );
    app.poll_panels(&ctx);
    assert!(app.studio.probing.is_none());
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.startup.is_empty());
    app.hardware.power_rules.clear();

    app.test_desktop(&dir);
    app.poll_panels(&ctx);
    assert_eq!(app.studio.probing, Some((PID, unit)));
    app.pending = None;
    app.panel_result(PID, Err("unavailable".into()));
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.startup.is_empty());
    app.studio.retry();
    keyboard(&mut app, unit, key(1));
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none());
}

#[test]
fn a_verified_stored_slot_can_start_before_the_editor_opens_but_not_after_replacement() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = armed(&ctx, &dir, false);
    keyboard(&mut app, Unit::new(PID, b"keyboard", 2), key(1));
    let set = app.library.products.entry(PID).or_default();
    set.onboard.insert(2, "Default".into());
    set.stored_slots.insert(2, key(1));
    assert!(app.active_catalog_slot(PID).is_none());
    app.poll_startup_lighting(&ctx);
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
    keyboard(&mut app, Unit::new(PID, b"replacement", 3), key(1));
    app.pending = None;
    app.scene_result(Ok(()));
    assert!(!app.playing_on(KEYBOARD));
}

#[test]
fn local_and_stored_profiles_cannot_inherit_one_anothers_approval() {
    let ctx = Context::default();
    for (local, activated, expected) in [
        (true, true, true),
        (true, false, false),
        (false, true, false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = armed(&ctx, &dir, local);
        keyboard(&mut app, Unit::new(PID, b"keyboard", 2), key(1));
        app.library.products.entry(PID).or_default();
        if activated {
            app.switching.local.insert(PID, "Default".into());
        }
        app.poll_startup_lighting(&ctx);
        assert_eq!(app.studio.pending.is_some(), expected);
    }
    let dir = tempfile::tempdir().unwrap();
    let mut app = armed(&ctx, &dir, false);
    let unit = Unit::new(PID, b"keyboard", 2);
    keyboard(&mut app, unit, key(2));
    app.poll_startup_lighting(&ctx);
    assert!(
        app.studio.pending.is_none(),
        "same label, new slot identity"
    );
    keyboard(&mut app, unit, key(1));
    app.poll_startup_lighting(&ctx);
    assert!(
        app.studio.pending.is_none(),
        "no takeover on a later profile switch"
    );
}

#[test]
fn manual_and_linked_lighting_take_precedence_and_opt_out_disarms_this_session() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = armed(&ctx, &dir, false);
    let unit = Unit::new(PID, b"keyboard", 2);
    keyboard(&mut app, unit, key(1));
    let program = Program::Layers(app.timelines()["Stars"].clone());
    app.studio.requested.insert(
        KEYBOARD,
        Link {
            game: "running.exe".into(),
            name: "Game".into(),
            program: program.clone(),
        },
    );
    app.poll_startup_lighting(&ctx);
    app.studio.requested.clear();
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none());
    assert!(app.studio.startup.is_empty());
    app.studio.startup = [(KEYBOARD, None), (Output::Mouse, None)].into();
    app.start_scene("Manual".into(), [(KEYBOARD, program)].into(), false);
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
    assert_eq!(app.studio.startup, [(Output::Mouse, None)].into());
    app.set_lighting_management(false);
    app.set_lighting_management(true);
    assert!(app.studio.startup.is_empty());
    assert!(app.startup_lighting().contains_key(&KEYBOARD));
}

#[test]
fn a_settings_lock_does_not_rearm_a_failed_opt_out() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = armed(&ctx, &dir, false);
    let file = dir.path().join("desktop.json");
    let before = std::fs::read(&file).unwrap();
    let guard = crate::storage::lock(&file).unwrap();
    assert!(!app.save_startup_lighting(KEYBOARD, None));
    assert!(app.desk.message.is_some());
    assert_eq!(before, std::fs::read(&file).unwrap());
    drop(guard);
    app.desk.message = None;
    keyboard(&mut app, Unit::new(PID, b"keyboard", 2), key(1));
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.startup.is_empty());
    assert!(app.studio.pending.is_none());
    assert!(app.save_startup_lighting(KEYBOARD, None));
    app.test_desktop(&dir);
    assert!(app.startup_lighting().is_empty());
}

#[test]
fn a_dimmer_or_manual_profile_switch_disarms_delayed_playback() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = armed(&ctx, &dir, false);
    keyboard(&mut app, Unit::new(PID, b"keyboard", 2), key(1));
    app.hardware.lighting_rules.insert(
        PID,
        scenes::adaptive::Settings {
            profile: "Default".into(),
            slot: Some(key(1)),
            options: scenes::adaptive::Options {
                display: true,
                ..Default::default()
            },
        },
    );
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.startup.is_empty());
    app.hardware.lighting_rules.clear();
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none());
    app.test_desktop(&dir);
    let mut selection = crate::ui::switching::Selection {
        model: PID,
        pid: PID,
        name: "Default".into(),
        slot: key(1),
        from: None,
        origin: crate::ui::switching::Origin::Reopen(Unit::new(PID, b"keyboard", 2)),
    };
    app.request_switch(selection.clone());
    assert!(app.studio.startup.contains_key(&KEYBOARD));
    selection.origin = crate::ui::switching::Origin::Manual;
    app.request_switch(selection);
    assert!(app.studio.startup.is_empty());
    app.follow_startup_profile(PID, "Default", Some("Work"));
    assert_eq!(
        app.startup_lighting()[&KEYBOARD].scope.profile.as_deref(),
        Some("Work")
    );
    app.follow_startup_profile(PID, "Work", None);
    app.test_desktop(&dir);
    assert!(app.startup_lighting().is_empty());
}

#[test]
fn a_paired_child_requires_a_unique_verified_receiver() {
    let mut app = App::workspace(&Context::default());
    let mut link = unsynapsed_engine::simulation::dock([2, 1, 0, 0xe3, 1, 2, 0x90]);
    link.pid = DOCK;
    let list = crate::pairing::Inventory::read(&mut link).unwrap();
    let unit = Unit::new(DOCK, b"receiver", 1);
    let mut scan = crate::worker::Inventory {
        arrivals: [(DOCK, unit)].into(),
        receiver_slots: [(DOCK, list)].into(),
        usb: vec![DOCK],
        shared_dock: true,
        radios: [(0xe3, DOCK), (0x290, DOCK)].into(),
        ..Default::default()
    };
    app.hardware.refresh(Ok(scan.clone()), false);
    assert_eq!(app.scene_unit(0x290), None);
    app.reconnect.inventory(&scan);
    assert_eq!(app.scene_unit(0x290), Some(unit));
    scan.units.push(Unit::new(DOCK, b"other", 1));
    app.reconnect.inventory(&scan);
    assert_eq!(app.scene_unit(0x290), None);
}

#[test]
fn a_game_must_release_the_original_route_and_revalidate_startup() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change {
        None,
        ReplacedSlot,
        Reconnected,
        ReconnectedAfterAck,
        Disabled,
        StopFailed,
    }
    for change in [
        Change::None,
        Change::ReplacedSlot,
        Change::Reconnected,
        Change::ReconnectedAfterAck,
        Change::Disabled,
        Change::StopFailed,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = armed(&ctx, &dir, false);
        let unit = Unit::new(PID, b"keyboard", 7);
        keyboard(&mut app, unit, key(1));
        app.poll_startup_lighting(&ctx);
        app.pending = None;
        app.scene_result(Ok(()));
        let scene = Program::Layers(app.timelines()["Stars"].clone());
        app.start_scene("Game".into(), [(KEYBOARD, scene)].into(), true);
        app.pending = None;
        app.scene_result(Ok(()));
        assert!(app.studio.paused[&KEYBOARD].startup.is_some());
        app.linked_lighting(&[]);
        assert!(matches!(
            app.studio.pending,
            Some(Pending::Stop(_, Some(KEYBOARD), Some(_)))
        ));
        assert!(app.studio.startup.is_empty());
        match change {
            Change::ReplacedSlot => keyboard(&mut app, unit, key(2)),
            Change::Reconnected => keyboard(&mut app, Unit::new(PID, b"keyboard", 8), key(1)),
            Change::Disabled => assert!(app.save_startup_lighting(KEYBOARD, None)),
            _ => {}
        }
        app.pending = None;
        app.scene_result(if change == Change::StopFailed {
            Err("busy".into())
        } else {
            Ok(())
        });
        app.desk.message = None;
        if change == Change::ReconnectedAfterAck {
            assert!(app.studio.startup.contains_key(&KEYBOARD));
            keyboard(&mut app, Unit::new(PID, b"keyboard", 8), key(1));
        }
        app.poll_startup_lighting(&ctx);
        assert!(app.studio.startup.is_empty());
        if change == Change::None {
            assert!(matches!(
                &app.studio.pending,
                Some(Pending::Start(_, run)) if run.startup.is_some() && !run.game
            ));
        } else {
            assert!(app.studio.pending.is_none(), "{change:?}");
        }
    }
}

#[test]
fn a_shortcut_with_the_same_name_as_an_unrelated_preview_does_not_stop_it() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = armed(&ctx, &dir, false);
    let unit = Unit::new(PID, b"keyboard", 5);
    keyboard(&mut app, unit, key(1));
    let mut preview = app.timelines()["Stars"].clone();
    preview.level = 43;
    app.start_scene(
        "Stars".into(),
        [(KEYBOARD, Program::Layers(preview))].into(),
        false,
    );
    app.pending = None;
    app.scene_result(Ok(()));
    assert!(app.playing_on(KEYBOARD));
    app.toggle_shortcut_scene(KEYBOARD, "Stars".into());
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
    app.pending = None;
    app.scene_result(Ok(()));
    app.toggle_shortcut_scene(KEYBOARD, "Stars".into());
    assert!(matches!(
        app.studio.pending,
        Some(Pending::Stop(_, Some(KEYBOARD), None))
    ));
}

#[test]
fn a_background_device_defers_startup_while_exit_is_pending() {
    enum Prompt {
        Assignment,
        Macro,
        Studio,
    }
    for prompt in [Prompt::Assignment, Prompt::Macro, Prompt::Studio] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut peer = armed(&ctx, &dir, false);
        keyboard(&mut peer, Unit::new(PID, b"keyboard", 7), key(1));
        let mut app = App::workspace(&ctx);
        match prompt {
            Prompt::Assignment => {
                app.page = Screen::Customize;
                app.desk.assignment = true;
                app.desk.changes.note(&app.action, None, true, true);
            }
            Prompt::Macro => app.seq.steps.push(Step::Delay(100)),
            Prompt::Studio => app.edit_ambient_preset(
                Some(crate::studio::ambient::Preset {
                    region: [0, 0, 50, 100],
                    spatial: true,
                    rate: Default::default(),
                    tuning: Default::default(),
                    overlay: None,
                }),
                false,
            ),
        }
        assert!(!app.confirming_exit());
        app.request_exit(&ctx);
        assert!(app.confirming_exit());
        peer.run_devices(&ctx, !app.confirming_exit());
        assert!(peer.studio.startup.contains_key(&KEYBOARD));
        assert!(peer.studio.pending.is_none());

        let escape = Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for events in [vec![], vec![], vec![escape]] {
            crate::ui::offscreen_frame(
                &ctx,
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| match prompt {
                    Prompt::Assignment => app.assignment_decision(ui.ctx()),
                    Prompt::Macro => app.macro_dialog(ui.ctx()),
                    Prompt::Studio => app.studio_dialog(ui.ctx()),
                },
            );
        }
        assert!(!app.confirming_exit() && !app.closing && !app.exit_after_io);
        assert!(app.assignment_pending() || app.dirty() || app.studio_dirty());
        peer.run_devices(&ctx, !app.confirming_exit());
        assert!(matches!(peer.studio.pending, Some(Pending::Start(..))));
    }
}

#[test]
fn a_saved_ambient_arrangement_is_never_part_of_startup_or_device_playback() {
    use crate::studio::ambient::{Preset, Rate};
    let dir = tempfile::tempdir().unwrap();
    let ctx = Context::default();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    keyboard(&mut app, Unit::new(PID, b"keyboard", 1), key(1));
    let mut t = crate::studio::Timeline::default();
    t.positions.insert(KEYBOARD, [0, 0]);
    t.ambient = Some(Preset {
        region: [0, 0, 50, 100],
        spatial: true,
        rate: Rate::TEN,
        tuning: Default::default(),
        overlay: None,
    });
    t.extents.insert(KEYBOARD, [300, 240]);
    app.save_test_timeline("Stars", t.clone());
    let approved = app
        .startup_approval(KEYBOARD, "Stars", &saved_playback(&t))
        .unwrap();
    assert!(app.save_startup_lighting(KEYBOARD, Some(approved)));
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    assert!(app.timelines()["Stars"].has_ambient_settings());
    keyboard(&mut app, Unit::new(PID, b"keyboard", 7), key(1));
    app.poll_startup_lighting(&ctx);
    let Some(Pending::Start(_, run)) = &app.studio.pending else {
        panic!("expected the original approved base scene");
    };
    assert!(run.startup.is_some());
    assert!(same_playback(&t, &run.targets[&KEYBOARD]));
    assert!(!run.targets[&KEYBOARD].screen());
    assert_eq!(app.room_scenes()["Stars"], run.targets[&KEYBOARD]);
}

#[test]
fn argb_quick_startup_waits_for_a_panel_and_plays_saved_ports_once() {
    use crate::catalog::{
        presets::{LINK_PORTS, port_key},
        strips,
    };
    use crate::product::{Preference, Preferences};
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let pid = strips::USB;
    let target = Output::Product(pid);
    let ports = strips::Ports {
        physical: [3, 0, 0, 8, 6, 72],
        configured: [3, 0, 0, 8, 6, 72],
    };
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let prefs = Preferences::from([
        (port_key(None, LINK_PORTS), Preference::Toggle(false)),
        (
            port_key(None, "Quick Effect"),
            Preference::Choice("Wave".into()),
        ),
        (
            port_key(Some(26), "Quick Effect"),
            Preference::Choice("Static".into()),
        ),
        (port_key(Some(26), "Color"), Preference::Color([0, 0, 0])),
        (
            port_key(Some(30), "Quick Effect"),
            Preference::Choice("Starlight".into()),
        ),
        (
            port_key(Some(30), "Color Mode"),
            Preference::Choice("Random".into()),
        ),
        (
            port_key(Some(31), "Quick Effect"),
            Preference::Choice("Tidal".into()),
        ),
        (
            port_key(Some(31), crate::studio::quick::ARGB_FPS_KEY),
            Preference::Number(60),
        ),
    ]);
    app.library
        .products
        .entry(pid)
        .or_default()
        .preferences
        .insert("Default".into(), prefs);
    let unit = Unit::new(pid, b"argb", 1);
    app.hardware.connected.push(pid);
    app.hardware.arrivals.insert(pid, unit);
    app.studio
        .panels
        .insert(pid, (unit, Ok(Panel::argb_sample(ports))));
    let expected = app.argb_startup_program(target).unwrap();
    assert!(expected.argb_startup_safe(target));
    app.poll_startup_lighting(&ctx);
    assert!(app.studio.pending.is_none(), "no startup without opt-in");
    let approval = Startup::argb_quick(app.quick_startup_scope(target).unwrap());
    assert!(app.save_startup_lighting(target, Some(approval.clone())));
    assert!(app.studio.startup.is_empty()); // checking the box is not a Play command

    let mut reboot = App::workspace(&ctx);
    reboot.test_desktop(&dir);
    reboot.library = app.library.clone();
    assert_eq!(reboot.startup_lighting().get(&target), Some(&approval));
    assert!(reboot.studio.startup.contains_key(&target));
    reboot.poll_startup_lighting(&ctx);
    assert!(reboot.studio.pending.is_none());

    let unit = Unit::new(pid, b"argb", 2);
    reboot.hardware.connected.push(pid);
    reboot.hardware.arrivals.insert(pid, unit);
    reboot.poll_panels(&ctx);
    assert_eq!(reboot.studio.probing, Some((pid, unit)));
    reboot.pending = None;
    reboot.panel_result(pid, Ok(Panel::argb_sample(ports)));
    reboot.poll_startup_lighting(&ctx);
    let Some(Pending::Start(_, run)) = &reboot.studio.pending else {
        panic!("missing ARGB startup");
    };
    assert_eq!(run.title, "Quick Effects");
    assert_eq!(run.targets.get(&target), Some(&expected));
    assert!(reboot.studio.startup.is_empty());
    reboot.pending = None;
    reboot.scene_result(Ok(()));
    assert!(reboot.quick_port_playing(target, pid));
    reboot.stop_playing_on(target);
    reboot.pending = None;
    reboot.scene_result(Ok(()));
    reboot.poll_startup_lighting(&ctx);
    assert!(reboot.studio.pending.is_none());
    assert!(!reboot.playing_on(target));
}

#[test]
fn frame_quick_startup_restores_only_the_approved_profile_and_connection() {
    use crate::{
        catalog::presets::port_key,
        product::{Preference, Preferences},
    };
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let pid = 0x0c04;
    let target = Output::Product(pid);
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let prefs = Preferences::from([
        (
            port_key(None, "Quick Effect"),
            Preference::Choice("Fire".into()),
        ),
        (
            port_key(None, crate::studio::quick::ARGB_FPS_KEY),
            Preference::Number(20),
        ),
    ]);
    app.library
        .products
        .entry(pid)
        .or_default()
        .preferences
        .insert("Default".into(), prefs);
    let unit = Unit::new(pid, b"frame quick", 1);
    app.hardware.connected.push(pid);
    app.hardware.arrivals.insert(pid, unit);
    app.studio
        .panels
        .insert(pid, (unit, Ok(Panel::ambient_sample(pid, 5, 0, true))));
    let expected = app.frame_quick_startup_program(target).unwrap();
    assert!(expected.frame_quick_startup_safe(target));
    let approval = Startup::frame_quick(app.quick_startup_scope(target).unwrap());
    assert!(approval.is_frame_quick(target));
    assert!(!approval.is_argb_quick(target));
    app.remember_frame_quick_startup(target, &expected);
    assert_eq!(app.startup_lighting().get(&target), Some(&approval));
    assert!(app.studio.startup.is_empty());

    let mut reboot = App::workspace(&ctx);
    reboot.test_desktop(&dir);
    reboot.library = app.library.clone();
    assert_eq!(reboot.startup_lighting().get(&target), Some(&approval));
    let unit = Unit::new(pid, b"frame quick", 2);
    reboot.hardware.connected.push(pid);
    reboot.hardware.arrivals.insert(pid, unit);
    reboot.poll_panels(&ctx);
    assert_eq!(reboot.studio.probing, Some((pid, unit)));
    reboot.pending = None;
    reboot.panel_result(pid, Ok(Panel::ambient_sample(pid, 5, 0, true)));
    reboot.poll_startup_lighting(&ctx);
    let Some(Pending::Start(_, run)) = &reboot.studio.pending else {
        panic!("missing frame startup")
    };
    assert_eq!(run.targets.get(&target), Some(&expected));
    assert!(reboot.studio.startup.is_empty());
    reboot.pending = None;
    reboot.scene_result(Ok(()));
    assert!(reboot.quick_port_playing(target, pid));

    // Restart must release the existing native baseline before taking
    // ownership again, and a failed Stop must not submit a second Start.
    reboot.restart_quick_lighting(target, pid, expected.clone());
    assert!(matches!(reboot.studio.pending, Some(Pending::Restart(..))));
    reboot.pending = None;
    reboot.scene_result(Err("restore failed".into()));
    assert!(reboot.studio.pending.is_none());
    assert!(reboot.quick_port_playing(target, pid));

    reboot.restart_quick_lighting(target, pid, expected.clone());
    assert!(matches!(reboot.studio.pending, Some(Pending::Restart(..))));
    reboot.pending = None;
    reboot.scene_result(Ok(()));
    assert!(
        matches!(&reboot.studio.pending, Some(Pending::Start(_, run))
        if run.targets.get(&target) == Some(&expected))
    );
}

#[test]
fn lighting_management_rearms_only_approved_quick_outputs_on_reenable() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::workspace(&ctx);
    app.test_desktop(&dir);
    let pid = 0x0c04;
    let target = Output::Product(pid);
    let unit = Unit::new(pid, b"quick management", 1);
    app.hardware.connected.push(pid);
    app.hardware.arrivals.insert(pid, unit);
    let approval = Startup::frame_quick(Scope {
        endpoint: unit.endpoint(pid).folder(),
        profile: Some("Default".into()),
        local: false,
        slot: None,
    });
    assert!(app.save_startup_lighting(target, Some(approval)));
    app.set_device_lighting(&[unit.folder()].into());
    assert!(app.studio.startup.is_empty());
    app.set_device_lighting(&Default::default());
    assert_eq!(app.studio.startup.get(&target), Some(&Some((pid, unit))));
    app.studio.startup.clear();
    app.set_device_lighting(&Default::default());
    assert!(
        app.studio.startup.is_empty(),
        "unchanged preference must not retry"
    );
    app.set_lighting_management(false);
    assert!(app.studio.startup.is_empty());
    app.set_lighting_management(true);
    assert_eq!(app.studio.startup.get(&target), Some(&Some((pid, unit))));
    app.set_device_lighting(&[unit.folder()].into());
    app.set_lighting_management(false);
    app.set_lighting_management(true);
    assert!(
        app.studio.startup.is_empty(),
        "device opt-out still applies"
    );
    app.set_device_lighting(&Default::default());
    assert!(app.studio.startup.contains_key(&target));
    app.forget_frame_quick_startup(target);
    app.set_device_lighting(&[unit.folder()].into());
    app.set_device_lighting(&Default::default());
    assert!(
        app.studio.startup.is_empty(),
        "revoked approval must not resume"
    );
}

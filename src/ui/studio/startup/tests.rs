use super::*;

const PID: u16 = 0x28d;
const KEYBOARD: Output = Output::Product(PID);

fn keyboard(app: &mut App, unit: Unit, slot: Slot) {
    app.hardware.connected = vec![PID];
    app.hardware.arrivals.insert(PID, unit);
    app.studio.panels.insert(
        PID,
        (unit, Ok(Panel::static_sample_with_slot(PID, 5, slot))),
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
    assert_eq!(approval.local, local);
    assert!(app.save_startup_lighting(KEYBOARD, Some(approval)));
    assert!(app.studio.startup.is_empty());
    let mut reboot = App::workspace(ctx);
    reboot.test_desktop(dir);
    assert!(reboot.studio.startup.contains(&KEYBOARD));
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
    app.panel_result(PID, Ok(Panel::static_sample_with_slot(PID, 5, key(1))));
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
    assert!(app.studio.startup.contains(&KEYBOARD));
    app.poll_studio_lighting(&ctx, false);
    assert_eq!(app.studio.probing, Some((PID, unit)));
    app.pending = None;
    app.panel_result(PID, Ok(Panel::static_sample_with_slot(PID, 5, key(1))));

    app.poll_studio_lighting(&ctx, true);
    assert!(app.pending.is_none() && app.studio.pending.is_none());
    assert!(app.studio.startup.contains(&KEYBOARD));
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
        let panel = Panel::static_sample_with_slot(pid, 5, key(1));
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
        assert_eq!(app.studio.startup, [KEYBOARD].into());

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
    app.studio.startup = [KEYBOARD, Output::Mouse].into();
    app.start_scene("Manual".into(), [(KEYBOARD, program)].into(), false);
    assert!(matches!(app.studio.pending, Some(Pending::Start(..))));
    assert_eq!(app.studio.startup, [Output::Mouse].into());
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
        origin: crate::ui::switching::Origin::Reopen,
    };
    app.request_switch(selection.clone());
    assert!(app.studio.startup.contains(&KEYBOARD));
    selection.origin = crate::ui::switching::Origin::Manual;
    app.request_switch(selection);
    assert!(app.studio.startup.is_empty());
    app.follow_startup_profile(PID, "Default", Some("Work"));
    assert_eq!(
        app.startup_lighting()[&KEYBOARD].profile.as_deref(),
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

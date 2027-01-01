//! Exercise the real window scheduler without a native tray or any devices.
use super::*;
use unsynapsed_engine::simulation::dock;

fn editor(n: usize) -> App {
    let mut app = App::workspace(&Context::default());
    let unit = Unit::new(DONGLE, &[n as u8], 1);
    app.devices.current = Some((unit, n));
    app.online = true;
    app.pid = DONGLE;
    app.hardware.arrivals.insert(DONGLE, unit);
    app.hardware.connected = vec![DONGLE];
    app.snap.battery = Some(11);
    // Use the saved profile representation for a known discharging state.
    app.snap.charging = serde_json::from_str("false").unwrap();
    app.test_notice_preferences(Options {
        enabled: true,
        ..Default::default()
    });
    app
}

fn tick(
    queue: &mut Queue,
    editors: &mut [App],
    ms: u64,
    focused: bool,
    hidden: bool,
) -> Option<Delivery> {
    let ctx = Context::default();
    let mut input = RawInput {
        focused,
        ..Default::default()
    };
    let viewport = input.viewports.get_mut(&ViewportId::ROOT).unwrap();
    viewport.occluded = Some(hidden);
    viewport.minimized = Some(false);
    viewport.focused = Some(focused);
    let mut result = None;
    let _ = ctx.run_logic(&input, |ctx| {
        ctx.input(|i| {
            assert_eq!(
                (i.viewport().focused, i.viewport().visible()),
                (Some(focused), Some(!hidden)),
            )
        });
        result = queue.poll(
            ctx,
            true,
            editors.iter_mut(),
            Instant::now() + Duration::from_millis(ms),
        );
    });
    result
}

fn next(queue: &mut Queue, editors: &mut [App], ms: u64) -> Option<Delivery> {
    tick(queue, editors, ms, false, false)
}

#[test]
fn two_low_batteries_share_one_cooldown_while_the_window_is_hidden() {
    let mut q = Queue::default();
    let mut apps = [editor(1), editor(2)];
    assert_eq!(next(&mut q, &mut apps, 0), None);
    for a in &mut apps {
        a.snap.battery = Some(10);
    }
    // A hidden window can retain a stale focus flag. A repaint is unnecessary.
    assert_eq!(tick(&mut q, &mut apps, 0, true, true), None);
    let first = tick(&mut q, &mut apps, 300, true, true).unwrap();
    apps.swap(0, 1);
    assert_eq!(next(&mut q, &mut apps, 400), None);
    let second = next(&mut q, &mut apps, 1100).unwrap();
    for (i, actual) in [(1, first), (2, second)] {
        assert_eq!(
            actual,
            Delivery::Notice(
                format!("{} ({i})", route(DONGLE).model.name),
                "Low battery · 10%".into()
            )
        );
    }
    assert_eq!(next(&mut q, &mut apps, 2000), None);
    assert_eq!(next(&mut q, &mut apps, 3800), Some(Delivery::Clear));
}

#[test]
fn a_slot_switch_cancels_pending_dpi_even_when_profile_notices_are_muted() {
    let mut q = Queue::default();
    let mut apps = [editor(1)];
    apps[0].test_notice_preferences(Options {
        enabled: true,
        profiles: false,
        ..Default::default()
    });
    apps[0].snap.slot = 1;
    next(&mut q, &mut apps, 0);
    apps[0].notify_dpi(DONGLE, 1, [800; 2]);
    apps[0].notify_dpi(DONGLE, 1, [1600; 2]);
    apps[0].snap.slot = 2;
    // The slot name and next sensor sample are still in flight.
    apps[0].snap.named_slot = None;
    assert_eq!(next(&mut q, &mut apps, 300), None);
}

#[test]
fn separate_dpi_bursts_coalesce_and_the_oldest_ready_editor_goes_first() {
    let mut q = Queue::default();
    let mut apps = [editor(1), editor(2)];
    next(&mut q, &mut apps, 0);
    for app in &mut apps {
        app.notify_dpi(DONGLE, 1, [800; 2]);
        app.notify_dpi(DONGLE, 1, [900; 2]);
    }
    apps[1].notify_dpi(DONGLE, 1, [1600; 2]);
    apps[0].notify_dpi(DONGLE, 1, [3200; 2]);
    // A distinct synthetic timestamp makes this independent of clock resolution.
    apps[1]
        .notices
        .pending
        .get_mut(&(Some(DONGLE), Kind::Dpi))
        .unwrap()
        .0 -= DELAY;
    let Some(Delivery::Notice(title, text)) = next(&mut q, &mut apps, 300) else {
        panic!()
    };
    assert!(title.ends_with("(2)"));
    assert_eq!(text, "1600 DPI");
    apps[0]
        .hardware
        .arrivals
        .insert(DONGLE, Unit::new(DONGLE, &[1], 2));
    assert_eq!(next(&mut q, &mut apps, 1200), None);
    apps[0].notify_dpi(DONGLE, 1, [5000; 2]);
    assert_eq!(next(&mut q, &mut apps, 1500), None);
    apps[0].notify_dpi(DONGLE, 1, [6000; 2]);
    apps[0].hardware.connected.clear();
    assert_eq!(next(&mut q, &mut apps, 2000), None);
}

#[test]
fn focus_and_recording_discard_all_editors_but_preferences_stay_local() {
    let mut q = Queue::default();
    let mut apps = [editor(1), editor(2)];
    next(&mut q, &mut apps, 0);
    apps[0].snap.battery = Some(10);
    apps[1].notify_map(DONGLE, 2);
    assert_eq!(tick(&mut q, &mut apps, 0, true, false), None);
    assert_eq!(next(&mut q, &mut apps, 500), None);
    apps[1].recorder = Some(Recorder::new(0));
    apps[0].notify_map(DONGLE, 1);
    apps[1].snap.battery = Some(10);
    assert_eq!(next(&mut q, &mut apps, 700), None);
    apps[1].recorder = None;
    assert_eq!(next(&mut q, &mut apps, 1200), None);
    apps[1].test_notice_preferences(Options::default());
    apps[0].notify_map(DONGLE, 3);
    apps[1].notify_map(DONGLE, 5);
    let Some(Delivery::Notice(title, text)) = next(&mut q, &mut apps, 1400) else {
        panic!()
    };
    assert!(title.ends_with("(1)"));
    assert_eq!(text, "Keymap 3");
    assert_eq!(next(&mut q, &mut apps, 2400), None);
}

#[test]
fn a_receiver_child_move_retires_the_old_battery_and_delayed_events() {
    let mut q = Queue::default();
    let mut app = editor(1);
    let unit = Unit::new(DOCK, b"receiver", 1);
    app.devices.current = Some((unit, 1));
    app.pid = DOCK;
    app.hardware.arrivals = [(DOCK, unit)].into();
    app.hardware.connected = vec![DOCK];
    let inventory = |data| crate::pairing::Inventory::read(&mut dock(data)).unwrap();
    app.hardware
        .receiver_slots
        .insert(DOCK, inventory([2, 1, 0, DONGLE as u8, 0, 255, 255]));
    let mut apps = [app];
    next(&mut q, &mut apps, 0);
    assert_eq!(apps[0].notices.power.get(&DOCK), Some(&(11, false)));
    apps[0].notify_map(DOCK, 2);
    apps[0]
        .hardware
        .receiver_slots
        .insert(DOCK, inventory([2, 0, 255, 255, 1, 0, DONGLE as u8]));
    apps[0].snap.battery = Some(8);
    assert_eq!(next(&mut q, &mut apps, 300), None);
    assert_eq!(apps[0].notices.power.get(&DOCK), Some(&(8, false)));
    assert_eq!(next(&mut q, &mut apps, 1400), None);
}

//! Script the worker queue and draw only the recovery dialog, without
//! starting a worker, a temperature reader or a desktop notification.
use super::*;
use crate::catalog::{Control, Value, system::cooling::session::Status};

const PID: u16 = 0x02e0;
const FAILURE: &str = "Automatic fan control stopped.\nTemperature sampling was interrupted\nCheck fan control immediately. Auto could not be confirmed for CPU, Battery 2\nRead the current fan settings.";

#[test]
fn a_failed_tick_expires_only_the_matching_fan_readings_and_keeps_the_pending_read() {
    let (mut app, script) = App::scripted(&Context::default());
    let blade = Unit::new(PID, b"blade", 2);
    app.devices.current = Some((blade, 2));
    app.hardware.connected = vec![PID];
    app.hardware.arrivals.insert(PID, blade);
    app.hardware.selected = Some(PID);
    let setting = serde_json::from_value(serde_json::json!({
        "pid": PID, "battery": false, "adapter": [17,17], "code": 0,
        "fans": [{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
        "limits": null, "levels": null
    }))
    .unwrap();
    let rows = vec![
        (
            Control::PerformanceMode,
            Ok(Value::PerformanceMode(setting)),
        ),
        (
            Control::SystemFans,
            Ok(Value::SystemFans([1000, 1200, 0, 0])),
        ),
        (Control::BladeBrightness, Ok(Value::Brightness(127))),
    ];
    app.hardware.received(PID, Ok(rows.clone()));
    app.hardware.readings[2].2 = Some(Value::Brightness(208));
    let before = app.hardware.readings.clone();
    let running = Status {
        plan: Default::default(),
        profile: "Work".into(),
        setting,
        temps: Default::default(),
        readings: None,
        curve: true,
        pad_rpm: None,
    };
    script.deliver(None, Reply::Cooling(Default::default()));
    app.replies();
    assert_eq!(app.hardware.readings, before);
    assert!(app.desk.cooling_alerts.is_empty());
    script.deliver(None, Reply::Cooling([(PID, running)].into()));
    // A late failure needs attention but cannot alter a replacement's data.
    let old = Unit::new(PID, b"blade", 1);
    for arrival in [None, Some(old)] {
        script.deliver(None, Reply::CoolingStopped(PID, arrival, FAILURE.into()));
    }
    app.replies();
    assert_eq!(app.hardware.readings, before);
    assert!(app.hardware.fan_rules.contains_key(&PID));
    assert_eq!(app.desk.cooling_alerts.len(), 2);

    app.send(Job::Inspect(PID));
    let Some((id, Job::Inspect(PID), Some(unit))) = script.next_request() else {
        panic!("expected an inspection");
    };
    assert_eq!(unit, blade);
    script.deliver(
        None,
        Reply::CoolingStopped(PID, Some(blade), FAILURE.into()),
    );
    script.deliver(None, Reply::Cooling(Default::default()));
    app.replies();
    assert_eq!(app.pending, Some(id));
    assert!(app.hardware.pending_read(PID));
    assert!(app.hardware.fan_rules.is_empty());
    assert_eq!(app.desk.cooling_alerts.len(), 3);
    assert_eq!(
        app.desk.cooling_alerts.back().unwrap(),
        &format!("{} (2)\n{FAILURE}", PRODUCTS[&PID].name)
    );
    for (_, read, draft) in &app.hardware.readings[..2] {
        assert_eq!(read.as_ref().unwrap_err(), "Read the current fan settings.");
        assert!(draft.is_none());
    }
    assert_eq!(app.hardware.readings[2], before[2]);
    script.deliver(Some(id), Reply::Controls(PID, Ok(rows)));
    app.replies();
    assert_eq!(app.hardware.readings, before);
    assert!(app.pending.is_none() && script.next_request().is_none());
}

#[test]
fn a_background_blade_alert_reaches_the_muted_foreground_before_an_unrelated_dialog() {
    let ctx = Context::default();
    let (main, script) = App::scripted(&ctx);
    let mut window = Window::create(|| main);
    let blade = Unit::new(PID, b"blade", 1);
    let mouse = Unit::new(WIRED, b"mouse", 2);
    window.main.hardware.units.push(mouse);
    window.main.hardware.arrivals.insert(PID, blade);
    let other = 0x02b7;
    window.main.hardware.connected = vec![PID, other];
    window.main.hardware.selected = Some(other);
    window.main.hardware.received(
        other,
        Ok(vec![(
            Control::SystemFans,
            Ok(Value::SystemFans([1500; 4])),
        )]),
    );
    let unrelated = window.main.hardware.readings.clone();
    let (mut app, _peer) = App::scripted(&ctx);
    app.devices.current = Some((mouse, 1));
    app.page = Screen::Product;
    app.desk.hide_notices = true;
    app.info("previous");
    window.peers.insert(mouse, Box::new(app));
    window.active = Some(mouse);
    script.deliver(
        None,
        Reply::CoolingStopped(PID, Some(blade), FAILURE.into()),
    );
    window.main.replies();
    window.synchronize(&ctx, false);
    assert_eq!(window.main.hardware.readings, unrelated);
    assert!(window.main.desk.cooling_alerts.is_empty());
    window.foreground(|app| {
        let expected = notice(format!("{}\n{FAILURE}", PRODUCTS[&PID].name));
        let mut frame =
            |events| test_input::frame(&ctx, 380., events, |ui| app.info_dialog(ui.ctx()));
        for _ in 0..3 {
            frame(vec![]);
        }
        let shown = frame(vec![]);
        test_input::label(&shown, &expected);
        let close = test_input::label(&shown, tr("Close"));
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(close),
                test_input::button(close, PointerButton::Primary, pressed),
            ]);
        }
        assert!(app.desk.cooling_alerts.is_empty());
        assert_eq!(app.desk.message.as_deref(), Some("previous"));
    });
}

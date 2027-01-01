//! Message ordering, live sessions, device identity and timer behavior.
use super::*;
use schedule::wait_for_matrix;
use unsynapsed_engine::hotkeys::TRIGGER_LIFETIME;

#[test]
fn a_background_battery_poll_yields_to_the_original_message_in_order() {
    let (tx, messages) = channel();
    let mut inbox = schedule::Inbox::new(&messages);
    let due = Instant::now();
    let receive = |inbox: &mut schedule::Inbox| {
        inbox.receive(
            due,
            #[cfg(windows)]
            (false, 0),
            #[cfg(windows)]
            || false,
        )
    };
    assert!(!inbox.waiting());
    for id in [17, 18] {
        tx.send(Message::from(Request {
            id: RequestId(id),
            job: Job::Discover,
            arrival: None,
        }))
        .unwrap();
    }
    assert!(inbox.waiting());
    assert!(inbox.waiting());
    assert!(inbox.has_queued());
    for id in [17, 18] {
        let Ok(Message::Request(request)) = receive(&mut inbox) else {
            panic!("A queued job must win over a due timer")
        };
        assert_eq!(request.id, RequestId(id));
        assert!(!inbox.has_queued());
    }
    assert!(matches!(
        receive(&mut inbox),
        Err(RecvTimeoutError::Timeout)
    ));
    drop(tx);
    assert!(inbox.waiting());
    assert!(!inbox.has_queued());
    assert!(matches!(
        receive(&mut inbox),
        Err(RecvTimeoutError::Disconnected)
    ));
}
#[test]
fn fresh_input_samples_use_the_scanned_mouse_or_receiver_arrival() {
    use crate::catalog::units::{self, Scope, Unit};
    for (pid, master) in [
        (0xb9, 0xb9),
        (0x90, 0x271),
        (0x2c9, DOCK),
        (0x75, 0x904),
        (0xa23, 0xa21),
    ] {
        let mut state = Session::default();
        if pid != master {
            assert!(crate::pairing::carries(master, pid));
            state.radios.insert(pid, master);
        }
        assert!(state.input_battery_arrival(pid).is_none());
        let unit = Unit::new(master, b"attached", 1);
        state.arrivals.insert(master, unit);
        Scope::primary().run(|| {
            on_unit(state.input_battery_arrival(pid), || {
                assert_eq!(units::selected(), Some(unit));
                assert!(!units::accepts(master, || Some(Unit::new(
                    master,
                    b"attached",
                    2
                ))));
                assert!(!units::accepts(master, || Some(Unit::new(
                    master, b"other", 1
                ))));
            });
            assert_eq!(units::selected(), None);
        });
    }
    for unit in [Unit::paired(0xba, b"BLE"), Unit::new(0x570, b"audio", 1)] {
        let mut state = Session::default();
        state.arrivals.insert(unit.pid, unit);
        assert!(state.input_battery_arrival(unit.pid).is_none());
    }
}

#[test]
fn inspection_cannot_open_a_replacement_between_inventory_scans() {
    use crate::catalog::units::{self, Scope, Unit};
    let pid = 0xa8;
    let original = Unit::new(pid, b"same port", 1);
    let replacement = Unit::new(pid, b"same port", 2);
    let mut state = Session::default();
    state.arrivals.insert(pid, original);
    let job = Job::Inspect(pid);
    let request = Request {
        id: RequestId(1),
        arrival: job.arrival_pid().and_then(|p| state.arrival(p)),
        job,
    };
    assert!(state.current_request(&request));
    // Inventory still names the original. A fresh HID open already
    // sees the replacement. Exercise the real scope without opening it.
    Scope::primary().run(|| {
        on_unit(request.arrival, || {
            assert!(units::accepts(pid, || Some(original)));
            assert!(!units::accepts(pid, || Some(replacement)));
        })
    });
}

#[test]
fn xbox_return_must_not_follow_a_lost_or_replaced_usb_attachment() {
    use crate::catalog::{gamepad::xbox, units::Unit};
    let pid = 0xa4c;
    let unit = Unit::new(pid, b"pad", 1);
    let (control, value) = xbox::sample_polling(pid);
    let mut action = xbox::Request::review(unit, control, value).unwrap();
    action.approve();
    let mut request = Request {
        id: RequestId(1),
        job: Job::ReturnXbox(action),
        arrival: Some(unit),
    };
    let mut state = Session::default();
    state.usb.push(pid);
    state.arrivals.insert(pid, unit);
    assert_eq!(request.job.arrival_pid(), Some(pid));
    assert!(state.current_request(&request));
    request.arrival = None;
    assert!(!state.current_request(&request));
    let replacement = Unit::new(pid, b"pad", 2);
    request.arrival = Some(replacement);
    state.arrivals.insert(pid, replacement);
    assert!(!state.current_request(&request));
    assert!(matches!(aborted(request.job,"gone".into()),Reply::XboxReturn(u,Err(_)) if u==unit));
}

#[test]
fn controller_pulse_requires_the_same_attachment_and_returns_pairing_cancellation() {
    use crate::catalog::{
        gamepad::{lighting::PID, pulse},
        units::Unit,
    };
    let unit = Unit::new(PID, b"controller", 1);
    let source = pulse::Source::from_readings(unit, pulse::sample()).unwrap();
    let (lease, action) = pulse::Lease::begin(source, pulse::Strength::Low);
    let tag = action.tag();
    let request = Request {
        id: RequestId(1),
        job: Job::ControllerPulse(action),
        arrival: Some(unit),
    };
    let mut state = Session::default();
    state.usb.push(PID);
    state.arrivals.insert(PID, unit);
    assert_eq!(request.job.arrival_pid(), Some(PID));
    assert!(state.current_request(&request));
    state.arrivals.insert(PID, Unit::new(PID, b"controller", 2));
    assert!(!state.current_request(&request));
    assert!(matches!(reject_for_pairing(request.job),Reply::ControllerPulse(id,Err(_)) if id==tag));
    drop(lease);
}

#[test]
fn controller_led_scope_survives_cancellation_without_retargeting() {
    use crate::catalog::{
        gamepad::lighting::{self, PID},
        units::Unit,
    };
    let unit = Unit::new(PID, b"controller", 1);
    let (_, _, view) = lighting::sample(unit);
    let mut edit = view.brightness(75).unwrap().unwrap();
    assert!(edit.approve(view));
    let write = Job::ControllerLed(edit);
    assert!(write.writes_lighting());
    assert_eq!(write.lighting_pid(None), Some(PID));
    assert!(!Job::ControllerLed(lighting::Request::read(view.source())).writes_lighting());
    let mut request = Request {
        id: RequestId(1),
        job: Job::ControllerLed(lighting::Request::read(view.source())),
        arrival: Some(unit),
    };
    let mut state = Session::default();
    state.usb.push(PID);
    state.arrivals.insert(PID, unit);
    assert_eq!(request.job.arrival_pid(), Some(PID));
    assert!(state.current_request(&request));
    request.arrival = None;
    assert!(!state.current_request(&request));
    let other = Unit::new(PID, b"controller", 2);
    request.arrival = Some(other);
    state.arrivals.insert(PID, other);
    assert!(!state.current_request(&request));
    assert!(
        matches!(aborted(request.job,"gone".into()), Reply::ControllerLed(u,false,Err(_)) if u==unit)
    );
}

#[test]
fn camera_defaults_require_the_same_usb_arrival_as_the_open_editor() {
    use crate::catalog::units::Unit;
    let pid = 0xe0a;
    let unit = Unit::new(pid, b"desk", 1);
    let mut state = Session::default();
    state.arrivals.insert(pid, unit);
    state.usb.push(pid);
    let mut request = Request {
        id: RequestId(1),
        arrival: Some(unit),
        job: Job::CameraDefaults(unit),
    };
    assert_eq!(request.job.arrival_pid(), Some(pid));
    assert!(state.current_request(&request));
    request.arrival = None;
    assert!(!state.current_request(&request));
    let other = Unit::new(pid, b"desk", 2);
    state.arrivals.insert(pid, other);
    request.arrival = Some(other);
    assert!(!state.current_request(&request));
    assert!(
        matches!(aborted(request.job, "expired".into()), Reply::CameraDefaults(u, Err(_)) if u == unit)
    );
}

#[test]
fn camera_view_expires_on_power_change_or_replug_before_dispatch() {
    use crate::catalog::{
        camera::{Framing, Views, shortcut::Action},
        units::Unit,
    };
    let pid = 0xe08;
    let unit = Unit::new(pid, b"desk", 1);
    let mut state = Session::default();
    state.arrivals.insert(pid, unit);
    state.usb.push(pid);
    let mut prefs = Default::default();
    Views::save(pid, &mut prefs, Framing::draft(pid).unwrap());
    let views = Views::get(pid, Some(&prefs));
    let action = Action::new(unit, "Desk", views, 1)
        .unwrap()
        .request(unit, "Desk", views)
        .unwrap();
    let job = Job::CameraView {
        action,
        generation: 1,
    };
    assert_eq!(job.arrival_pid(), Some(pid));
    assert!(job.current_power((false, 1)));
    assert!(!job.current_power((true, 1)));
    assert!(!job.current_power((false, 2)));
    let mut request = Request {
        id: RequestId(1),
        arrival: Some(unit),
        job,
    };
    assert!(state.current_request(&request));
    request.arrival = None;
    assert!(!state.current_request(&request));
    let other = Unit::new(pid, b"desk", 2);
    state.arrivals.insert(pid, other);
    request.arrival = Some(other);
    assert!(!state.current_request(&request));
    assert!(
        matches!(aborted(request.job, "expired".into()), Reply::CameraView(u, Err(_)) if u == unit)
    );
}

#[test]
fn editor_reads_reviews_and_followups_keep_the_arrival() -> Result<()> {
    use crate::catalog::{
        Change, Control, Value, onboard, quick_lighting,
        units::{Scope, Unit},
    };
    let pid = 0x99;
    let old = Unit::new(pid, b"mouse", 1);
    let (_, plan) = Scope::Device(old).run(onboard::button_slot_sample)?;
    let target = plan.target();
    assert_eq!(target.pid, pid);
    let pad = onboard::joystick::PID;
    let slot = Slot::named(1, "Example");
    for (id, job) in [
        (pid, Job::Inspect(pid)),
        (pid, Job::Button(target, None, None)),
        (pid, Job::StoreButton(plan)),
        (
            pid,
            Job::Change(Change {
                pid,
                control: Control::Polling(0x1f),
                previous: Value::Polling(500),
                next: Value::Polling(1000),
            }),
        ),
        (pid, Job::Memory(onboard::Request::Inspect(pid))),
        (0xa8, Job::Wheel(0xa8, None)),
        (
            0x2b3,
            Job::Oled(Box::new(crate::catalog::oled::Request::read(0x2b3, None))),
        ),
        (
            0xaa,
            Job::ReviewStaticColor(quick_lighting::StaticColor {
                pid: 0xaa,
                slot: slot.clone(),
                profile: "Example".into(),
                color: [1, 2, 3],
            }),
        ),
        (
            pad,
            Job::SelectMap(
                pad,
                slot,
                crate::bindings::keymaps::Action::Hold(2),
                104.into(),
                ShortcutPress {
                    at: DevicePress::Key(PressTime::now()),
                    generation: 0,
                },
            ),
        ),
    ] {
        let mut state = Session::default();
        let first = Unit::new(id, b"mouse", 1);
        let twin = Unit::new(id, b"second", 1);
        assert_eq!(job.profile_pid(), Some(id));
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: Some(first),
        };
        state.usb.push(id);
        state.arrivals.insert(id, first);
        assert!(state.current_request(&request));
        state.arrivals.insert(id, Unit::new(id, b"mouse", 2));
        assert!(!state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        state.arrivals.clear();
        state.usb.clear();
        state.units.extend([first, twin]);
        assert!(!state.current_request(&request));
    }
    Ok(())
}

#[test]
fn a_wheel_write_requires_the_reviewed_usb_connection() {
    use crate::catalog::units::Unit;
    let pid = 0xa8;
    let mut state = Session::default();
    state.usb.push(pid);
    let mut request = Request {
        id: RequestId(1),
        job: Job::Wheel(
            pid,
            Some(Box::new(crate::wheel::Change {
                before: crate::wheel::Snapshot {
                    wheel: Default::default(),
                    slot: crate::model::Slot::named(1, "Default"),
                    accel: Some(false),
                    custom: false,
                    browser: false,
                },
                wanted: Default::default(),
                accel: true,
                browser: false,
                high_resolution: false,
            })),
        ),
        arrival: None,
    };
    assert_eq!(request.job.arrival_pid(), Some(pid));
    assert!(!state.current_request(&request));
    let unit = Unit::new(pid, b"mouse", 1);
    request.arrival = Some(unit);
    state.arrivals.insert(pid, unit);
    assert!(state.current_request(&request));
    state.arrivals.insert(pid, Unit::new(pid, b"mouse", 2));
    assert!(!state.current_request(&request));
}

#[test]
fn receiver_child_editor_pins_the_master_even_in_a_numbered_workspace() {
    use crate::catalog::{
        onboard,
        units::{self, Scope, Unit},
    };
    let pid = 0xa8;
    let first = Unit::new(DOCK, b"receiver", 1);
    let next = Unit::new(DOCK, b"receiver", 2);
    let mut state = Session::default();
    state.usb.push(DOCK);
    state.radios.insert(pid, DOCK);
    state.arrivals.insert(DOCK, first);
    for job in [
        Job::Inspect(pid),
        Job::Memory(onboard::Request::Inspect(pid)),
        Job::Wheel(pid, None),
    ] {
        let mut request = Request {
            id: RequestId(1),
            arrival: job.arrival_pid().and_then(|p| state.arrival(p)),
            job,
        };
        assert_eq!(request.arrival, Some(first));
        assert!(state.current_request(&request));
        Scope::Device(first).run(|| {
            on_unit(request.arrival, || {
                assert!(units::accepts(DOCK, || Some(first)));
                assert!(!units::accepts(DOCK, || Some(next)));
                assert!(!units::accepts(pid, || Some(first.endpoint(pid))));
            });
            assert_eq!(units::selected(), Some(first));
        });
        state.arrivals.insert(DOCK, next);
        assert!(!state.current_request(&request));
        state.arrivals.insert(DOCK, first);
        state.radios.remove(&pid);
        assert!(!state.current_request(&request));
        state.radios.insert(pid, DOCK);
        request.arrival = None;
        assert!(!state.current_request(&request));
    }
}

#[test]
fn independent_panel_and_board_discovery_do_not_borrow_a_usb_scope() {
    use crate::catalog::display;
    for pid in [display::STANDARD, display::FAST, 0x030a] {
        let mut state = Session::default();
        state.usb.push(pid);
        let job = Job::Inspect(pid);
        if display::supported(pid) {
            assert_eq!(job.profile_pid(), None);
        }
        assert!(state.current_request(&Request {
            id: RequestId(1),
            job,
            arrival: None
        }));
    }
}

#[test]
fn firmware_requires_the_exact_paired_kitty_v3_and_explicit_bluetooth_scan() {
    use crate::catalog::{firmware::Target, units::Unit};
    let mut state = Session::default();
    let pid = 0x05aa;
    let unit = Unit::paired(pid, b"first");
    let target = Target { pid, via: None };
    let mut request = Request {
        id: RequestId(1),
        job: Job::Firmware(target),
        arrival: Some(unit),
    };
    assert!(target.readable());
    assert!(!state.current_request(&request));
    state.usb.push(pid);
    state.arrivals.insert(pid, unit);
    assert!(state.current_request(&request));
    for wrong in [Unit::paired(pid, b"second"), Unit::new(pid, b"first", 1)] {
        state.arrivals.insert(pid, wrong);
        assert!(!state.current_request(&request));
    }
    request.arrival = state.arrival(pid);
    assert!(!state.current_request(&request));
    assert!(
        !Target {
            pid,
            via: Some(DOCK)
        }
        .readable()
    );
}

#[test]
fn firmware_reads_require_the_selected_usb_arrival_including_paired_docks() {
    use crate::catalog::{firmware::Target, units::Unit};
    for (pid, via) in [
        (0xa8, None),
        (0xa8, Some(0xa4)),
        (0xe7, Some(DOCK)),
        (DOCK, None),
    ] {
        let mut state = Session::default();
        let master = via.unwrap_or(pid);
        let unit = Unit::new(master, b"first", 1);
        let mut request = Request {
            id: RequestId(1),
            job: Job::Firmware(Target { pid, via }),
            arrival: None,
        };
        assert_eq!(request.job.arrival_pid(), Some(master));
        assert_eq!(request.job.profile_pid(), None);
        if via == Some(0xa4) {
            state.radios.insert(pid, master);
        }
        state.usb.push(master);
        state.arrivals.insert(master, unit);
        assert!(!state.current_request(&request));
        request.arrival = Some(unit);
        assert!(state.current_request(&request));
        state
            .arrivals
            .insert(master, Unit::new(master, b"first", 2));
        assert!(!state.current_request(&request));
        state
            .arrivals
            .insert(master, Unit::new(master, b"second", 1));
        assert!(!state.current_request(&request));
        let bluetooth = Unit::paired(master, b"first");
        state.arrivals.insert(master, bluetooth);
        request.arrival = Some(bluetooth);
        assert!(!state.current_request(&request));
    }
}

#[cfg(windows)]
#[test]
fn windows_support_check_is_bound_to_the_selected_keypad() {
    use crate::catalog::units::Unit;
    let pid = 0x022b;
    let seen = Unit::new(pid, b"keypad", 1);
    let mut request = Request {
        id: RequestId(1),
        job: Job::InputSupport(pid),
        arrival: Some(seen),
    };
    let mut state = Session::default();
    assert!(!state.current_request(&request));
    state.arrivals.insert(pid, seen);
    assert!(state.current_request(&request));
    state.arrivals.insert(pid, Unit::new(pid, b"keypad", 2));
    assert!(!state.current_request(&request));
    request.arrival = None;
    assert!(!state.current_request(&request));
}

#[test]
fn polling_and_surface_commands_require_the_reviewed_usb_arrival() {
    use crate::catalog::{Change, Control, Value, calibration::surfaces, restore, units::Unit};

    let pid = 0x6e;
    let mouse = Unit::new(pid, b"mouse", 1);
    let rate = Rule {
        pid,
        desktop: 1000,
        fullscreen: 500,
    };
    let active = Status {
        rule: rate,
        slot: 0,
        rate: Some(1000),
        live_selector: true,
    };
    let change = Change {
        pid,
        control: Control::Polling(0x1f),
        previous: Value::Polling(1000),
        next: Value::Polling(500),
    };
    let (_handle, measure) = surfaces::Request::new(
        pid,
        surfaces::Mat {
            landing: None,
            key: "Cloth".into(),
            level: 2,
            sample: None,
        },
    );
    for job in [
        Job::ManualRate(change, None),
        Job::Change(change),
        Job::Polling(rate, None),
        Job::ReviseRate(active, rate),
        Job::StopRate(pid, 0),
        Job::RestoreSettings(Box::new(
            restore::Request::polling_activation(mouse, None, None, None).unwrap(),
        )),
        Job::SampleSurface(measure),
    ] {
        let mut state = Session::default();
        state.usb.push(pid);
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: None,
        };
        assert!(!state.current_request(&request));
        state.arrivals.insert(pid, mouse);
        assert!(!state.current_request(&request));
        request.arrival = Some(mouse);
        assert!(state.current_request(&request));
        state.arrivals.insert(pid, Unit::new(pid, b"mouse", 2));
        assert!(!state.current_request(&request));
        let bt = Unit::paired(pid, b"mouse");
        state.arrivals.insert(pid, bt);
        request.arrival = Some(bt);
        assert!(!state.current_request(&request));
    }
}

#[test]
fn paired_guest_cannot_authorize_a_direct_calibration_listener() {
    use crate::catalog::{calibration::surfaces, units::Unit};
    let pid = 0x7d;
    let receiver = Unit::new(0x271, b"shared", 1);
    assert!(crate::pairing::carries(receiver.pid, pid));
    let mut state = Session::default();
    state.usb.push(receiver.pid);
    state.radios.insert(pid, receiver.pid);
    state.arrivals.insert(receiver.pid, receiver);
    let (_handle, measure) = surfaces::Request::new(
        pid,
        surfaces::Mat {
            landing: None,
            key: "Desk".into(),
            level: 5,
            sample: None,
        },
    );
    assert!(!state.current_request(&Request {
        id: RequestId(1),
        job: Job::SampleSurface(measure),
        arrival: Some(receiver),
    }));
}

#[test]
fn smart_dimming_requires_the_reviewed_mouse_or_receiver_before_dispatch() {
    use crate::catalog::{Change, Control, Value, units::Unit};
    let accepted = |state: &Session, pid, arrival| {
        let request = Request {
            id: RequestId(1),
            arrival,
            job: Job::Change(Change {
                pid,
                control: Control::SmartDimming,
                previous: Value::SmartDimming(false, 25),
                next: Value::SmartDimming(true, 25),
            }),
        };
        let rejected = std::cell::Cell::new(false);
        let dispatch = state.preflight(request, (false, 0), &|id, reply| {
            assert_eq!(id, RequestId(1));
            assert!(matches!(reply, Reply::Controls(p, Err(_)) if p == pid));
            assert!(!rejected.replace(true));
        });
        assert_eq!(dispatch.is_none(), rejected.get());
        dispatch.is_some()
    };
    for (pid, receiver, eligible) in [
        (0xaa, None, true),
        (0xab, Some(crate::pairing::DOCK_PRO), true),
        (0xab, None, false),
        (0xab, Some(DOCK), false),
        (0xcd, None, true),
        (0xcd, Some(DOCK), true),
        (0xcd, Some(0x1234), false),
        (0xce, None, false),
    ] {
        let master = receiver.unwrap_or(pid);
        let original = Unit::new(master, b"port", 1);
        let mut state = Session::default();
        state.usb.push(master);
        if let Some(rx) = receiver {
            state.radios.insert(pid, rx);
        }
        // HID enumeration can succeed when the physical arrival is missing.
        assert!(!accepted(&state, pid, None));
        assert!(!accepted(&state, pid, Some(original)));
        state.arrivals.insert(master, original);
        assert!(!accepted(&state, pid, None));
        assert_eq!(accepted(&state, pid, Some(original)), eligible);
        assert!(!accepted(&state, pid, Some(Unit::new(master, b"twin", 1))));
        if receiver.is_some() {
            assert!(!accepted(&state, pid, Some(original.endpoint(pid))));
            state.usb.push(pid);
            assert!(!accepted(&state, pid, Some(original)));
            state.usb.pop();
        }
        state.usb.push(master);
        assert!(!accepted(&state, pid, Some(original)));
        state.usb.pop();
        state.lighting_disabled = true;
        assert!(!accepted(&state, pid, Some(original)));
        state.lighting_disabled = false;
        state.arrivals.insert(master, Unit::new(master, b"port", 2));
        assert!(!accepted(&state, pid, Some(original)));
        for bad in [original.persistent(), Unit::paired(master, b"port")] {
            state.arrivals.insert(master, bad);
            assert!(!accepted(&state, pid, Some(bad)));
        }
    }
}

#[test]
fn polling_must_still_belong_to_the_selected_receiver_and_child() {
    use crate::catalog::units::Unit;
    let pid = 0xb7;
    let master = crate::pairing::HYPERPOLLING;
    let receiver = Unit::new(master, b"receiver", 1);
    let mut state = Session::default();
    state.usb.push(master);
    state.radios.insert(pid, master);
    state.arrivals.insert(master, receiver);
    let rule = Rule {
        pid,
        desktop: 1000,
        fullscreen: 4000,
    };
    let mut request = Request {
        id: RequestId(1),
        job: Job::Polling(rule, None),
        arrival: Some(receiver),
    };
    assert!(state.current_request(&request));
    request.arrival = Some(receiver.endpoint(pid));
    assert!(!state.current_request(&request));
    request.arrival = Some(receiver);
    state
        .arrivals
        .insert(master, Unit::new(master, b"receiver", 2));
    assert!(!state.current_request(&request));
    state.arrivals.insert(master, receiver);
    state.usb.push(pid);
    assert!(!state.current_request(&request));
    state.usb.pop();
    request.job = Job::ReviseRate(
        Status {
            rule: Rule { pid: 0xaa, ..rule },
            slot: 0,
            rate: Some(1000),
            live_selector: false,
        },
        rule,
    );
    assert!(!state.current_request(&request));
    request.job = Job::StopRate(pid, 0);
    state.radios.clear();
    assert!(!state.current_request(&request));
}

#[test]
fn replug_or_different_master_invalidates_a_queued_activation() {
    use crate::catalog::units::Unit;
    let old = Unit::new(DOCK, b"receiver", 1);
    let mut state = Session::default();
    let job = Job::Open(DONGLE);
    state.radios.insert(DONGLE, DOCK);
    state.arrivals.insert(DOCK, old);
    assert!(state.on_arrival(&job, old));
    let rule = Rule {
        pid: DONGLE,
        desktop: 1000,
        fullscreen: 4000,
    };
    let revise = Job::ReviseRate(
        Status {
            rule,
            slot: 1,
            rate: Some(1000),
            live_selector: true,
        },
        Rule {
            desktop: 500,
            ..rule
        },
    );
    assert!(state.on_arrival(&revise, old));
    state.arrivals.insert(DOCK, Unit::new(DOCK, b"receiver", 2));
    assert!(!state.on_arrival(&revise, old));
    assert!(!state.on_arrival(&job, old));
    state.arrivals.insert(DOCK, old);
    state.radios.clear();
    assert!(!state.on_arrival(&job, old));
}
#[test]
fn a_fan_change_cannot_follow_a_replacement_pad() {
    use crate::catalog::{
        units::Unit,
        vent::{PAD, session},
    };
    let old = Unit::new(PAD, b"pad", 1);
    let mut state = Session::default();
    state.arrivals.insert(PAD, old);
    let mut request = Request {
        id: RequestId(1),
        job: Job::Fans(Box::new(session::Request {
            pid: PAD,
            profile: "test".into(),
            start: Some(Default::default()),
        })),
        arrival: None,
    };
    assert!(!state.current_request(&request));
    request.arrival = Some(old);
    assert!(state.current_request(&request));
    state.arrivals.insert(PAD, Unit::new(PAD, b"pad", 2));
    assert!(!state.current_request(&request));
}
fn queued_worker() -> (Worker, Receiver<Message>) {
    let (mut worker, script) = Worker::scripted();
    worker.last_id = u64::MAX;
    (worker, script.commands)
}
#[cfg(windows)]
#[test]
fn hybrid_handover_never_blocks_the_worker_or_loses_ui_completion() -> Result<()> {
    use crate::catalog::{Change, Control, Value, units::Unit};
    use crate::game_input::hybrid::physical::AfterHybrid;
    use std::cell::RefCell;

    for pid in [0x02b3, 0x02b4] {
        let unit = Unit::new(pid, b"keyboard", 1);
        let replacement = Unit::new(pid, b"keyboard", 2);
        let job = || {
            Job::Change(Change {
                pid,
                control: Control::GameMode { live: true },
                previous: Value::Toggle(true),
                next: Value::Toggle(false),
            })
        };
        for outcome in [
            "ok",
            "failed",
            "cancelled",
            "late cancel",
            "cancel before dispatch",
            "power",
            "resumed",
            "timeout",
            "replaced",
            "stop",
            "disconnect",
            "sleep while queued",
        ] {
            let (mut worker, commands) = queued_worker();
            worker.last_id = 40;
            let power = (false, 5);
            let after = AfterHybrid::new(unit, power.1);
            let arrival = if outcome == "replaced" {
                replacement
            } else {
                unit
            };
            let id = worker.submit_after_hybrid(job(), Some(arrival), after.clone())?;
            assert_eq!(id, RequestId(41));
            let Message::AfterHybrid(ticket) = commands.try_recv()? else {
                panic!("Missing Hybrid handover")
            };
            let completed = RefCell::new(Vec::new());
            let finish = |id, _| completed.borrow_mut().push(id);
            let mut inbox = schedule::Inbox::new(&commands);
            let deadline = ticket.deadline;
            assert!(
                ticket
                    .resume(Instant::now(), power, &mut inbox.deferred, &finish)
                    .is_none()
            );
            if outcome == "replaced" {
                assert!(inbox.deferred.is_none());
                assert_eq!(completed.into_inner(), vec![id]);
                continue;
            }
            assert!(completed.borrow().is_empty());
            // A wake or the Guard stop command remains deliverable.
            worker.manage_lighting(false);
            assert!(inbox.waiting());
            assert!(!inbox.has_queued());
            assert!(matches!(
                inbox.receive(Instant::now(), power, || false)?,
                Message::Wake
            ));
            assert!(matches!(
                inbox.receive(Instant::now(), power, || false),
                Err(RecvTimeoutError::Timeout)
            ));
            assert!(inbox.deferred.is_some());
            if outcome == "cancelled" {
                after.cancel();
            }
            if outcome != "timeout" {
                after.finish(outcome != "failed");
            }
            if outcome == "late cancel" {
                after.cancel();
            }
            if matches!(outcome, "stop" | "disconnect" | "sleep while queued") {
                match outcome {
                    "stop" => drop(worker),
                    "disconnect" => worker.tx = channel().0,
                    _ => worker.manage_lighting(false),
                }
                let received = inbox.receive(Instant::now(), power, || false);
                match outcome {
                    "stop" => assert!(
                        matches!(&received, Ok(Message::Request(request)) if matches!(request.job, Job::Quit))
                    ),
                    "disconnect" => {
                        assert!(matches!(received, Err(RecvTimeoutError::Disconnected)))
                    }
                    _ => assert!(matches!(received, Ok(Message::Wake))),
                }
                inbox.cancel_on_stop(&received, outcome == "sleep while queued", &finish);
                assert!(!after.dispatch());
            } else {
                let ticket = if outcome == "timeout" {
                    inbox.deferred.take().unwrap()
                } else {
                    let Message::AfterHybrid(ticket) =
                        inbox.receive(Instant::now(), power, || false)?
                    else {
                        panic!("Missing handover after cleanup");
                    };
                    ticket
                };
                let now = if outcome == "timeout" {
                    deadline
                } else {
                    Instant::now()
                };
                // Power can change after receive and before dispatch.
                if outcome == "cancel before dispatch" {
                    after.cancel();
                }
                let power = match outcome {
                    "power" => (true, 6),
                    "resumed" => (false, 7),
                    _ => power,
                };
                let request = ticket.resume(now, power, &mut inbox.deferred, &finish);
                if outcome == "ok" {
                    let request =
                        request.expect("successful cleanup should release the original request");
                    assert_eq!(request.id, id);
                    assert_eq!(request.arrival, Some(unit));
                    assert!(!after.dispatch());
                    assert!(completed.borrow().is_empty());
                    let mut session = Session::default();
                    session.arrivals.insert(pid, unit);
                    assert!(session.current_request(&request));
                    session.arrivals.insert(pid, replacement);
                    assert!(!session.current_request(&request));
                    continue;
                }
                assert!(request.is_none());
            }
            assert!(inbox.deferred.is_none());
            assert_eq!(completed.into_inner(), vec![id]);
        }
    }
    Ok(())
}
#[test]
fn rapid_device_lighting_handoff_waits_for_the_last_queued_change() -> Result<()> {
    use crate::catalog::units::Unit;
    let (worker, commands) = queued_worker();
    let receiver = Unit::new(DOCK, b"shared dock", 1);
    let peer = Unit::new(0x028d, b"keyboard", 1);
    let child = 0x00e8;
    let _guard = scenes::install_device_lighting(worker.device_lighting.clone());
    let mut state = Session {
        usb: vec![DOCK, peer.pid],
        arrivals: [(DOCK, receiver), (peer.pid, peer)].into(),
        radios: [(child, DOCK)].into(),
        ..Default::default()
    };
    state.reconcile_device_lighting();
    worker.manage_device_lighting(&[receiver.folder()].into());
    worker.manage_device_lighting(&Default::default());
    for _ in 0..2 {
        // An older job can still be at the head of the queue.
        state.reconcile_device_lighting();
        assert!(!scenes::device_pid_allowed(child));
        assert!(!state.device_lighting_allowed(DOCK));
        assert!(state.device_lighting_allowed(peer.pid));
        let Message::DeviceLighting(generation) = commands.try_recv()? else {
            panic!("Expected a lighting handoff");
        };
        scenes::finish_device_lighting(generation);
    }
    assert!(scenes::device_pid_allowed(child));
    assert!(state.device_lighting_allowed(DOCK));
    assert!(commands.try_recv().is_err());
    Ok(())
}

#[test]
fn rapid_lighting_toggles_cannot_revive_earlier_players_or_queued_requests() -> Result<()> {
    let (mut worker, commands) = queued_worker();
    let original = worker.lighting_disabled.clone();
    worker.manage_lighting(true);
    assert!(commands.try_recv().is_err());
    // Simulate a busy worker that cannot receive until both toggles end.
    for _ in 0..2 {
        worker.manage_lighting(false);
        worker.manage_lighting(true);
    }
    assert!(original.load(Ordering::Acquire));
    for disabled in [true, false] {
        assert!(matches!(commands.try_recv()?, Message::Wake));
        let Message::EnableLighting(next) = commands.try_recv()? else {
            panic!("Missing lighting handoff");
        };
        assert_eq!(next.load(Ordering::Acquire), disabled);
    }
    assert!(commands.try_recv().is_err());
    Ok(())
}
#[test]
fn listener_commands_and_shutdown_never_consume_a_ui_request_id() -> Result<()> {
    let (mut worker, commands) = queued_worker();
    assert!(worker.submit(Job::StopBrowser).is_err());
    let host = worker.input_mode();
    let target = foreground::Target {
        app: "example".into(),
        window: 0,
    };
    drop(host.legacy_keys(0x011a, &target)?);
    drop(worker);
    for _ in 0..2 {
        let Message::Request(request) = commands.try_recv()? else {
            panic!("Expected an input mode command");
        };
        assert_eq!(request.id, RequestId(0));
        assert!(matches!(
            request.job,
            Job::InputMode(input_mode::Command::Legacy(_))
        ));
    }
    assert!(matches!(
        commands.try_recv()?,
        Message::Request(r) if matches!(r.job, Job::Quit)
    ));
    drop(commands);
    assert!(host.legacy_keys(0x011a, &target).is_err());
    Ok(())
}

#[test]
fn controller_calibration_requires_a_direct_usb_arrival_through_save() {
    use crate::catalog::{
        gamepad::calibration::{Action, Part},
        units::Unit,
    };
    let pid = 0xa75;
    for action in [
        Action::Test,
        Action::Begin(Part::LeftTrigger),
        Action::Read(7),
        Action::Next(7),
        Action::Save(7),
    ] {
        let mut state = Session::default();
        let mut request = Request {
            id: RequestId(1),
            job: Job::Controller(pid, action),
            arrival: None,
        };
        assert_eq!(request.job.arrival_pid(), Some(pid));
        assert_eq!(request.job.profile_pid(), None);
        assert_eq!(state.current_request(&request), action == Action::Test);
        let first = Unit::new(pid, b"port", 1);
        state.arrivals.insert(pid, first);
        assert!(!state.current_request(&request));
        request.arrival = Some(first);
        assert!(state.current_request(&request));
        state.arrivals.insert(pid, Unit::new(pid, b"port", 2));
        assert!(!state.current_request(&request));
        let wireless = Unit::paired(pid, b"port");
        request.arrival = Some(wireless);
        state.arrivals.insert(pid, wireless);
        assert!(!state.current_request(&request));
    }
}

#[test]
fn disconnected_sensitivity_does_not_consult_power_or_start_a_clutch() {
    let mut clutch = None;
    let request = sensitivity::Request {
        sensor: sensitivity::Sensor::new(0xa8).unwrap(),
        action: sensitivity::Action::OnTheFly,
        trigger: sensitivity::Trigger::Manual([800; 2], [900; 2]),
        expected: Some(1),
        expected_key: None,
        power_generation: 0,
    };
    let (reply, status) = Session::default().apply_sensitivity(request, None, &mut clutch, || {
        panic!("A disconnected gesture cannot sample desktop power")
    });
    assert!(matches!(reply, Reply::Sensitivity(Err(e)) if e == "The target mouse disconnected."));
    assert!(status.is_none() && clutch.is_none());
}

#[test]
fn expired_backlight_and_keymap_presses_do_not_reach_device_dispatch() {
    use crate::bindings::keymaps::Action;
    use crate::catalog::{onboard::joystick::PID, units::Unit};

    let expired = PressTime::from(Instant::now() - TRIGGER_LIFETIME);
    let backlight = backlight::Request {
        pid: 0x0228,
        action: backlight::Action::Toggle,
        expected: None,
        identity: None,
    };
    let slot = Slot::named(1, "Example");
    for (at, power, fresh) in [
        (DevicePress::Key(expired), (false, 7), false),
        (DevicePress::Key(PressTime::now()), (false, 7), true),
        // A resume alone or a lost listener can change the generation
        // without consuming any of the original press deadline.
        (DevicePress::Key(PressTime::now()), (false, 8), false),
        (DevicePress::Key(PressTime::now()), (true, 8), false),
        (DevicePress::Stand(expired), (false, 7), true),
        (DevicePress::Stand(expired), (false, 9), false),
    ] {
        let at = ShortcutPress { at, generation: 7 };
        for job in [
            Job::Backlight(backlight, at),
            Job::SelectMap(PID, slot.clone(), Action::Select(2), 104.into(), at),
            Job::SelectMap(PID, slot.clone(), Action::Hold(2), 104.into(), at),
        ] {
            let pid = job.arrival_pid().unwrap();
            let unit = Unit::new(pid, b"original", 1);
            let state = Session {
                usb: vec![pid],
                arrivals: [(pid, unit)].into(),
                ..Default::default()
            };
            let request = Request {
                id: RequestId(1),
                job,
                arrival: Some(unit),
            };
            assert!(state.current_request(&request));
            let reply = std::cell::Cell::new(false);
            let accepted = state.preflight(request, power, &|_, error| {
                assert!(matches!(
                    error,
                    Reply::Backlight(_, Err(_)) | Reply::Memory(_, Err(_))
                ));
                assert!(!reply.replace(true));
            });
            assert_eq!(accepted.is_some(), fresh);
            assert_eq!(reply.get(), !fresh);
        }
    }
}

#[test]
fn a_queued_brightness_burst_cannot_cross_a_resume() {
    let state = Session::default();
    for (age, power, fresh) in [
        (0, (false, 7), true),
        (0, (false, 8), false),
        // Pending sleep still applies the separate per-output checks.
        (0, (true, 8), true),
        (0, (true, 9), false),
        (301, (true, 8), false),
        (301, (false, 7), false),
    ] {
        let mut turns = crate::brightness::Turns::default();
        assert!(turns.push(backlight::Action::Up));
        let request = Request {
            id: RequestId(13),
            job: Job::GlobalBrightness(
                crate::brightness::Request {
                    turns,
                    targets: Default::default(),
                },
                ShortcutPress {
                    at: DevicePress::Brightness(
                        (Instant::now() - Duration::from_millis(age)).into(),
                    ),
                    generation: 7,
                },
            ),
            arrival: None,
        };
        let reply = std::cell::Cell::new(false);
        let accepted = state.preflight(request, power, &|id, result| {
            assert_eq!(id, RequestId(13));
            assert!(matches!(result, Reply::GlobalBrightness(r) if r.applied.is_empty() && r.errors.len() == 1));
            assert!(!reply.replace(true));
        });
        assert_eq!(accepted.is_some(), fresh);
        assert_eq!(reply.get(), !fresh);
    }
}

#[test]
fn power_revokes_queued_gestures_before_releasing_the_active_clutch() {
    use crate::catalog::{buttons, units::Unit};
    use sensitivity::{Action, Trigger};
    use std::{cell::Cell, sync::Arc};

    let pid = 0xa8;
    let sensor = sensitivity::Sensor::new(pid).unwrap();
    let unit = Unit::new(pid, b"mouse", 1);
    let mut state = Session::default();
    state.arrivals.insert(pid, unit);
    let target = buttons::Target {
        pid,
        id: 4,
        shift: false,
    };
    // Deliberately do not notify the UI. Both registrations are still live.
    let owner = Arc::new(());
    let wheel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let make = |action, trigger| {
        Job::Sensitivity(sensitivity::Request {
            sensor,
            action,
            trigger,
            expected: Some(1),
            expected_key: Some(Slot::named(1, "Default")),
            power_generation: 7,
        })
    };
    let preflight = |job, power| {
        let request = Request {
            id: RequestId(3),
            job,
            arrival: Some(unit),
        };
        let finished = Cell::new(false);
        let accepted = state.preflight(request, power, &|id, reply| {
            assert_eq!(id, RequestId(3));
            assert!(matches!(
                reply,
                Reply::Sensitivity(Err(_)) | Reply::Button(_, Err(_), _, None)
            ));
            assert!(!finished.replace(true));
        });
        assert_eq!(finished.get(), accepted.is_none());
        accepted
    };
    for action in [Action::Increase, Action::Clutch([400; 2])] {
        let at = Instant::now() - TRIGGER_LIFETIME;
        let stale = make(
            action,
            Trigger::Registered(104, Arc::downgrade(&owner), DevicePress::Key(at.into())),
        );
        assert!(preflight(stale, (false, 7)).is_none());
        let revoked = make(
            action,
            Trigger::Registered(104, Default::default(), DevicePress::Key(PressTime::now())),
        );
        assert!(preflight(revoked, (false, 7)).is_none());
    }
    // The stand can run an earlier action before the linked DPI shortcut.
    for (age, fresh) in [(TRIGGER_LIFETIME, true), (Duration::from_secs(3), false)] {
        let press = DevicePress::Stand((Instant::now() - age).into());
        let job = make(
            Action::Increase,
            Trigger::Registered(104, Arc::downgrade(&owner), press),
        );
        assert_eq!(preflight(job, (false, 7)).is_some(), fresh);
    }
    for power in [(true, 7), (true, 8), (false, 8), (false, 9), (false, 7)] {
        // Blocked, prepare, resume-only, a full sleep/wake batch, unchanged.
        let fresh = power == (false, 7);
        for job in [
            make(
                Action::Increase,
                Trigger::Registered(
                    104,
                    Arc::downgrade(&owner),
                    DevicePress::Key(PressTime::now()),
                ),
            ),
            make(
                Action::Clutch([400; 2]),
                Trigger::Registered(
                    105,
                    Arc::downgrade(&owner),
                    DevicePress::Key(PressTime::now()),
                ),
            ),
            make(Action::OnTheFly, Trigger::Manual([800; 2], [900; 2])),
            make(
                Action::OnTheFly,
                Trigger::Wheel(106.into(), Arc::downgrade(&wheel), 1, 100),
            ),
            Job::Button(
                target,
                None,
                Some(buttons::WheelReview {
                    key: Some(Slot::named(1, "Default")),
                    power_generation: 7,
                }),
            ),
        ] {
            let dpi = matches!(job, Job::Sensitivity(_));
            let accepted = preflight(job, power);
            assert_eq!(accepted.is_some(), fresh);
            assert_eq!(
                accepted.is_some_and(|r| r.job.ends_clutch(sensor.model)),
                fresh && dpi
            );
        }
        let focus = foreground::Target {
            app: "example".into(),
            window: 0,
        };
        assert!(
            preflight(
                make(
                    Action::Clutch([400; 2]),
                    Trigger::Focus(
                        focus,
                        Arc::downgrade(&owner),
                        crate::pairing::radio::InputSource {
                            arrival: unit,
                            child: None
                        }
                    )
                ),
                power
            )
            .is_some()
        );
        assert!(preflight(Job::Button(target, None, None), power).is_some());
    }
}

#[test]
fn an_unidentified_editor_cannot_adopt_a_new_mouse_keyboard_or_guest() -> Result<()> {
    use crate::catalog::{PRODUCTS, units::Unit};
    use crate::product::Profiles;
    let profiles = Profiles::default();
    let mouse = 0xa8;
    let plan = side_buttons::Plan::manual(
        &PRODUCTS[&mouse],
        &profiles,
        &profiles.selected,
        Some(6),
        None,
        &[],
        true,
    )?
    .unwrap();
    for job in [
        Job::Actuation(actuation::Request {
            pid: 0x2e5,
            gate: None,
            edit: None,
        }),
        Job::LiveButtons(side_buttons::Request { plan, focus: None }),
    ] {
        let pid = job.arrival_pid().unwrap();
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: None,
        };
        let mut state = Session::default();
        assert!(!state.current_request(&request));
        state.usb.push(pid);
        assert!(state.current_request(&request));
        let unit = Unit::new(pid, b"new", 2);
        state.arrivals.insert(pid, unit);
        assert!(!state.current_request(&request));
        request.arrival = Some(unit);
        assert!(state.current_request(&request));

        if pid == mouse {
            let receiver = Unit::new(0x271, b"shared", 3);
            assert!(crate::pairing::carries(receiver.pid, pid));
            state.usb = vec![receiver.pid];
            state.arrivals.clear();
            state.radios.insert(pid, receiver.pid);
            request.arrival = None;
            assert!(!state.current_request(&request));
            state.arrivals.insert(receiver.pid, receiver);
            assert!(!state.current_request(&request));
            request.arrival = Some(receiver);
            assert!(state.current_request(&request));
        }
    }
    Ok(())
}

#[test]
fn queued_game_overrides_require_the_reviewed_child_slot() -> Result<()> {
    use crate::catalog::{PRODUCTS, units::Unit};
    use crate::product::{Assignment, Layers};
    let mouse = 0xa8;
    let dock = Unit::new(DOCK, b"receiver", 1);
    let mut state = Session::default();
    state.radios.insert(mouse, DOCK);
    state.arrivals.insert(DOCK, dock);
    let target = foreground::Target {
        app: "example".into(),
        window: 0,
    };
    let mut layers = Layers::default();
    layers[0].insert(
        "side-2-KEY_2".into(),
        Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        },
    );
    let plan = side_buttons::Plan::for_profile(&PRODUCTS[&mouse], &layers, Some(6))?.unwrap();
    let inventory = |slots| crate::pairing::Inventory::read(&mut crate::simulation::dock(slots));
    let first = inventory([2, 1, 0, 0xa8, 1, 2, 0x5c])?;
    let source = crate::pairing::radio::InputSource {
        arrival: dock,
        child: Some((mouse, 0, 2)),
    };
    for job in [
        Job::LiveButtons(side_buttons::Request {
            plan,
            focus: Some((target.clone(), Default::default(), source)),
        }),
        Job::Sensitivity(sensitivity::Request {
            sensor: sensitivity::Sensor::new(mouse).unwrap(),
            action: sensitivity::Action::Clutch([800; 2]),
            trigger: sensitivity::Trigger::Focus(target.clone(), Default::default(), source),
            expected: Some(1),
            expected_key: None,
            power_generation: 0,
        }),
    ] {
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: Some(dock),
        };
        state.receiver_slots.insert(DOCK, first);
        state.arrivals.insert(DOCK, dock);
        assert!(state.current_request(&request));
        for (slots, allowed) in [
            ([2, 1, 0, 0xa8, 0, 2, 0x5c], true),
            ([2, 1, 2, 0x5c, 1, 0, 0xa8], false),
            ([2, 0, 0, 0xa8, 1, 2, 0x5c], false),
            ([2, 1, 0, 0xcd, 1, 2, 0x5c], false),
        ] {
            state.receiver_slots.insert(DOCK, inventory(slots)?);
            assert_eq!(state.current_request(&request), allowed, "{slots:?}");
        }
        state.receiver_slots.clear();
        assert!(!state.current_request(&request));
        // Even if a new inventory replaced both cached inputs, it cannot
        // replace the unit that was part of the foreground approval.
        let next = Unit::new(DOCK, b"receiver", 2);
        state.receiver_slots.insert(DOCK, first);
        state.arrivals.insert(DOCK, next);
        request.arrival = Some(next);
        assert!(!state.current_request(&request));
    }
    Ok(())
}

#[test]
fn linked_input_requires_the_queued_mouse_or_receiver_arrival() -> Result<()> {
    use crate::catalog::{PRODUCTS, buttons, units::Unit};
    use crate::product::{Assignment, Layers};
    let pid = 0xa8;
    let target = foreground::Target {
        app: "example".into(),
        window: 0,
    };
    let mut layers = Layers::default();
    layers[0].insert(
        "side-2-KEY_2".into(),
        Assignment {
            binding: Binding::new(ActionKind::Disabled),
            name: None,
        },
    );
    let plan = side_buttons::Plan::for_profile(&PRODUCTS[&pid], &layers, Some(6))?.unwrap();
    let direct = Unit::new(pid, b"mouse", 1);
    let source = crate::pairing::radio::InputSource {
        arrival: direct,
        child: None,
    };
    let buttons = Job::LiveButtons(side_buttons::Request {
        plan,
        focus: Some((target.clone(), Default::default(), source)),
    });
    let dpi = |action, trigger| {
        Job::Sensitivity(sensitivity::Request {
            sensor: sensitivity::Sensor::new(pid).unwrap(),
            action,
            trigger,
            expected: Some(1),
            expected_key: None,
            power_generation: 0,
        })
    };
    use sensitivity::{Action, Trigger};
    let clutch = Action::Clutch([800; 2]);
    for job in [
        buttons,
        Job::Button(
            buttons::Target {
                pid,
                id: 4,
                shift: false,
            },
            None,
            Some(buttons::WheelReview {
                key: Some(Slot::named(1, "Default")),
                power_generation: 0,
            }),
        ),
        dpi(clutch, Trigger::Focus(target, Default::default(), source)),
        dpi(clutch, Trigger::Key(104)),
        dpi(Action::Increase, Trigger::Key(105)),
        dpi(
            Action::OnTheFly,
            Trigger::Wheel(104.into(), Default::default(), 1, 100),
        ),
        dpi(Action::OnTheFly, Trigger::Manual([800; 2], [1000; 2])),
    ] {
        let mut state = Session::default();
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: None,
        };
        assert_eq!(request.job.profile_pid(), Some(pid));
        if matches!(request.job, Job::Sensitivity(_) | Job::Button(..)) {
            for wrong in [
                Unit::paired(pid, b"paired"),
                Unit::new(DOCK, b"unrelated", 1),
            ] {
                state.arrivals.insert(pid, wrong);
                request.arrival = Some(wrong);
                assert!(!state.current_request(&request));
            }
            request.arrival = None;
        }
        state.arrivals.insert(pid, direct);
        assert!(!state.current_request(&request));
        request.arrival = Some(direct);
        assert!(state.current_request(&request));
        let wheel = matches!(
            &request.job,
            Job::Button(..)
                | Job::Sensitivity(sensitivity::Request {
                    trigger: Trigger::Wheel(..),
                    ..
                })
        );
        for master in [DOCK, 0xcf] {
            let receiver = Unit::new(master, b"receiver", 1);
            state.radios.insert(pid, master);
            state.arrivals.insert(master, receiver);
            assert!(!state.current_request(&request));
            request.arrival = Some(receiver);
            let focused = matches!(
                &request.job,
                Job::LiveButtons(_)
                    | Job::Sensitivity(sensitivity::Request {
                        trigger: Trigger::Focus(..),
                        ..
                    })
            );
            assert_eq!(state.current_request(&request), !wheel && !focused);
            for peer in [[0, 2, 0x5c], [1, 2, 0x5c], [0, 255, 255]] {
                let [awake, hi, lo] = peer;
                let mut link = crate::simulation::dock([2, 1, 0, 0xa8, awake, hi, lo]);
                link.pid = master;
                state
                    .receiver_slots
                    .insert(master, crate::pairing::Inventory::read(&mut link)?);
                assert_eq!(
                    state.current_request(&request),
                    !focused && (!wheel || hi == 255)
                );
            }
            state
                .arrivals
                .insert(master, Unit::new(master, b"receiver", 2));
            assert!(!state.current_request(&request));
        }
    }
    Ok(())
}

#[test]
fn local_macro_review_requires_the_same_direct_arrival_after_dispatch() -> Result<()> {
    use crate::{
        catalog::{PRODUCTS, units::Unit},
        product::Profiles,
    };
    let pid = 0x85;
    let old = Unit::new(pid, b"mouse", 1);
    let new = Unit::new(pid, b"mouse", 2);
    let profiles = Profiles::default();
    let plan =
        side_buttons::Plan::manual(&PRODUCTS[&pid], &profiles, "Default", None, None, &[], true)?
            .unwrap();
    let mut request = Request {
        id: RequestId(1),
        job: Job::ActivateButtons(Box::new(side_buttons::Activation::new(
            plan,
            old,
            "Default".into(),
        ))),
        arrival: None,
    };
    let mut state = Session::default();
    state.arrivals.insert(pid, old);
    assert!(!state.current_request(&request));
    request.arrival = Some(old);
    assert!(state.current_request(&request));
    assert!(request.job.ends_clutch(pid));
    assert!(!request.job.ends_clutch(WIRED));
    state.arrivals.insert(pid, new);
    assert!(!state.current_request(&request));
    request.arrival = Some(new);
    assert!(!state.current_request(&request));
    state.radios.insert(pid, DOCK);
    let receiver = Unit::new(DOCK, b"receiver", 1);
    state.arrivals.insert(DOCK, receiver);
    request.arrival = Some(receiver);
    assert!(!state.current_request(&request));
    assert!(matches!(
        aborted(request.job, String::new()),
        Reply::LiveButtons(Err(_))
    ));
    Ok(())
}

#[test]
fn emote_and_system_audio_jobs_keep_the_original_usb_arrival() {
    use crate::catalog::{emote, levels, units::Unit};
    for (pid, job) in [
        (emote::PID, Job::Emote(Some(emote::Animation::default()))),
        (
            0x524,
            Job::SystemAudio(levels::Request {
                pid: 0x524,
                flow: levels::Flow::Playback,
                edit: None,
            }),
        ),
    ] {
        assert_eq!(job.profile_pid(), Some(pid));
        let old = Unit::new(pid, b"same port", 1);
        let new = Unit::new(pid, b"same port", 2);
        let mut state = Session::default();
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: Some(old),
        };
        assert!(!state.current_request(&request));
        state.arrivals.insert(pid, old);
        assert!(state.current_request(&request));
        state.arrivals.insert(pid, new);
        assert!(!state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
    }
    assert_eq!(Job::Emote(None).profile_pid(), None);
}

#[test]
fn linked_game_presets_cannot_follow_a_replug_or_a_changed_receiver() {
    use crate::catalog::{game_audio, units::Unit};
    let pid = 1383;
    let old = Unit::new(pid, b"headset", 1);
    let new = Unit::new(pid, b"headset", 2);
    let request = |unit| Request {
        id: RequestId(1),
        job: Job::GamePresets([((pid, game_audio::Output), (unit, "Movie".into()))].into()),
        arrival: None,
    };
    let mut state = Session::default();
    state.arrivals.insert(pid, old);
    let queued = request(old);
    assert!(state.current_request(&queued));
    state.arrivals.insert(pid, new);
    assert!(!state.current_request(&queued));
    assert!(state.current_request(&request(new)));
    let receiver = Unit::new(DOCK, b"receiver", 1);
    state.radios.insert(pid, DOCK);
    state.arrivals.insert(DOCK, receiver);
    assert!(!state.current_request(&request(new)));
    assert!(state.current_request(&request(receiver)));
    state.arrivals.remove(&DOCK);
    assert!(!state.current_request(&request(receiver)));
}

#[test]
fn dock_transitions_update_at_full_charge_without_waiting_for_the_next_sample() {
    use std::{cell::Cell, rc::Rc};
    let power = Rc::new(Cell::new((255, 0, 0)));
    let input = power.clone();
    let mut s = Session {
        link: Some(crate::simulation::power_reports(move || input.get())),
        observed_slot: Some(1),
        ..Default::default()
    };
    assert!(matches!(
        s.tick(),
        Some(Reply::Tick(
            Some(100),
            crate::catalog::Charge::Known(false),
            ..
        ))
    ));
    assert!(s.tick().is_none());
    for charging in [true, false] {
        power.set((255, u8::from(charging), u8::from(charging)));
        assert!(
            matches!(s.tick(), Some(Reply::Tick(Some(100), c, ..)) if c.active()==Some(charging))
        );
    }
    power.set((254, 0, 0));
    s.last_power = Some(Instant::now() - POWER_INTERVAL);
    assert!(matches!(
        s.tick(),
        Some(Reply::Tick(
            Some(99),
            crate::catalog::Charge::Known(false),
            ..
        ))
    ));
    power.set((254, 255, 1));
    assert!(matches!(
        s.tick(),
        Some(Reply::Tick(
            Some(99),
            crate::catalog::Charge::Unavailable,
            _,
            _
        ))
    ));
    power.set((254, 1, 1));
    s.last_power = Some(Instant::now() - POWER_INTERVAL);
    assert!(matches!(
        s.tick(),
        Some(Reply::Tick(
            Some(99),
            crate::catalog::Charge::Known(true),
            ..
        ))
    ));
}

#[test]
fn unplugging_is_detected_before_a_full_scan_is_due() {
    let mut s = Session {
        link: Some(crate::simulation::mock(false)),
        last_scan: Some(Instant::now()),
        usb: vec![0xa7, DOCK],
        power: (Some(100), crate::catalog::Charge::Known(true)),
        ..Default::default()
    };
    assert!(!s.needs_scan(&[0xa7, DOCK]));
    assert!(s.needs_scan(&[DOCK]));
    assert!(s.scan_usb(Default::default()).usb.is_empty());
    assert!(s.link.is_none());
    assert_eq!(s.power, (None, crate::catalog::Charge::Unavailable));
    assert!(s.needs_scan(&[DOCK]));
}
#[cfg(target_os = "linux")]
#[test]
fn raptor_port_change_triggers_a_scan_even_with_the_same_model() {
    let pid = crate::catalog::display::FAST;
    let s = Session {
        raptors: crate::catalog::display::Ports {
            usb: vec!["test-a".into(), "test-b".into()],
            panels: 2,
        },
        last_scan: Some(Instant::now()),
        usb: vec![pid],
        ..Default::default()
    };
    assert!(s.needs_scan(&[pid]));
}
#[test]
fn background_messages_cannot_complete_other_work() {
    let mut pending = Some(RequestId(9));
    for completed in [
        None,
        Some(RequestId(8)),
        Some(RequestId(9)),
        Some(RequestId(9)),
    ] {
        let message = Delivery {
            completed,
            reply: Reply::Error("independent".into()),
            status: None,
            write: None,
        };
        let expected = pending.is_some() && completed == pending;
        assert_eq!(message.finish(&mut pending), expected);
        if completed != Some(RequestId(9)) {
            assert_eq!(pending, Some(RequestId(9)))
        }
    }
    assert_eq!(pending, None);
}
#[test]
fn aborted_profile_reads_complete_the_waiting_review() {
    assert!(matches!(
        reject_for_pairing(Job::Memory(crate::catalog::onboard::Request::Inspect(0xa8))),
        Reply::Memory(0xa8, Err(_))
    ));
    assert!(matches!(
        aborted(Job::Inspect(0xa8), "lost".into()),
        Reply::Controls(0xa8, Err(_))
    ));
}
#[test]
fn missing_receiver_review_rejects_only_the_matching_pairing_action() {
    let modes = input_mode::Modes::default();
    let mut reviewed = None;
    let mut check = |job| {
        let request = Request {
            id: RequestId(1),
            job,
            arrival: Some(crate::catalog::units::Unit::new(DOCK, b"receiver", 1)),
        };
        receiver::reject_stale(&mut reviewed, &request, &modes)
    };
    assert!(check(Job::InspectDock(DOCK)).is_none());
    assert!(matches!(
        check(Job::Pair(DOCK, crate::pairing::Kind::Mouse)),
        Some(Reply::Paired(Err(_)))
    ));
    assert!(matches!(
        check(Job::Unpair(DOCK, 0xa8)),
        Some(Reply::Unpaired(Err(_)))
    ));
    assert!(check(Job::StopPairing).is_none());
}

#[test]
fn a_partial_restore_still_publishes_the_current_polling_rules() {
    let mut state = Session::default();
    let unit = crate::catalog::units::Unit::new(0xa8, b"mouse", 1);
    for result in [Ok(1), Err("lighting failed".into())] {
        let updates = std::cell::RefCell::new(Vec::new());
        let send = |reply| updates.borrow_mut().push(reply);
        state.editor_updates(&Reply::SettingsRestored(unit, result, None), false, &send);
        state.editor_updates(&Reply::Acknowledged, false, &send);
        assert!(matches!(
            updates.borrow().as_slice(),
            [Reply::Polling(pid, rules, message)]
                if *pid == unit.pid && rules.is_empty() && message.is_empty()
        ));
    }
}

#[test]
fn pairing_does_not_swallow_requests_or_queue_writes() {
    assert!(matches!(
        reject_for_pairing(Job::Discover),
        Reply::Products(Err(_), true)
    ));
    assert!(matches!(
        reject_for_pairing(Job::PrepareDelete(2)),
        Reply::Error(_)
    ));
    assert!(matches!(
        reject_for_pairing(Job::InspectDock(DOCK)),
        Reply::Dock(Err(_))
    ));
}
#[test]
fn explicit_write_failures_are_distinct_from_read_errors() {
    let mut worker = Worker::start(Default::default());
    let apply = worker
        .submit(Job::Apply(Area::Wheel, Box::default(), Default::default()))
        .unwrap();
    let upload = worker
        .submit(Job::Upload(Sequence::default(), None))
        .unwrap();
    let read = worker.submit(Job::ReadKeys(DOCK, BTreeMap::new())).unwrap();
    for expected in [apply, upload, read] {
        let deadline = Instant::now() + Duration::from_secs(3);
        let event = loop {
            let event = worker
                .rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if event.completed.is_some() {
                break event;
            }
        };
        assert_eq!(event.completed, Some(expected));
        if expected != read {
            assert!(
                matches!(event.reply, Reply::WriteFailed(msg) if msg.contains("Connect the mouse first"))
            );
        } else {
            assert!(matches!(event.reply, Reply::Error(_)));
        }
    }
}
#[test]
fn shutdown_drains_both_sides_of_a_lighting_release_in_order() -> Result<()> {
    // Hold the first wake so the whole sequence is queued before either
    // display request can run. A stop is allowed even during the release.
    let gate = Arc::new(std::sync::Mutex::new(()));
    let wait = gate.clone();
    // On early return release the gate before dropping the worker joins it.
    let mut worker;
    let paused = gate.lock().unwrap();
    worker = Worker::start(Wake::new(move || drop(wait.lock().unwrap())));
    let first = worker.submit(Job::StopBrowser)?;
    let push = || {
        Job::Emote(Some(crate::catalog::emote::Animation {
            frames: Vec::new(),
            ..Default::default()
        }))
    };
    let before = worker.submit(push())?;
    let release = worker.release_lighting(LightingRelease::All, Instant::now() + TICK);
    let during = worker.submit(push())?;
    let stop = worker.submit(Job::Emote(None))?;
    let replies = std::mem::replace(&mut worker.rx, channel().1);
    drop(paused);
    drop(worker); // Queues Quit and joins the worker.

    assert_eq!(release.try_recv()?, Ok(()));
    let mut completed = replies.try_iter().filter(|d| d.completed.is_some());
    let ack = completed.next().unwrap();
    assert_eq!(ack.completed, Some(first));
    assert!(matches!(ack.reply, Reply::Acknowledged));
    for id in [before, during] {
        let cancelled = completed.next().unwrap();
        assert_eq!(cancelled.completed, Some(id));
        assert_eq!(cancelled.write, Some(WriteEvidence::NotSent));
        assert!(
            matches!(cancelled.reply, Reply::Emote(Err(e)) if e == "Lighting operation cancelled")
        );
    }
    let stopped = completed.next().unwrap();
    assert_eq!(stopped.completed, Some(stop));
    assert!(matches!(stopped.reply, Reply::Emote(Ok(_))));
    assert!(completed.next().is_none());
    Ok(())
}
#[test]
fn a_burst_of_wakes_and_stale_reads_preserves_request_order_through_shutdown() -> Result<()> {
    let gate = Arc::new(std::sync::Mutex::new(()));
    let wait = gate.clone();
    let mut worker;
    let paused = gate.lock().unwrap();
    worker = Worker::start(Wake::new(move || drop(wait.lock().unwrap())));
    let mut expected = Vec::new();
    for _ in 0..32 {
        // Wakes and listener updates consume no completion. A stale read
        // must finish once, ahead of both the stop and the editor reply.
        worker.manage_lighting(false);
        worker.manage_lighting(true);
        worker.submit(Job::Turns(Vec::new()))?;
        let read = worker.submit(Job::ReadSlots(0xa7))?;
        let stop = worker.submit(Job::StopPairing)?;
        let editor = worker.submit(Job::StopOled(0xa7))?;
        expected.push((read, stop, editor));
    }
    let replies = std::mem::replace(&mut worker.rx, channel().1);
    drop(paused);
    drop(worker);

    let mut completed = replies.try_iter().filter(|d| d.completed.is_some());
    for (read, stop, editor) in expected {
        let stale = completed.next().unwrap();
        assert_eq!(stale.completed, Some(read));
        assert_eq!(stale.write, Some(WriteEvidence::NotSent));
        assert!(matches!(stale.reply, Reply::Slots(0xa7, Err(_))));
        let ack = completed.next().unwrap();
        assert_eq!(ack.completed, Some(stop));
        assert!(matches!(ack.reply, Reply::Acknowledged));
        let status = completed.next().unwrap();
        assert_eq!(status.completed, Some(editor));
        assert!(matches!(status.reply, Reply::OledStatus(ids) if ids.is_empty()));
    }
    assert!(completed.next().is_none());
    Ok(())
}

#[test]
fn idle_worker_queues_each_acknowledgment_before_waking_the_ui() {
    let (tx, wakes) = channel();
    let mut worker = Worker::start(Wake::new(move || {
        let _ = tx.send(());
    }));
    let a = worker.submit(Job::StopBrowser).unwrap();
    let b = worker.submit(Job::StopPairing).unwrap();
    assert_ne!(a, b);
    for expected in [a, b] {
        let deadline = Instant::now() + Duration::from_secs(3);
        let event = loop {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            let event = worker.rx.try_recv().unwrap();
            if event.completed.is_some() {
                break event;
            }
        };
        assert_eq!(event.completed, Some(expected));
        assert!(matches!(event.reply, Reply::Acknowledged));
    }
}
#[test]
fn direct_matrix_wait_handles_commands_shutdown_and_past_deadlines() {
    let (tx, rx) = std::sync::mpsc::channel();
    let due = Instant::now();
    tx.send(1).unwrap();
    assert_eq!(wait_for_matrix(&rx, due), Ok(1));
    assert_eq!(wait_for_matrix(&rx, due), Err(RecvTimeoutError::Timeout));
    tx.send(2).unwrap();
    let next = due + Duration::from_secs(1);
    assert_eq!(wait_for_matrix(&rx, next), Ok(2));
    drop(tx);
    assert_eq!(
        wait_for_matrix(&rx, next),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn direct_rows_count_transfer_time_once_and_never_catch_up_in_a_burst() {
    let interval = crate::studio::ambient::Rate::new(30).interval();
    let quiet = panel_quiet(interval, true);
    let start = Instant::now();
    let loaded = start + Duration::from_millis(25);
    assert_eq!(next_frame(start, loaded, interval, quiet), start + interval);
    let checked = start + Duration::from_millis(95);
    assert_eq!(
        next_frame(start, checked, interval, quiet),
        checked + interval / 5
    );
    assert_eq!(panel_quiet(interval, false), interval * 4 / 5);
    assert_eq!(panel_quiet(FRAME, true), Duration::from_millis(80));
    assert_eq!(panel_quiet(FRAME * 5, false), Duration::from_millis(80));
}

#[test]
fn animation_cadence_preserves_the_idle_budget_even_after_overruns() {
    let start = Instant::now();
    let quiet = Duration::from_millis(80);
    assert_eq!(
        next_frame(start, start + Duration::from_millis(12), FRAME, quiet),
        start + FRAME
    );
    let loaded = start + Duration::from_millis(72);
    assert_eq!(next_frame(start, loaded, FRAME, quiet), loaded + quiet);
    let overrun = start + Duration::from_millis(281);
    assert_eq!(next_frame(start, overrun, FRAME, quiet), overrun + quiet);
}
#[test]
fn selected_frame_rate_paces_ticks_above_and_below_the_default() {
    use crate::studio::ambient::Rate;
    let start = Instant::now();
    let wake = |fps: u8| {
        let interval = Rate::new(fps).interval();
        let quiet = FRAME.min(interval * 4 / 5);
        // Without a transfer the selected interval is the deadline.
        let idle = next_frame(start, start, interval, quiet) - start;
        // A loaded host waits for its quiet period after the last transfer.
        let loaded = start + Duration::from_millis(50);
        let late = next_frame(start, loaded, interval, quiet) - loaded;
        (idle, late)
    };
    assert_eq!(
        wake(30),
        (
            Duration::from_nanos(33_333_334),
            Duration::from_nanos(33_333_334) * 4 / 5
        )
    );
    assert_eq!(
        wake(15),
        (
            Duration::from_nanos(66_666_667),
            Duration::from_nanos(66_666_667) * 4 / 5
        )
    );
    // At five frames per second the frame interval still dominates a
    // transfer that ends well before it.
    assert_eq!(
        wake(5),
        (Duration::from_millis(200), Duration::from_millis(150))
    );
    // No picker rate is capped at the old ten frames per second.
    let fastest = wake(30).0;
    assert!(fastest < FRAME, "{fastest:?}");
}

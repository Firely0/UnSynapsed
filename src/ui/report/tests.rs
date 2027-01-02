//! No product is opened. Route and operation fixtures use only synthetic
//! inventory and replies. Offscreen tests inspect egui output commands.
use super::*;
use crate::worker::{Delivery, Inventory};
mod coverage;

fn connect(app: &mut App, pid: u16, arrival: u64) -> Unit {
    let unit = Unit::new(pid, b"synthetic-private-port", arrival);
    app.hardware.refresh(
        Ok(Inventory {
            usb: vec![pid],
            arrivals: [(pid, unit)].into(),
            ..Default::default()
        }),
        false,
    );
    app.hardware.select(pid);
    unit
}

fn report(app: &App, pid: u16) -> String {
    app.catalog_report_text(pid)
}

fn directory(slots: [u8; 7]) -> crate::pairing::Inventory {
    let mut dock = unsynapsed_engine::simulation::dock(slots);
    crate::pairing::Inventory::read(&mut dock).unwrap()
}

fn deliver(app: &mut App, job: Job, reply: Reply) {
    app.prepare_report(&job);
    let event = Delivery {
        completed: None,
        write: None,
        status: None,
        reply,
    };
    if let Some(completed) = app.report_reply(&event) {
        app.record_report(completed);
    }
}

#[test]
fn failed_open_uses_the_attempted_connection_and_never_parses_an_error() {
    let mut app = App::workspace(&Context::default());
    connect(&mut app, WIRED, 1);
    app.page = Screen::General;
    let private = "permission denied C:\\Users\\sensitive\\reports 05/88 device status 3";
    deliver(&mut app, Job::Open(WIRED), Reply::Error(private.into()));
    app.msg = private.into();
    let text = app.report_lines(app.report_device(None)).join("\n");
    assert!(text.contains("Connection = USB 1532:00E7"));
    assert!(text.contains("Operation = open device\nResult = failed\nDevice status = unknown"));
    assert!(text.contains("--check-device 00E7"));
    assert!(!text.contains("sensitive") && !text.contains("00F1"));
    app.pid = DONGLE;
    app.online = true;
    assert_eq!(app.report_device(None), Some(Device::Mouse(WIRED)));
    app.page = Screen::Performance;
    assert_eq!(app.report_device(None), Some(Device::Mouse(DONGLE)));
    connect(&mut app, WIRED, 2);
    assert!(!report(&app, WIRED).contains("open device"));
}

#[test]
fn inventory_failures_empty_scans_unknowns_and_stopped_workers_are_distinct() {
    let mut app = App::workspace(&Context::default());
    let text = |app: &App| app.report_lines(None).join("\n");
    assert!(text(&app).contains("Inventory = unknown"));
    app.hardware.refresh(Ok(Inventory::default()), false);
    assert_eq!(
        text(&app),
        format!(
            "{}\nOS = {}\nInventory = no devices\nOperation = inventory\nDevice status = unknown\nDiagnostic = UnSynapsed --inventory",
            build_label(option_env!("UNSYNAPSED_BUILD_SHA")),
            std::env::consts::OS
        )
    );
    let pid = 0xa8;
    connect(&mut app, pid, 1);
    app.switching
        .observe(pid, 3, Some(Slot::named(3, "Personal")));
    deliver(
        &mut app,
        Job::Inspect(pid),
        Reply::Controls(pid, Err("Private".into())),
    );
    assert!(report(&app, pid).contains("Active slot = 3\nOperation = read controls"));
    app.hardware.refresh(
        Err("Permission denied: /Users/Private A9:23:01".into()),
        false,
    );
    let failed = report(&app, pid);
    assert!(failed.contains("Inventory = failed") && failed.contains("Active slot = unknown"));
    assert!(
        failed.ends_with("--inventory")
            && !failed.contains("Private")
            && !failed.contains("read controls")
    );
    let unknown = report(&app, 0xfffe);
    assert!(
        unknown.contains("Model = unknown")
            && unknown.contains("FFFE")
            && unknown.ends_with("--inventory")
    );
    app.stopped = true;
    assert!(text(&app).contains("Inventory = worker stopped"));
}

#[test]
fn dock_sleep_history_waits_for_the_original_radio_directory_after_wake() {
    let (mut app, script) = App::scripted(&Context::default());
    let unit = connect(&mut app, DOCK, 4);
    app.pid = DOCK;
    app.online = true;
    app.snap.slot = 1;
    app.hardware.paired_routes.insert(DOCK);
    let directory = directory([2, 1, 0, DONGLE as u8, 0, 255, 255]);
    let check = unsynapsed_engine::lighting::SleepCheck {
        slot: 1,
        pairing: Some(directory),
        charging: true,
        zero_levels: Some(3),
        ..Default::default()
    };
    app.hardware.receiver_slots.insert(DOCK, directory);
    let scan = |ready: bool| {
        Reply::Products(
            Ok(Inventory {
                usb: vec![DOCK],
                arrivals: [(DOCK, unit)].into(),
                paired_routes: ready.then_some(DOCK).into_iter().collect(),
                receiver_slots: ready.then_some((DOCK, directory)).into_iter().collect(),
                ..Default::default()
            }),
            false,
        )
    };
    app.snap.rules.insert(
        Target::Dock,
        LightOptions {
            sleep_off: true,
            ..Default::default()
        },
    );
    let empty = report(&app, WIRED);
    assert!(empty.contains("Sleep rules now = mouse off, dock on"));
    assert!(empty.contains("Display rules now = mouse off, dock off"));
    assert!(empty.contains("Suspend check = no verified reading"));
    assert!(!empty.contains("Mouse before suspend"));
    app.snap.rules.insert(
        Target::Mouse,
        LightOptions {
            sleep_off: true,
            display: true,
            ..Default::default()
        },
    );
    script.deliver(None, Reply::DockSleep(Some((unit, check))));
    app.replies();
    assert_eq!(app.dock_sleep_report(), Some(check));
    for delivered_during_gap in [false, true] {
        script.deliver(None, scan(false));
        if delivered_during_gap {
            script.deliver(None, Reply::DockSleep(Some((unit, check))));
        }
        app.replies();
        assert!(app.dock_sleep_report().is_none());
        script.deliver(None, scan(true));
        app.replies();
        assert_eq!(app.dock_sleep_report(), Some(check));
    }
    for language in Language::ALL {
        let text = language.labels(|| report(&app, WIRED));
        assert!(text.contains("Sleep rules now = mouse on, dock on"));
        assert!(text.contains("Display rules now = mouse on, dock off"));
        assert!(text.contains("Mouse before suspend = docked or charging, 3 zones"));
        assert!(!text.contains("synthetic-private-port"));
        assert!(!text.contains("Suspend check = no verified reading"));
        assert!(
            !language
                .labels(|| report(&app, DOCK))
                .contains("Sleep rules now")
        );
    }
    // Even a same-path replug while the directory is missing expires it.
    app.hardware.receiver_slots.clear();
    app.hardware
        .arrivals
        .insert(DOCK, Unit::new(DOCK, b"synthetic-private-port", 5));
    app.recheck_device_context();
    app.hardware.arrivals.insert(DOCK, unit);
    app.hardware.receiver_slots.insert(DOCK, directory);
    app.recheck_device_context();
    assert!(app.dock_sleep_report().is_none());
    app.remember_dock_sleep(Some((unit, check)));
    app.hardware.receiver_slots.clear();
    app.snap.slot = 2;
    app.recheck_device_context();
    app.snap.slot = 1;
    app.hardware.receiver_slots.insert(DOCK, directory);
    assert!(app.dock_sleep_report().is_none());
}

#[test]
fn dedicated_cable_receiver_and_paired_mouse_keep_the_dock_separate() {
    let mut app = App::workspace(&Context::default());
    for (pid, connection) in [(WIRED, "USB cable"), (DONGLE, "HyperSpeed receiver")] {
        connect(&mut app, pid, 3);
        app.pid = pid;
        app.online = true;
        app.snap.slot = 2;
        app.snap.named_slot = Some(Slot::named(2, "Sensitive slot"));
        let text = report(&app, pid);
        assert!(text.contains("Model = Naga V3 Pro"));
        assert!(text.contains(connection) && text.contains("Active slot = 2"));
        assert!(text.ends_with(&format!("--check-device {pid:04X}")));
        assert!(!text.contains("Sensitive"));
    }
    let unit = connect(&mut app, DOCK, 4);
    app.pid = DOCK;
    app.snap.named_slot.as_mut().unwrap().identity = Some([0xac; 16]);
    app.hardware.paired_routes.insert(DOCK);
    app.page = Screen::Performance;
    app.hardware
        .receiver_slots
        .insert(DOCK, directory([2, 1, 0, DONGLE as u8, 0, 255, 255]));
    assert_eq!(app.report_device(None), Some(Device::Mouse(DOCK)));
    deliver(
        &mut app,
        Job::ReadKeys(DOCK, Default::default()),
        Reply::Error("private".into()),
    );
    let mouse = report(&app, WIRED);
    assert!(mouse.contains("Model = Naga V3 Pro"));
    assert!(mouse.contains("Radio 00E8 via Mouse Dock V2 Pro (USB 1532:00F1)"));
    assert!(mouse.contains("Active slot = 2\nOperation = read assignments"));
    assert!(mouse.ends_with("--check-device 00F1"));
    let reading = unsynapsed_engine::lighting::SleepCheck {
        slot: 2,
        identity: Some([0xac; 16]),
        pairing: app.hardware.receiver_slots.get(&DOCK).copied(),
        charging: true,
        zero_levels: Some(3),
        checked: 2,
        attempted: 1,
        confirmed: 1,
    };
    app.remember_dock_sleep(Some((unit, reading)));
    let check = report(&app, WIRED);
    assert!(check.contains("Mouse before suspend = docked or charging, 3 zones at zero brightness, effects checked 2, attempted 1, confirmed off 1"));
    assert!(!check.contains("Sensitive"));
    assert!(!report(&app, DOCK).contains("Mouse before suspend"));
    let mut incomplete = reading;
    incomplete.zero_levels = None;
    app.remember_dock_sleep(Some((unit, incomplete)));
    let check = report(&app, WIRED);
    assert!(
        check.contains(
            "final brightness unconfirmed, effects checked 2, attempted 1, confirmed off 1"
        )
    );
    assert!(!check.contains("zones at zero brightness"));
    incomplete.zero_levels = Some(1);
    app.remember_dock_sleep(Some((unit, incomplete)));
    assert!(report(&app, WIRED).contains("1 zone at zero brightness"));
    for identity in [None, Some([0xbd; 16])] {
        let mut stale = reading;
        stale.identity = identity;
        app.remember_dock_sleep(Some((unit, stale)));
        assert!(!report(&app, WIRED).contains("Mouse before suspend"));
    }
    app.remember_dock_sleep(Some((unit, reading)));
    app.remember_dock_sleep(None);
    assert!(!report(&app, WIRED).contains("Mouse before suspend"));
    app.remember_dock_sleep(Some((unit.persistent(), reading)));
    assert!(!report(&app, WIRED).contains("Mouse before suspend"));
    app.remember_dock_sleep(Some((unit, reading)));
    // The sensor may sleep as soon as the mouse touches the charger.
    // Its radio slot has not moved. Retain the receipt while dormant,
    // but only show it when the original mouse editor is available.
    app.hardware.paired_routes.clear();
    app.hardware
        .receiver_slots
        .insert(DOCK, directory([2, 0, 0, DONGLE as u8, 0, 255, 255]));
    app.online = false;
    app.recheck_device_context();
    assert!(app.report.before_sleep.is_some());
    assert!(app.dock_sleep_report().is_none());
    app.remember_dock_sleep(Some((unit, reading)));
    app.hardware.paired_routes.insert(DOCK);
    app.hardware
        .receiver_slots
        .insert(DOCK, reading.pairing.unwrap());
    app.online = true;
    app.hardware.plates.insert(DOCK, 12);
    app.recheck_device_context();
    assert!(report(&app, WIRED).contains("Mouse before suspend"));
    assert!(!report(&app, WIRED).contains("Operation = read assignments"));

    // A dormant scan has no plate. Remember the last known value across
    // that gap, but discard the receipt on a confirmed replacement.
    app.hardware.plates.remove(&DOCK);
    app.recheck_device_context();
    assert!(app.report.before_sleep.is_some());
    assert!(report(&app, WIRED).contains("Mouse before suspend"));
    app.hardware.plates.insert(DOCK, 6);
    app.recheck_device_context();
    assert!(app.report.before_sleep.is_none());

    app.remember_dock_sleep(Some((unit, reading)));
    assert!(app.dock_sleep_report().is_some());
    app.hardware
        .receiver_slots
        .insert(DOCK, directory([2, 0, 255, 255, 1, 0, DONGLE as u8]));
    app.recheck_device_context();
    assert!(!report(&app, WIRED).contains("Operation = read assignments"));
    assert!(app.report.before_sleep.is_none());
    app.remember_dock_sleep(Some((unit, reading)));
    assert!(app.report.before_sleep.is_none());
    app.hardware.receiver_slots.clear();
    app.page = Screen::DockLighting;
    assert_eq!(app.report_device(None), Some(Device::Catalog(DOCK)));
    let dock = report(&app, DOCK);
    assert!(dock.contains("Model = Mouse Dock V2 Pro"));
    assert!(dock.contains("Route = dock\nEndpoint identified = yes\nActive slot = unknown"));
    assert!(
        !dock.contains("Naga") && !dock.contains("assignments") && dock.ends_with("--inventory")
    );
    app.online = false;
    app.hardware.paired_routes.clear();
    deliver(
        &mut app,
        Job::DockLight(unit, None),
        Reply::DockLight(unit, false, Err("private".into())),
    );
    assert!(report(&app, DOCK).contains("Operation = read dock lighting"));
    assert!(!report(&app, WIRED).contains("read dock lighting"));
    app.online = true;
    app.hardware.paired_routes.insert(DOCK);
    let dock_edit = Job::Edit(
        DOCK,
        crate::device::EditTarget::Dock(2),
        Section::Lights,
        Box::new(Profile {
            target: Target::Dock,
            ..Default::default()
        }),
        Default::default(),
    );
    app.prepare_report(&dock_edit);
    assert!(app.report.pending.is_some());
    app.snap.named_slot = Some(Slot::named(2, "other private bank"));
    assert!(
        app.report_reply(&Delivery {
            completed: None,
            write: None,
            status: Some(rejection(DOCK)),
            reply: Reply::WriteFailed("private".into()),
        })
        .is_none()
    );
    app.hardware.paired_routes.clear();
    app.prepare_report(&dock_edit);
    assert!(app.report.pending.is_none());
    assert!(!report(&app, WIRED).contains("via ") && report(&app, WIRED).ends_with("--inventory"));
}

#[test]
fn reports_use_only_supported_diagnostics_across_the_catalog_and_receiver_pairs() {
    let mut app = App::workspace(&Context::default());
    for p in PRODUCTS.values() {
        let pid = p.pid;
        connect(&mut app, pid, 1);
        if p.bluetooth {
            app.hardware
                .arrivals
                .insert(pid, Unit::paired(pid, b"Private BT key"));
        }
        let text = report(&app, pid);
        assert!(text.contains(&format!("Model = {}", p.name)), "{pid:04X}");
        assert!(text.contains(&p.connection_id()), "{text}");
        assert!(text.contains("Active slot = unknown"));
        assert!(!text.contains("Private") && !text.contains("--via"));
        if p.variant == "Shared"
            || pid == DOCK
            || crate::catalog::room_lights::supported(pid)
            || pid == 0x301
        {
            assert!(text.ends_with("--inventory"), "{text}");
        }
        if text.contains("--read-controls") {
            assert!(!p.dedicated() && p.variant != "Shared");
            assert!(text.ends_with(&format!("--read-controls {pid:04X}")));
        }
    }
    for &(receiver, name) in crate::pairing::RECEIVERS {
        for &(pid, _) in crate::pairing::MICE.iter().chain(crate::pairing::KEYBOARDS) {
            if !crate::pairing::supports(receiver, pid) || (receiver == DOCK && pid == DONGLE) {
                continue;
            }
            let unit = connect(&mut app, receiver, 8);
            app.hardware.connected.push(pid);
            app.hardware.radios.insert(pid, receiver);
            app.hardware.select(pid);
            let text = report(&app, pid);
            assert!(
                text.contains(&format!("Radio {pid:04X} via {name}")),
                "{text}"
            );
            if PRODUCTS[&pid].mouse_receiver() && !PRODUCTS[&pid].dedicated() {
                assert!(
                    text.ends_with(&format!("--read-controls {pid:04X} --via {receiver:04X}")),
                    "{text}"
                );
            } else {
                assert!(text.ends_with("--inventory"), "{text}");
            }
            deliver(
                &mut app,
                Job::Inspect(pid),
                Reply::Controls(pid, Err("private".into())),
            );
            let next = Unit::new(receiver, b"second", 9);
            app.hardware.arrivals.insert(receiver, next);
            assert!(!report(&app, pid).contains("read controls"));
            app.hardware.arrivals.insert(receiver, unit);
            app.hardware.connected.push(receiver);
            let ambiguous = report(&app, pid);
            assert!(ambiguous.ends_with("--inventory") && !ambiguous.contains(" via "));
            assert!(!ambiguous.contains("read controls"));
        }
    }
}

fn rejection(pid: u16) -> crate::link::DeviceStatus {
    struct Rejected([u8; 90]);
    impl crate::link::Transport for Rejected {
        fn send(&mut self, command: &[u8; 90]) -> anyhow::Result<()> {
            assert_eq!(&command[6..8], &[0x0F, 0x84]);
            self.0 = *command;
            self.0[0] = 3;
            Ok(())
        }
        fn recv(&mut self) -> anyhow::Result<[u8; 90]> {
            Ok(self.0)
        }
    }
    crate::link::Link {
        pid,
        io: Box::new(Rejected([0; 90])),
    }
    .get(0x0F, 4, 3, &[0, 5])
    .unwrap_err()
    .downcast()
    .unwrap()
}

fn brightness(pid: u16) -> crate::catalog::Change {
    use crate::catalog::{Control, Value};
    let control = *PRODUCTS[&pid]
        .controls
        .iter()
        .find(|c| matches!(c, Control::Brightness { zone: 5, .. }))
        .unwrap();
    crate::catalog::Change {
        pid,
        control,
        previous: Value::Brightness(255),
        next: Value::Brightness(56),
    }
}

#[test]
fn assignment_diagnostics_report_the_checked_step_without_the_error_or_profile() {
    use crate::catalog::buttons::live::{Plan, Request, Step};
    let mut app = App::workspace(&Context::default());
    let pid = 0x99;
    connect(&mut app, pid, 1);
    let hidden = "PRIVATE\nActivation step = injected\nD:\\personal\\profile";
    let set = app.library.products.entry(pid).or_default();
    set.selected = hidden.into();
    set.entries.insert(hidden.into(), Default::default());
    let plan = Plan::manual(&PRODUCTS[&pid], set, hidden, None, Some(1), &[], true)
        .unwrap()
        .unwrap();
    for (status, expected) in [(rejection(pid), "3"), (rejection(0xab), "unknown")] {
        app.prepare_report(&Job::LiveButtons(Request {
            plan: plan.clone(),
            focus: None,
        }));
        let event = Delivery {
            completed: None,
            status: Some(status),
            write: None,
            reply: Reply::LiveButtons(Err(crate::worker::LiveButtonFailure {
                message: hidden.into(),
                step: Some(Step::Layers),
            })),
        };
        let completed = app.report_reply(&event).unwrap();
        app.record_report(completed);
        let text = report(&app, pid);
        assert!(
            text.contains(&format!(
                "Result = failed\nActivation step = button layers\nDevice status = {expected}"
            )),
            "{text}"
        );
        assert!(!text.contains("PRIVATE") && !text.contains("injected"));
    }
    connect(&mut app, pid, 2);
    assert!(!report(&app, pid).contains("Activation step"));
}
#[test]
fn blade_reports_distinguish_physical_controls_and_read_only_capabilities() {
    use crate::catalog::system::{Field, Optimizer, panel};
    use crate::catalog::{Control, Value};
    let mut app = App::workspace(&Context::default());
    let pid = 0x02b7;
    connect(&mut app, pid, 1);
    let rows = vec![
        (
            Control::Effect {
                tx: 31,
                zone: 4,
                mask: 1,
            },
            Err("private zone".into()),
        ),
        (Control::System(Field::Lid), Err("private lid".into())),
        (
            Control::Laptop(panel::Field::Resolution),
            Ok(Value::Laptop(panel::Setting::SingleResolution)),
        ),
        (
            Control::System(Field::Charge),
            Ok(Value::Optimizer(Optimizer {
                enabled: true,
                limit: 75,
                full: None,
                battery_warning: true,
            })),
        ),
    ];
    deliver(
        &mut app,
        Job::Inspect(pid),
        Reply::Controls(pid, Ok(rows.clone())),
    );
    let text = report(&app, pid);
    for line in [
        "First unavailable control = Chroma logo effect",
        "Also unavailable = Lid logo effect",
        "Native display = single mode",
        "Charge limit = read only, one-time override unavailable",
        "Controls read = 2/4",
    ] {
        assert!(text.lines().any(|s| s == line), "{text}");
    }
    assert!(!text.contains("private") && !text.contains("75%") && !text.contains("compatibility"));
    deliver(
        &mut app,
        Job::Inspect(pid),
        Reply::Controls(pid, Ok(rows[3..].to_vec())),
    );
    let text = report(&app, pid);
    assert!(text.contains("Result = partial read"));
    assert!(!text.contains("Native display"));
    let other = 0x025c;
    connect(&mut app, other, 2);
    deliver(
        &mut app,
        Job::Inspect(other),
        Reply::Controls(other, Ok(rows)),
    );
    let text = report(&app, other);
    assert!(!text.contains("Native display") && !text.contains("Charge limit"));
}

#[test]
fn a_matching_request_can_share_only_a_typed_device_status_and_control_name() {
    let mut app = App::workspace(&Context::default());
    let pid = 0x025c;
    let unit = connect(&mut app, pid, 1);
    let change = brightness(pid);
    let hidden = "PRIVATE\nC:\\Users\\Alice\\Secrets\nRAW 1F 00 00 05 52\nserial=AE445566\nAPI=token-secret\nprofile=Save\nmacro=DoNotShare\nbinding=Ctrl+4\nscreen=desktop.png\n0F/84 device status 9";
    let model = PRODUCTS[&pid].model;
    app.library.products.entry(model).or_default().selected = hidden.into();
    app.library.macros.push(Sequence {
        name: hidden.into(),
        ..Default::default()
    });
    app.desk.message = Some(hidden.into());
    app.hardware.message = hidden.into();
    app.notice = hidden.into();
    app.msg = hidden.into();
    app.p.name = hidden.into();
    app.p.macro_names.insert(1, hidden.into());
    app.snap.names.insert(5, hidden.into());
    app.snap.bindings.insert(1, [1, 2, 3, 4, 5, 6, 7]);
    app.snap.unavailable.push(crate::device::Unavailable::Zone(
        "PrivateZone",
        hidden.into(),
    ));
    let mut key = Slot::named(3, hidden);
    key.identity = Some([0x11; 16]);
    app.switching.observe(pid, 3, Some(key.clone()));
    app.hardware.plates.insert(pid, 12);
    let (tx, rx) = std::sync::mpsc::channel();
    app.worker.rx = rx;
    // Reserve independent IDs with inert jobs. Only synthetic deliveries
    // below can reach the UI, and no device job enters the worker queue.
    let expected = app.worker.submit(Job::StopPairing).unwrap();
    let other = app.worker.submit(Job::StopPairing).unwrap();
    app.pending = Some(expected);
    app.prepare_report(&Job::Change(change));
    let reply = |completed, status| Delivery {
        completed,
        write: None,
        status,
        reply: Reply::Controls(pid, Err(hidden.into())),
    };
    for id in [None, Some(other)] {
        tx.send(reply(id, Some(rejection(pid)))).unwrap();
        app.replies();
        assert!(!report(&app, pid).contains("Operation = change control"));
        assert_eq!(app.pending, Some(expected));
    }
    tx.send(reply(Some(expected), Some(rejection(pid))))
        .unwrap();
    app.replies();
    assert!(app.pending.is_none());
    let expected_text = format!(
        "{}\nOS = {}\nInventory = completed\nModel = BlackWidow V3 Pro\nCatalog model ID = 025A\nConnection = USB 1532:025C\nRoute = catalog / Receiver\nEndpoint identified = yes\nActive slot = 3\nOperation = change control\nControl = Backlight brightness\nResult = failed\nDevice status = 3\nDiagnostic = UnSynapsed --read-controls 025C",
        build_label(option_env!("UNSYNAPSED_BUILD_SHA")),
        std::env::consts::OS
    );
    let text = report(&app, pid);
    assert_eq!(text, expected_text);
    assert!(!text.contains(&unit.folder()));

    app.prepare_report(&Job::Change(change));
    let completed = app
        .report_reply(&reply(Some(expected), Some(rejection(WIRED))))
        .unwrap();
    app.record_report(completed);
    assert_eq!(
        report(&app, pid),
        expected_text.replace("Device status = 3", "Device status = unknown")
    );

    // Same number and name on a replaced bank do not identify the same slot.
    key.identity = Some([0x22; 16]);
    app.switching.observe(pid, 3, Some(key));
    assert!(!report(&app, pid).contains("change control"));
    app.prepare_report(&Job::Change(change));
    app.hardware.plates.insert(pid, 6);
    assert!(app.report_reply(&reply(Some(expected), None)).is_none());
    app.prepare_report(&Job::Change(change));
    app.library.products.get_mut(&model).unwrap().selected = "replacement".into();
    assert!(app.report_reply(&reply(Some(expected), None)).is_none());
    app.prepare_report(&Job::Change(change));
    app.switching
        .observe(pid, 4, Some(Slot::named(4, "Replacement bank")));
    assert!(app.report_reply(&reply(Some(expected), None)).is_none());
    app.prepare_report(&Job::Change(change));
    app.devices.current = Some((Unit::new(pid, b"other", 1), 2));
    assert!(app.report_reply(&reply(Some(expected), None)).is_none());
}

#[test]
fn dedicated_switch_must_reach_the_verified_slot_and_private_fields_never_leave_the_snapshot() {
    use crate::worker::profiles::{Active, Switch, Switched};
    let mut app = App::workspace(&Context::default());
    connect(&mut app, WIRED, 1);
    app.online = true;
    app.pid = WIRED;
    app.snap.slot = 1;
    let target = Slot::named(3, "private-firmware-label");
    let job = Job::Switch(Switch {
        overlay: None,
        pid: WIRED,
        target: target.clone(),
        from: app.snap.active_key(),
        mouse: true,
        temporary: false,
        resume_only: false,
        rule: None,
    });
    let mut after = Snapshot {
        slot: 3,
        named_slot: Some(target.clone()),
        ..Default::default()
    };
    after.unavailable.push(crate::device::Unavailable::Zone(
        "private-zone",
        "private-reply".into(),
    ));
    after.names.insert(1, "private-macro".into());
    after.bindings.insert(1, [0x52; 7]);
    let event = Delivery {
        completed: None,
        write: None,
        status: None,
        reply: Reply::Switched(Ok(Switched {
            overlay: None,
            selected: target.clone(),
            previous: app.snap.active_key().unwrap(),
            active: Active::Mouse(Box::new(after.clone())),
            warning: Some("private-warning".into()),
        })),
    };
    app.prepare_report(&job);
    let finished = app.report_reply(&event).unwrap();
    app.record_report(finished);
    assert!(
        !report(&app, WIRED).contains("switch profile"),
        "the visible slot is still 1"
    );
    app.prepare_report(&job);
    let finished = app.report_reply(&event).unwrap();
    app.snap = after.clone();
    app.record_report(finished);
    let text = report(&app, WIRED);
    assert!(
        text.contains(
            "Active slot = 3\nOperation = switch profile\nResult = slot confirmed, warning"
        )
    );
    assert!(!text.contains("private"));
    deliver(
        &mut app,
        Job::ReadKeys(WIRED, Default::default()),
        Reply::Updated(
            Box::new(after),
            "private-status".into(),
            None,
            crate::worker::KeyRead::Unchanged,
        ),
    );
    let partial = report(&app, WIRED);
    assert!(
        partial.contains("Result = partial read") && partial.contains("Unavailable settings = 1")
    );
    assert!(!partial.contains("private") && !partial.contains("82, 82"));
    app.snap.slot = 4;
    assert!(!report(&app, WIRED).contains("read assignments"));
    app.prepare_report(&job);
    assert!(app.report.pending.is_none(), "stale source slot");
}

fn context() -> Context {
    Language::English.activate();
    let ctx = Context::default();
    configure(&ctx);
    ctx.global_style_mut(|style| style.animation_time = 0.);
    ctx
}

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>, scale: f32) -> FullOutput {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(405., 468.))),
        events,
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .native_pixels_per_point = Some(scale);
    offscreen_frame(ctx, input, |ui| {
        app.device_report_button(ui, app.hardware.selected);
        app.report.show(ui.ctx());
    })
}

fn label(frame: &FullOutput, expected: &str) -> Rect {
    let positions = frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == expected => {
                Some(Rect::from_min_size(t.pos, t.galley.size()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(positions.len(), 1, "{expected}");
    positions[0]
}

fn click(
    app: &mut App,
    position: Pos2,
    draw: impl Fn(&mut App, Vec<Event>) -> FullOutput,
) -> FullOutput {
    let event = |pressed| Event::PointerButton {
        pos: position,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    for e in [Event::PointerMoved(position), event(true)] {
        assert!(draw(app, vec![e]).platform_output.commands.is_empty());
    }
    draw(app, vec![event(false)])
}

#[test]
fn preview_is_frozen_and_only_explicit_copy_emits_the_displayed_text_in_every_language() {
    let ctx = context();
    let mut app = App::workspace(&ctx);
    let mut counter = Worker::start(app.wake.clone());
    let pid = 0x025c;
    let library = app.library.clone();
    // The independent worker is only a request counter. Neither worker
    // receives device operations. No clipboard or browser API runs here.
    let witness = |app: &mut App, counter: &mut Worker| {
        assert_eq!(
            app.worker.submit(Job::StopPairing).unwrap(),
            counter.submit(Job::StopPairing).unwrap()
        );
    };
    witness(&mut app, &mut counter);
    for (index, &language) in Language::ALL.iter().enumerate() {
        language.activate();
        configure_fonts(&ctx);
        let scale = [1., 1.25, 1.5, 2.][index % 4];
        let draw = |app: &mut App, events| frame(&ctx, app, events, scale);
        connect(&mut app, pid, 1);
        deliver(
            &mut app,
            Job::Inspect(pid),
            Reply::Controls(pid, Err("session-secret".into())),
        );
        let expected = report(&app, pid);
        let button = draw(&mut app, vec![]);
        let start = label(&button, tr("Copy device report"));
        if language != Language::English {
            for key in [
                "Copy device report",
                "Device report",
                "Only the English report below is copied. UnSynapsed won’t read the device again or upload anything.",
                "To run the diagnostic separately, exit UnSynapsed from the tray first.",
            ] {
                assert_ne!(tr(key), key, "{language:?}");
            }
        }
        if language == Language::Japanese {
            assert_eq!(tr("Copy device report"), "デバイスレポートをコピー");
        }
        let opening = click(&mut app, start.center(), draw);
        assert!(opening.platform_output.commands.is_empty());
        let preview = app.report.preview.as_mut().expect("open preview");
        preview.summary = Some("private save information".into());
        assert_eq!(preview.text, expected);
        // Concurrent inventory replacement cannot change a preview.
        connect(&mut app, WIRED, 2);
        draw(&mut app, vec![]);
        let shown = draw(&mut app, vec![]);
        assert!(shown.platform_output.commands.is_empty());
        let copy = label(&shown, tr("Copy report"));
        let close = label(&shown, tr("Close"));
        let title = label(&shown, &crate::i18n::uppercase(tr("Device report")));
        let text = label(&shown, &expected);
        let screen = ctx.content_rect().expand(1.);
        assert!(
            screen.contains_rect(title)
                && screen.contains_rect(copy)
                && screen.contains_rect(close),
            "{language:?} {scale}"
        );
        assert!(
            !copy.intersects(close) && text.right() < screen.right(),
            "{language:?}"
        );
        let copied = click(&mut app, copy.center(), draw);
        assert!(
            matches!(copied.platform_output.commands.as_slice(), [OutputCommand::CopyText(value)] if value == &expected)
        );
        let done = draw(&mut app, vec![]);
        label(&done, tr("Copied"));
        let close = label(&done, tr("Close"));
        let closed = click(&mut app, close.center(), draw);
        assert!(closed.platform_output.commands.is_empty() && !app.report.showing());
    }
    Language::English.activate();
    witness(&mut app, &mut counter);
    assert!(app.pending.is_none() && app.scan.is_none());
    assert!(!app.api_config().enabled && !app.devices.game_lighting);
    assert_eq!(app.library, library);
}

#[test]
fn inventory_access_failure_can_be_previewed_and_dismissed_without_copying() {
    let ctx = context();
    let mut app = App::workspace(&ctx);
    app.page = Screen::Devices;
    app.hardware
        .refresh(Err("Access denied /Users/test-private".into()), false);
    let draw = |app: &mut App, events| {
        offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 700.))),
                events,
                ..Default::default()
            },
            |ui| {
                app.hardware_page(ui);
                app.report.show(ui.ctx());
            },
        )
    };
    let shown = draw(&mut app, vec![]);
    let empty = "No devices detected. Browse offline or reconnect a device.";
    assert!(
        !shown
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == empty))
    );
    let pos = label(&shown, "Copy device report").center();
    assert!(
        click(&mut app, pos, draw)
            .platform_output
            .commands
            .is_empty()
    );
    let text = &app
        .report
        .preview
        .as_ref()
        .expect("available without a device")
        .text;
    assert!(text.contains("Inventory = failed") && !text.contains("private"));
    draw(&mut app, vec![]);
    let closed = draw(
        &mut app,
        vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );
    assert!(closed.platform_output.commands.is_empty() && !app.report.showing());
    assert!(app.scan.is_none() && app.pending.is_none());
    app.hardware.refresh(Ok(Inventory::default()), false);
    label(&draw(&mut app, vec![]), empty);
}

#[test]
fn a_disabled_lighting_card_keeps_one_visible_report_action_after_read_or_change_failure() {
    let ctx = context();
    let mut app = App::workspace(&ctx);
    let pid = 0x025c;
    let change = brightness(pid);
    app.open_product(pid);
    app.open_section(
        PRODUCTS[&pid]
            .tabs()
            .iter()
            .position(|tab| *tab == "Lighting")
            .unwrap(),
    );
    connect(&mut app, pid, 1);
    let draw = |app: &mut App, events| {
        offscreen_frame(
            &ctx,
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1190., 580.))),
                events,
                ..Default::default()
            },
            |ui| {
                scroll_page(ui, app.page, |ui| app.product_page(ui));
                app.report.show(ui.ctx());
            },
        )
    };
    let rows = vec![(change.control, Err("Private access path".to_owned()))];
    app.hardware.received(pid, Ok(rows.clone()));
    deliver(&mut app, Job::Inspect(pid), Reply::Controls(pid, Ok(rows)));
    let failed_read = draw(&mut app, vec![]);
    let card = label(&failed_read, "Copy device report");
    let retry = label(&failed_read, "Read controls");
    assert!(retry.right() < card.left() && (retry.center().y - card.center().y).abs() < 3.);
    assert!(ctx.content_rect().contains_rect(card));
    assert!(card.bottom() < label(&failed_read, "SWITCH OFF LIGHTING").top());
    assert!(report(&app, pid).contains("First unavailable control = Backlight brightness"));
    assert!(report(&app, pid).contains("Controls read = 0/1"));

    // A rejected change may clear all the previous readings. It still
    // belongs on the affected card, even when all its editors are disabled.
    app.hardware.received(pid, Err("Private status".into()));
    deliver(
        &mut app,
        Job::Change(change),
        Reply::Controls(pid, Err("Private".into())),
    );
    let failed_change = draw(&mut app, vec![]);
    let card = label(&failed_change, "Copy device report");
    assert!(ctx.content_rect().contains_rect(card));
    assert!(
        click(&mut app, card.center(), draw)
            .platform_output
            .commands
            .is_empty()
    );
    assert!(app.pending.is_none() && app.scan.is_none());
    let copied = &app
        .report
        .preview
        .as_ref()
        .expect("enabled report action")
        .text;
    assert!(copied.contains("Operation = change control"));
    assert!(!copied.contains("Private"));
}

#[test]
fn a_temporary_inventory_failure_or_bank_change_invalidates_results_even_after_recovery() {
    let mut app = App::workspace(&Context::default());
    let pid = 0x025c;
    let change = brightness(pid);
    let slot = Slot::named(2, "private bank");
    connect(&mut app, pid, 7);
    app.switching.observe(pid, 2, Some(slot.clone()));
    deliver(
        &mut app,
        Job::Change(change),
        Reply::Controls(pid, Err("private".into())),
    );
    assert_eq!(app.failed_report_control(pid), Some(change.control));
    app.preview_device_report(Some(Device::Catalog(pid)));
    let (tx, rx) = std::sync::mpsc::channel();
    app.worker.rx = rx;
    tx.send(Delivery {
        completed: None,
        write: None,
        status: None,
        reply: Reply::Products(Err("private failed scan".into()), false),
    })
    .unwrap();
    app.replies();
    assert!(app.report.last.is_none());
    connect(&mut app, pid, 7);
    assert!(app.failed_report_control(pid).is_none());
    assert!(!report(&app, pid).contains("change control"));
    let original = &app.report.preview.as_ref().unwrap().text;
    assert!(original.contains("change control") && !original.contains("private"));

    app.prepare_report(&Job::Change(change));
    let mut replacement = slot.clone();
    replacement.identity = Some([0xAA; 16]);
    for key in [replacement, slot] {
        tx.send(Delivery {
            completed: None,
            write: None,
            status: None,
            reply: Reply::CatalogSlot(pid, 2, Some(key)),
        })
        .unwrap();
    }
    app.replies();
    assert!(app.report.pending.is_none());
    assert!(
        app.report_reply(&Delivery {
            completed: None,
            write: None,
            status: Some(rejection(pid)),
            reply: Reply::Controls(pid, Err("late private reply".into())),
        })
        .is_none()
    );
    assert!(!report(&app, pid).contains("change control"));
    assert!(app.scan.is_none() && app.pending.is_none());
}

#[test]
fn a_numbered_device_keeps_its_own_report_without_an_ambiguous_read_command() {
    let mut app = App::workspace(&Context::default());
    let pid = 0x025c;
    let first = connect(&mut app, pid, 1);
    let second = Unit::new(pid, b"second private port", 2);
    app.hardware.units = vec![second];
    assert!(report(&app, pid).ends_with("--inventory"));
    app.hardware.units.clear();
    app.devices.current = Some((first, 1));
    deliver(
        &mut app,
        Job::Inspect(pid),
        Reply::Controls(pid, Err("private".into())),
    );
    let first_report = report(&app, pid);
    assert!(first_report.contains("read controls") && first_report.ends_with("--inventory"));
    app.devices.current = Some((second, 2));
    let sibling = report(&app, pid);
    assert!(
        sibling.ends_with("--inventory") && sibling.contains("Endpoint identified = unresolved")
    );
    assert!(!sibling.contains("read controls"));
    app.devices.current = Some((first, 1));
    app.hardware
        .arrivals
        .insert(pid, Unit::new(pid, b"synthetic-private-port", 3));
    assert!(!report(&app, pid).contains("read controls"));
}

#[test]
fn dedicated_help_opens_the_right_preview_even_after_a_long_private_error() {
    for page in [Screen::Performance, Screen::DockLighting] {
        let ctx = context();
        let mut app = App::workspace(&ctx);
        connect(&mut app, DOCK, 4);
        app.online = true;
        app.pid = DOCK;
        app.snap.slot = 2;
        app.hardware.paired_routes.insert(DOCK);
        app.page = page;
        app.msg = "private device report error\n".repeat(80);
        let draw = |app: &mut App, events| {
            offscreen_frame(
                &ctx,
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1120., 490.))),
                    events,
                    ..Default::default()
                },
                |root| {
                    let mut header = child(root, root.max_rect().with_max_y(126.), "header");
                    app.header(&mut header);
                    app.info_dialog(root.ctx());
                    app.report.show(root.ctx());
                },
            )
        };
        let navigate = |app: &mut App, pos| {
            assert!(click(app, pos, draw).platform_output.commands.is_empty());
        };
        draw(&mut app, vec![]);
        navigate(&mut app, pos2(1120. - 21., 101.));
        assert!(app.desk.message.as_ref().unwrap().contains("private"));
        draw(&mut app, vec![]);
        let shown = draw(&mut app, vec![]);
        let button = label(&shown, "Copy device report");
        assert!(ctx.content_rect().contains_rect(button));
        navigate(&mut app, button.center());
        let copy = &app.report.preview.as_ref().unwrap().text;
        assert!(!copy.contains("private"));
        if page == Screen::Performance {
            assert!(copy.contains("Model = Naga V3 Pro") && copy.contains("Active slot = 2"));
        } else {
            assert!(copy.contains("Model = Mouse Dock V2 Pro") && !copy.contains("Naga"));
        }
        draw(&mut app, vec![]);
        let preview = draw(&mut app, vec![]);
        navigate(&mut app, label(&preview, "Close").center());
        assert!(!app.report.showing());
        let back = draw(&mut app, vec![]);
        label(&back, "Copy device report");
        assert!(app.scan.is_none() && app.pending.is_none());
    }
}

#[test]
fn failed_receiver_eq_includes_only_the_operation_and_verified_recovery() {
    use crate::catalog::{
        Change, Control, Value, WriteEvidence,
        bands::order::{Edit, Step},
    };
    let pid = 0x057a;
    let mut app = App::workspace(&Context::default());
    connect(&mut app, pid, 9);
    let change = Change {
        pid,
        control: Control::PlaybackEq,
        previous: Value::StoreEq(Edit::Activate(1)),
        next: Value::StoreEq(Edit::Curve([-3; 10])),
    };
    for (step, label) in [
        (Step::Commit, "finish update"),
        (Step::Verify, "verify presets"),
        (Step::VerifyCurve, "verify preset bands"),
        (Step::VerifyFootsteps, "verify footstep bands"),
    ] {
        app.prepare_report(&Job::Change(change));
        let event = Delivery {
            completed: None,
            status: None,
            write: Some(WriteEvidence::Equalizer {
                step,
                recovered: true,
            }),
            reply: Reply::RefreshedAfterError(
                pid,
                vec![(Control::PlaybackEq, Ok(change.previous))],
                "private EQ step = misleading".into(),
            ),
        };
        let completed = app.report_reply(&event).unwrap();
        app.record_report(completed);
        let text = report(&app, pid);
        assert!(
            text.contains("Operation = Edit EQ bands\nControl = Audio Equalizer"),
            "{text}"
        );
        assert!(text.contains(&format!("EQ step = {label}\nPrevious EQ table = verified")));
        assert!(!text.contains("private") && !text.contains("misleading") && !text.contains("-3"));
        assert_eq!(
            app.failed_edit_label(pid, change.control),
            "Unconfirmed Audio Equalizer edit. Previous EQ table verified."
        );
    }
}

#[test]
fn a_partial_headset_recovery_distinguishes_the_change_from_the_failed_read() {
    use crate::catalog::{Change, Control, Value};
    let pid = 0x0567;
    let mut app = App::workspace(&Context::default());
    connect(&mut app, pid, 9);
    let change = Change {
        pid,
        control: Control::HapticGain,
        previous: Value::Monitor(0),
        next: Value::Monitor(67),
    };
    deliver(
        &mut app,
        Job::Change(change),
        Reply::RefreshedAfterError(
            pid,
            vec![
                (Control::HapticGain, Ok(Value::Monitor(0))),
                (Control::Haptics, Err("private device status 5".into())),
            ],
            "private request".into(),
        ),
    );
    let text = report(&app, pid);
    assert!(text.contains("Control = Audio-to-Haptics Intensity"));
    assert!(text.contains(&format!(
        "First unavailable control = {}",
        Control::Haptics.label()
    )));
    assert!(text.contains(
        "Result = unconfirmed, controls reread\nDevice status = unknown\nControls read = 1/2"
    ));
    assert!(!text.contains("private") && !text.contains("Monitor") && !text.contains("= 67"));
    assert_eq!(app.failed_report_control(pid), Some(change.control));
}

#[test]
fn clipboard_distinguishes_write_progress_without_exposing_requested_or_actual_values() {
    use crate::catalog::WriteEvidence;
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, script) = App::scripted(&ctx);
    app.test_desktop(&dir);
    let pid = 0x0228;
    connect(&mut app, pid, 91);
    let change = brightness(pid);
    app.open_product(pid);
    app.catalog_slot(pid, 1, Some(Slot::named(1, "private slot")));
    app.hardware.started(pid);
    app.hardware
        .received(pid, Ok(vec![(change.control, Ok(change.previous))]));

    for (rows, progress, result, write) in [
        (
            Ok(vec![(change.control, Ok(change.previous))]),
            None,
            "device reported a different value",
            "mismatched readback",
        ),
        (
            Ok(vec![(change.control, Ok(change.next))]),
            None,
            "completed",
            "matched readback",
        ),
        (Ok(vec![]), None, "unconfirmed", "sent, value unconfirmed"),
        (
            Err("private-path".into()),
            Some(WriteEvidence::NotSent),
            "failed",
            "not sent",
        ),
        (Err("private-port".into()), None, "failed", "unknown"),
        (
            Err("private-serial".into()),
            Some(WriteEvidence::Sent),
            "failed",
            "sent, value unconfirmed",
        ),
    ] {
        app.send(Job::Change(change));
        let Some((id, Job::Change(_), _)) = script.next_request() else {
            panic!("missing edit")
        };
        script.deliver_with(Some(id), Reply::Controls(pid, rows), progress);
        app.replies();
        app.preview_device_report(Some(Device::Catalog(pid)));
        let preview = app.report.preview.take().unwrap();
        let text = &preview.text;
        assert!(
            text.contains(&format!("Result = {result}\nWrite = {write}\n")),
            "{text}"
        );
        assert!(!text.contains("private") && !text.contains('%'));
        let summary = preview.summary.unwrap();
        if write == "mismatched readback" {
            assert!(
                summary.contains("22%") && summary.contains("100%"),
                "{summary}"
            );
        }
        assert!(app.pending.is_none() && script.next_request().is_none());
    }
}

#[test]
fn only_full_public_revisions_can_augment_a_build_number() {
    let plain = format!("UnSynapsed {}", crate::update::CURRENT);
    assert_eq!(build_label(None), plain);
    for invalid in [
        "",
        "abc",
        "private-user/feature",
        "abcdefabcdefabcdefabcdefabcdefabcdefabc!",
    ] {
        assert_eq!(build_label(Some(invalid)), plain);
    }
    let revision = "ab0123456789abcdef0123456789abcdef012345";
    assert_eq!(
        build_label(Some(revision)),
        format!("{plain} (ab0123456789)")
    );
}

#[test]
fn an_inspection_adopts_its_observed_slot_and_replaces_a_previous_comparison() {
    use crate::catalog::{Control, Value};
    use crate::ui::reconnect::workflows::editor;
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        let ctx = context();
        let pid = 0x0228;
        let unit = Unit::new(pid, b"private-keyboard", 19);
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.open_product(pid);
        let c = brightness(pid);
        for slot in [2, 3, 3] {
            app.hardware.queue_read(pid);
            app.poll_controls(&ctx);
            let Some((id, Job::Inspect(_), Some(actual))) = script.next_request() else {
                panic!("inspection")
            };
            assert_eq!(actual, unit);
            script.deliver(
                None,
                Reply::CatalogSlot(pid, slot, Some(Slot::named(slot, "private bank"))),
            );
            let panel = vec![
                (c.control, Err("private error".into())),
                (Control::Chroma(31), Err("private light error".into())),
                (Control::Sleep(31), Err("private unrelated control".into())),
                (
                    Control::Zone { tx: 31, zone: 5 },
                    Ok(Value::Brightness(255)),
                ),
            ];
            script.deliver(Some(id), Reply::Controls(pid, Ok(panel)));
            app.replies();
            let text = report(&app, pid);
            assert!(text.contains(&format!("Active slot = {slot}")), "{text}");
            assert!(
                text.contains("Operation = read controls") && text.contains("Controls read = 1/4"),
                "{text}"
            );
            assert!(text.contains("First unavailable control = Backlight brightness"));
            assert!(
                text.contains(&format!(
                    "Also unavailable = {}",
                    Control::Chroma(31).label()
                )),
                "{text}"
            );
            assert!(!text.contains(Control::Sleep(31).label()));
            assert!(!text.contains("private"));
        }
        app.send(Job::Change(c));
        let Some((id, Job::Change(_), _)) = script.next_request() else {
            panic!("change")
        };
        script.deliver(
            Some(id),
            Reply::Controls(pid, Ok(vec![(c.control, Ok(c.previous))])),
        );
        app.replies();
        assert!(app.last_save_summary(pid, None).unwrap().contains("100%"));
        // A read from the regular panel is equivalent to one on the notice.
        app.send(Job::Inspect(pid));
        let Some((id, Job::Inspect(_), _)) = script.next_request() else {
            panic!("reread")
        };
        script.deliver(
            Some(id),
            Reply::Controls(pid, Ok(vec![(c.control, Ok(c.next))])),
        );
        app.replies();
        app.preview_device_report(Some(Device::Catalog(pid)));
        let preview = app.report.preview.as_ref().unwrap();
        assert!(preview.text.contains("Operation = read controls"));
        assert!(preview.summary.is_none());
        assert!(script.next_request().is_none());
    });
}

#[test]
fn a_late_write_cannot_become_valid_again_after_the_same_identifiers_return() {
    use crate::ui::reconnect::workflows::editor;
    let dir = tempfile::tempdir().unwrap();
    unsynapsed_engine::simulation::with_library_root(dir.path(), || {
        for lost_inventory in [true, false] {
            let ctx = context();
            let pid = 0x0228;
            let unit = Unit::new(pid, b"private-keyboard", 5);
            let (mut app, script) = editor(&ctx, &dir, unit);
            app.open_product(pid);
            let c = brightness(pid);
            let key = |identity| Slot {
                id: 2,
                identity: Some([identity; 16]),
                label: "Private bank".into(),
            };
            app.catalog_slot(pid, 2, Some(key(2)));
            app.hardware.started(pid);
            app.hardware
                .received(pid, Ok(vec![(c.control, Ok(c.previous))]));
            app.send(Job::Change(c));
            let Some((id, Job::Change(_), _)) = script.next_request() else {
                panic!("change")
            };
            if lost_inventory {
                script.deliver(
                    None,
                    Reply::Products(Err("temporary scan failure".into()), false),
                );
                script.deliver(
                    None,
                    Reply::Products(
                        Ok(Inventory {
                            usb: vec![pid],
                            arrivals: [(pid, unit)].into(),
                            ..Default::default()
                        }),
                        false,
                    ),
                );
            } else {
                for identity in [42, 2] {
                    script.deliver(None, Reply::CatalogSlot(pid, 2, Some(key(identity))));
                }
            }
            script.deliver(
                Some(id),
                Reply::Controls(pid, Ok(vec![(c.control, Ok(c.next))])),
            );
            app.replies();
            assert!(app.last_save_summary(pid, None).is_none());
            assert!(app.saved_settings(unit).is_none());
            assert!(
                !app.hardware
                    .readings
                    .iter()
                    .any(|(_, v, _)| *v == Ok(c.next))
            );
            assert!(!report(&app, pid).contains("matched readback"));
            assert!(app.pending.is_none() && script.next_request().is_none());
        }
    });
}

#[test]
fn first_polling_save_scopes_the_receipt_and_replay_to_the_same_confirmed_bank() {
    use crate::catalog::{
        Value,
        polling::{Rule, Status},
    };
    use crate::ui::reconnect::workflows::editor;
    #[derive(Clone, Copy, Debug)]
    enum DeliveryCase {
        First,
        Missing,
        Conflicting,
        UnexpectedRate,
        OtherBank,
        Replaced,
    }
    use DeliveryCase::*;
    for case in [
        First,
        Missing,
        Conflicting,
        UnexpectedRate,
        OtherBank,
        Replaced,
    ] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = context();
            let pid = 0x02b4;
            let unit = Unit::new(pid, b"private-keyboard", 11);
            let (mut app, script) = editor(&ctx, &dir, unit);
            app.open_product(pid);
            let bank = |identity| Slot {
                id: 2,
                identity: Some([identity; 16]),
                label: "private bank".into(),
            };
            app.catalog_slot(pid, 2, Some(bank(1)));
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .copied()
                .find(|c| c.switchable_polling(pid))
                .unwrap();
            app.hardware.started(pid);
            app.hardware
                .received(pid, Ok(vec![(control, Ok(Value::Polling(1000)))]));
            let rule = Rule {
                pid,
                desktop: 1000,
                fullscreen: 4000,
            };
            app.review_rate(rule);
            app.resolve_confirmation(true);
            let Some((id, Job::Polling(sent, key), arrival)) = script.next_request() else {
                panic!("polling request")
            };
            assert_eq!((sent, key, arrival), (rule, Some(bank(1)), Some(unit)));
            let status = Status {
                rule,
                slot: 2,
                rate: Some(1000),
                live_selector: true,
            };
            let mut rows = vec![status];
            match case {
                First => (),
                Missing => rows.clear(),
                Conflicting => rows.push(Status {
                    rule: Rule {
                        fullscreen: 2000,
                        ..rule
                    },
                    ..status
                }),
                UnexpectedRate => rows[0].rate = Some(250),
                OtherBank => script.deliver(None, Reply::CatalogSlot(pid, 2, Some(bank(2)))),
                Replaced => {
                    let next = Unit::new(pid, b"private-keyboard", 12);
                    script.deliver(
                        None,
                        Reply::Products(
                            Ok(Inventory {
                                usb: vec![pid],
                                arrivals: [(pid, next)].into(),
                                ..Default::default()
                            }),
                            false,
                        ),
                    );
                    script.deliver(None, Reply::CatalogSlot(pid, 2, Some(bank(1))));
                }
            }
            script.deliver(Some(id), Reply::Polling(pid, rows, String::new()));
            app.replies();
            let accepted = matches!(case, First);
            let text = report(&app, pid);
            assert_eq!(app.active_rate(pid), accepted.then_some(status), "{case:?}");
            assert_eq!(
                app.saved_settings(unit).and_then(|s| s.polling),
                accepted.then_some(rule),
                "{case:?}"
            );
            assert_eq!(
                text.contains("Write = app-controlled"),
                accepted,
                "{case:?} {text}"
            );
            assert!(!text.contains("private") && !text.contains("4000"));
            if matches!(case, OtherBank | Replaced) {
                assert!(app.last_save_summary(pid, None).is_none());
            } else if !accepted {
                assert!(text.contains("Result = unconfirmed"), "{case:?} {text}");
            }
            assert!(script.next_request().is_none());
        })
    }
}

#[test]
fn turn_transitions_have_a_verified_slot_and_ordinary_buttons_stay_live() {
    use crate::catalog::buttons;
    for (pid, master) in [
        (0xeb, 0xeb),
        (0xea, DOCK),
        (0xb005, 0xb005),
        (0xb007, 0xb007),
    ] {
        let dir = tempfile::tempdir().unwrap();
        unsynapsed_engine::simulation::with_library_root(dir.path(), || {
            let ctx = context();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let unit = Unit::new(master, b"private receiver", 15);
            let mut inventory = Inventory {
                usb: vec![master],
                arrivals: [(master, unit)].into(),
                ..Default::default()
            };
            if master != pid {
                inventory.radios.insert(pid, master);
            }
            script.deliver(None, Reply::Products(Ok(inventory), false));
            app.replies();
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
            let plain = Binding::from_report(&[2, 2, 0, 30, 0, 0, 0]).unwrap();
            let turn = Binding {
                mods: 1,
                ..Binding::new(ActionKind::Perfect180)
            };
            let next = Binding::from_report(&[2, 2, 0, 31, 0, 0, 0]).unwrap();
            for (from, to, stored) in [
                (&plain, &turn, true),
                (&turn, &plain, true),
                (&plain, &next, false),
            ] {
                let profiles = app
                    .library
                    .products
                    .entry(PRODUCTS[&pid].model)
                    .or_default();
                profiles.entries.get_mut(&profiles.selected).unwrap()[0].insert(
                    "Button4".into(),
                    crate::product::Assignment {
                        binding: to.clone(),
                        name: None,
                    },
                );
                let edit = buttons::Edit {
                    old: from.encode().unwrap(),
                    binding: to.clone(),
                    sequence: None,
                    upload: None,
                    profile: "Default".into(),
                    overlay: None,
                };
                app.send(Job::Button(target, Some(edit), None));
                let Some((id, Job::Button(..), Some(arrival))) = script.next_request() else {
                    panic!("button save")
                };
                assert_eq!(unit, arrival);
                script.deliver(
                    Some(id),
                    Reply::Button(target, Ok(to.encode().unwrap()), true, None),
                );
                app.replies();
                let receipt = app.last_save_summary(pid, None).unwrap();
                let text = report(&app, pid);
                assert!(
                    receipt.contains("Saved on this computer"),
                    "{pid:04X} {receipt}"
                );
                assert_eq!(
                    stored,
                    receipt.contains("Verified in onboard slot 1."),
                    "{pid:04X} {receipt}"
                );
                assert_eq!(
                    stored,
                    text.contains("matched onboard slot"),
                    "{pid:04X} {text}"
                );
                assert_eq!(!stored, text.contains("matched readback"));
                assert_eq!(!stored, app.hardware.message.contains("Live"));
                assert!(
                    !text.contains("Perfect")
                        && !text.contains("Button4")
                        && !text.contains("private")
                );
            }
            assert!(script.next_request().is_none());
        })
    }
}

#[test]
fn diagnostics_name_only_the_advertised_lighting_routes_without_including_values() {
    use crate::catalog::{Change, Control, Value};
    let mut app = App::workspace(&Context::default());
    let pid = 0xa7;
    connect(&mut app, pid, 4);
    for (tx, zone, supported) in [
        (31, 4, true),
        (31, 5, true),
        (31, 11, false),
        (63, 5, false),
        (31, 255, false),
    ] {
        for control in [
            Control::Zone { tx, zone },
            Control::Effect {
                tx,
                zone,
                mask: 0x10f,
            },
        ] {
            let (previous, next) = if matches!(control, Control::Zone { .. }) {
                (Value::Brightness(128), Value::Brightness(56))
            } else {
                (Value::Effect(1, [7, 41, 99]), Value::Effect(3, [0; 3]))
            };
            deliver(
                &mut app,
                Job::Change(Change {
                    pid,
                    control,
                    previous,
                    next,
                }),
                Reply::Controls(pid, Err("PRIVATE reply".into())),
            );
            let text = report(&app, pid);
            assert_eq!(
                text.contains(&format!("Control = {}", control.label())),
                supported,
                "{text}"
            );
            assert!(
                !text.contains("PRIVATE") && !text.contains("7, 41, 99") && !text.contains('%')
            );
            #[cfg(windows)]
            {
                app.prepare_report(&Job::InputSupport(pid));
                assert_eq!(report(&app, pid), text);
            }
        }
    }
}

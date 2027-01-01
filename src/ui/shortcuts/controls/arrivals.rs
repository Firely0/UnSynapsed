//! Synthetic event times and inventory changes. Never start a listener.
use super::*;

fn observe(app: &mut App, now: Instant) {
    let devices = Devices::capture(app);
    app.shortcuts.arrivals.observe(devices, now);
}

#[test]
fn keyboard_and_stand_presses_from_before_a_replug_stop_before_window_lookup() -> Result<()> {
    use crate::{bindings::switch::Local, ui::reconnect::workflows::editor};
    let dir = tempfile::tempdir()?;
    let board = |arrival| Unit::new(0x0203, b"Board", arrival);
    let (mut app, script) = editor(&Context::default(), &dir, board(1));
    let local = Local {
        model: PRODUCTS[&board(1).pid].model,
        name: "Review".into(),
        program: [1; 32],
        approval: [2; 32],
        scene: None,
    };
    let link = Link {
        chord: Chord { usage: 65, mods: 0 },
        enabled: true,
        action: Destination::Local(Box::new(local.clone())),
    };
    assert!(app.save_global_links(vec![link.clone()]));
    let keyboard = app.local_origin(link.chord)?;
    let stand = app.scripted_stand_shortcut(&link)?;
    let pressed = Instant::now();
    app.hardware.arrivals.insert(board(2).pid, board(2));
    observe(&mut app, pressed + Duration::from_millis(1));
    for source in [keyboard, stand] {
        assert!(source.current(&app));
        let error = app
            .run_local_shortcut(local.clone(), source, pressed.into(), None)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "The selected device changed. Refresh the device list."
        );
    }
    assert!(script.next_request().is_none());
    Ok(())
}

#[test]
fn delayed_presses_cannot_follow_a_catalog_reconnect_at_the_same_location() {
    let mut app = App::workspace(&Context::default());
    let start = Instant::now();
    let at = |n| start + Duration::from_millis(n);
    for p in PRODUCTS
        .values()
        .filter(|p| !p.dedicated() && p.variant != "Shared")
    {
        let pid = p.pid;
        let output = Output::Product(p.model);
        let unit = |n| {
            if p.bluetooth {
                Unit::paired(pid, b"paired")
            } else {
                Unit::new(pid, b"port", n)
            }
        };
        app.hardware.connected = vec![pid];
        app.hardware.arrivals = [(pid, unit(1))].into();
        observe(&mut app, at(0));
        let pressed = Devices::for_press(&app, at(1));
        assert!(pressed.accepts(&app, output), "{pid:04x}");
        // A paired device can return with an identical persistent key.
        if p.bluetooth {
            app.disconnect_linked_inputs(pid);
        }
        app.hardware.arrivals.insert(pid, unit(2));
        observe(&mut app, at(2));
        let delayed = Devices::for_press(&app, at(1));
        assert!(!pressed.accepts(&app, output), "{pid:04x}");
        assert!(!delayed.accepts(&app, output), "{pid:04x}");
        assert!(
            !Devices::for_press(&app, at(2)).accepts(&app, output),
            "{pid:04x}"
        );
        assert!(
            Devices::for_press(&app, at(3)).accepts(&app, output),
            "{pid:04x}"
        );
    }
}

#[test]
fn deferred_direct_and_nested_local_steps_keep_their_own_receiver_generation() {
    use crate::{bindings::switch::Local, pairing::DOCK_PRO};
    let mut app = App::workspace(&Context::default());
    let start = Instant::now();
    let at = |n| start + Duration::from_millis(n);
    let board = Unit::new(0x0203, b"Board", 1);
    let keyboard = Output::Product(PRODUCTS[&board.pid].model);
    let child = 0x00a8;
    let model = PRODUCTS[&child].model;
    let mouse = Output::Product(model);
    let dock = |n| Unit::new(DOCK_PRO, b"Receiver", n);
    app.hardware.connected = vec![board.pid, DOCK_PRO, child];
    app.hardware.radios.insert(child, DOCK_PRO);
    app.hardware.arrivals = [(board.pid, board), (DOCK_PRO, dock(1))].into();
    app.library.macros = vec![
        Sequence {
            name: "Select".into(),
            steps: vec![Step::Switch(Box::new(Action::Local(Box::new(Local {
                model,
                name: "Review".into(),
                program: [1; 32],
                approval: [2; 32],
                scene: None,
            }))))],
        },
        Sequence {
            name: "Nested".into(),
            steps: vec![Step::Macro("Select".into())],
        },
    ];
    observe(&mut app, at(0));
    let queued = app.macro_devices("Nested", at(1));
    assert!(queued.accepts(&app, mouse));
    app.disconnect_linked_inputs(DOCK_PRO);
    app.hardware.arrivals.insert(DOCK_PRO, dock(2));
    observe(&mut app, at(2));
    for request in [
        queued,
        Devices::for_press(&app, at(1)),
        app.macro_devices("Select", at(1)),
        app.macro_devices("Nested", at(1)),
    ] {
        assert!(!request.accepts(&app, mouse));
        assert!(request.accepts(&app, keyboard));
    }
    assert!(app.macro_devices("Nested", at(3)).accepts(&app, mouse));
    // A second live route makes the model ambiguous. Removing the
    // second route cannot turn a stale request into permission.
    app.hardware.connected.push(model);
    app.hardware
        .arrivals
        .insert(model, Unit::new(model, b"Cable", 1));
    observe(&mut app, at(4));
    let ambiguous = Devices::for_press(&app, at(5));
    assert!(!ambiguous.accepts(&app, mouse));
    app.hardware.connected.pop();
    app.hardware.arrivals.remove(&model);
    observe(&mut app, at(6));
    assert!(!ambiguous.accepts(&app, mouse));
    assert!(!Devices::for_press(&app, at(5)).accepts(&app, mouse));
    assert!(Devices::for_press(&app, at(7)).accepts(&app, mouse));
}

#[test]
fn a_delayed_dedicated_switch_cannot_reuse_a_replaced_dock() {
    let mut app = App::workspace(&Context::default());
    app.online = true;
    app.pid = DOCK;
    app.hardware.connected = vec![DOCK];
    app.hardware.paired_routes.insert(DOCK);
    let start = Instant::now();
    let at = |n| start + Duration::from_millis(n);
    for generation in [1, 2] {
        app.hardware
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"Dock", generation));
        observe(&mut app, at(generation * 2));
        let old = Devices::for_press(&app, at(3));
        let fresh = Devices::for_press(&app, at(5));
        for target in [Output::Mouse, Output::Dock] {
            assert_eq!(old.accepts(&app, target), generation == 1);
            assert!(fresh.accepts(&app, target));
        }
    }
}

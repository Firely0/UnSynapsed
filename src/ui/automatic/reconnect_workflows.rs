//! Exercise disconnect and reconnect through the same queue as the editor.
use super::*;
use crate::{catalog::units::Unit, pairing, worker::Inventory};
use unsynapsed_engine::simulation::{dock, mock_with_inventory, with_library_root};

const KEYBOARD: u16 = 0x0290;

fn shared_dock(unit: Unit, awake_mouse: bool) -> Inventory {
    let slots = [2, u8::from(awake_mouse), 0, DONGLE as u8, 1, 2, 0x90];
    let list = pairing::Inventory::read(&mut dock(slots)).unwrap();
    assert!(list.known());
    assert_eq!(list.status(KEYBOARD), pairing::Status::Awake);
    Inventory {
        usb: vec![DOCK],
        arrivals: [(DOCK, unit)].into(),
        receiver_slots: [(DOCK, list)].into(),
        shared_dock: true,
        paired_routes: awake_mouse.then_some(DOCK).into_iter().collect(),
        radios: [(KEYBOARD, DOCK)].into(),
        ..Default::default()
    }
}

#[test]
fn unplugging_a_shared_dock_does_not_move_a_mouse_edit_to_the_cable_or_keyboard() {
    for in_flight in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        with_library_root(dir.path(), || {
            let ctx = Context::default();
            let (mut app, script) = App::scripted(&ctx);
            app.test_desktop(&dir);
            let scan = |app: &mut App, inventory| {
                script.deliver(None, Reply::Products(Ok(inventory), false));
                app.replies();
            };
            let open = |app: &mut App, unit: Unit| {
                app.poll_controls(&ctx);
                let Some((id, Job::Open(pid), arrival)) = script.next_request() else {
                    panic!("Expected a fresh mouse connection")
                };
                assert_eq!((pid, arrival), (unit.pid, Some(unit)));
                let mut link = mock_with_inventory();
                link.pid = pid;
                let snapshot = link.snapshot(false).unwrap();
                script.deliver(Some(id), Reply::Connected(pid, Box::new(snapshot)));
                app.replies();
                assert!(app.online && app.load_error.is_none());
            };
            let receiver = Unit::new(DOCK, b"shared", 1);
            scan(&mut app, shared_dock(receiver, true));
            open(&mut app, receiver);
            assert_eq!(app.hardware.arrival(KEYBOARD), Some(receiver));
            let keyboard = crate::catalog::PRODUCTS[&KEYBOARD].model;
            let mut library = app.library.clone();
            library
                .products
                .entry(keyboard)
                .or_default()
                .copy_active("Paired keyboard".into(), false);
            app.commit_library(library).unwrap();
            let before = app.p.clone();
            app.p.mode = if before.mode == 2 { 1 } else { 2 };
            app.queue_edit(Section::Wheel, before.clone());
            assert_eq!(app.writes.waiting.len(), 1);
            let pending = in_flight.then(|| {
                app.flush_edits(&ctx);
                let Some((id, Job::Edit(DOCK, _, Section::Wheel, ..), arrival)) =
                    script.next_request()
                else {
                    panic!("Missing dock edit")
                };
                assert_eq!(arrival, Some(receiver));
                id
            });

            scan(&mut app, Inventory::default());
            assert!(!app.online && app.writes.waiting.is_empty());
            assert!(app.hardware.arrival(KEYBOARD).is_none());
            let cable = Unit::new(WIRED, b"cable", 2);
            scan(
                &mut app,
                Inventory {
                    usb: vec![WIRED],
                    arrivals: [(WIRED, cable)].into(),
                    ..Default::default()
                },
            );
            if let Some(id) = pending {
                app.poll_controls(&ctx);
                assert!(script.next_request().is_none());
                script.deliver(
                    Some(id),
                    Reply::WriteFailed("Device connection changed".into()),
                );
                app.replies();
            }
            open(&mut app, cable);
            assert_eq!(app.p.mode, before.mode);

            // The keyboard wakes on the reconnected dock while the mouse
            // stays wired. Neither endpoint should receive the old edit.
            let replacement = Unit::new(DOCK, b"shared", 3);
            let mut restored = shared_dock(replacement, false);
            restored.usb.push(WIRED);
            restored.arrivals.insert(WIRED, cable);
            scan(&mut app, restored);
            app.flush_edits(&ctx);
            app.poll_controls(&ctx);
            app.poll_restores(&ctx);
            assert!(app.online && app.pid == WIRED);
            assert_eq!(app.hardware.arrival(KEYBOARD), Some(replacement));
            assert_eq!(app.library.products[&keyboard].selected, "Paired keyboard");
            assert!(app.writes.waiting.is_empty() && script.next_request().is_none());
        });
    }
}

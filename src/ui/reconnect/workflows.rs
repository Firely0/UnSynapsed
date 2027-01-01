//! Deliver inventory changes between a real editor request and its reply.
//! All persisted approvals live in the test's temporary desktop.
use super::*;
use crate::catalog::{Change, Control, Value};
use crate::worker::{Inventory, script::Script};

pub(in crate::ui) fn editor(ctx: &Context, dir: &tempfile::TempDir, unit: Unit) -> (App, Script) {
    let (mut app, script) = App::scripted(ctx);
    app.test_desktop(dir);
    script.deliver(
        None,
        Reply::Products(
            Ok(Inventory {
                usb: vec![unit.pid],
                arrivals: [(unit.pid, unit)].into(),
                ..Default::default()
            }),
            false,
        ),
    );
    app.replies();
    (app, script)
}

#[test]
fn catalog_edits_pin_the_transport_and_cannot_approve_a_replacement() -> anyhow::Result<()> {
    use crate::{
        catalog::{saved, smart_dimming},
        pairing,
    };

    let dir = tempfile::tempdir()?;
    let (mut app, script) = App::scripted(&Context::default());
    app.test_desktop(&dir);
    for p in PRODUCTS.values().filter(|p| !p.dedicated()) {
        let pid = p.pid;
        let receivers = pairing::RECEIVERS
            .iter()
            .filter_map(|&(id, _)| pairing::supports(id, pid).then_some(id))
            .chain(pairing::fixed_receiver(pid));
        for master in std::iter::once(pid).chain(receivers) {
            let receiver = (pid != master).then_some(master);
            let (first, replacement) = if p.bluetooth {
                (Unit::paired(pid, b"first"), Unit::paired(pid, b"other"))
            } else {
                (Unit::new(master, b"port", 1), Unit::new(master, b"port", 2))
            };
            let devices = Inventory {
                usb: if p.bluetooth { vec![] } else { vec![master] },
                arrivals: [(master, first)].into(),
                radios: receiver.map(|id| (pid, id)).into_iter().collect(),
                ..Default::default()
            };
            let mut later = devices.clone();
            later.arrivals.insert(master, replacement);
            app.hardware.connected = std::iter::once(pid).chain(receiver).collect();
            app.hardware.radios.clone_from(&devices.radios);
            app.hardware.arrivals.clone_from(&devices.arrivals);
            for &control in p.controls.iter().filter(|c| !c.read_only()) {
                // Preflight depends on the route alone. Controls with no
                // editor default use an inert placeholder, never encoded.
                let value = saved::starting_value(pid, control).unwrap_or(Value::Toggle(false));
                let change = Change {
                    pid,
                    control,
                    previous: value,
                    next: value,
                };
                let route = format!("{pid:04X} via {master:04X} {}", control.label());
                let supported = match control {
                    Control::SmartDimming => {
                        !p.bluetooth && smart_dimming::available(pid, receiver)
                    }
                    Control::Surface => !p.bluetooth,
                    _ => !p.bluetooth || !control.polling_control(),
                };
                app.submit(Job::Change(change))?;
                assert_eq!(
                    script.next_request_is_current(&devices),
                    supported,
                    "{route}"
                );
                app.submit(Job::Change(change))?;
                assert!(!script.next_request_is_current(&later), "{route}");

                app.reconnect.inventory(&devices);
                app.switching.identities.remove(&pid);
                let job = Job::Change(change);
                let eligible = restore::eligible(pid, control);
                let needs_slot = restore::multi_slot(pid) && !restore::device_setting(pid, control);
                assert_eq!(
                    !app.restore_edits(&job).is_empty(),
                    eligible && !needs_slot,
                    "{route}"
                );
                app.switching.identities.insert(pid, Slot::named(1, "Work"));
                let edits = app.restore_edits(&job);
                assert_eq!(!edits.is_empty(), eligible, "{route}");
                if let Some(edit) = edits.first() {
                    assert_eq!(edit.unit, first.endpoint(pid), "{route}");
                    app.reconnect.edits = edits;
                    app.reconnect.inventory(&later);
                    app.confirm_restore_edits(
                        &Reply::Controls(pid, Ok(vec![(control, Ok(value))])),
                        None,
                    );
                    assert!(app.restore_settings().is_empty(), "{route}");
                }
            }
        }
    }
    assert!(script.next_request().is_none());
    Ok(())
}

#[test]
fn delayed_panel_cannot_approve_a_setting_after_the_slot_changes() {
    let ctx = Context::default();
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    let slot = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([1; 16]),
    };
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let previous = Value::Brightness(127);
    let next = Value::Brightness(56);
    for observed in [
        Some(Slot::named(3, "Work")),
        Some(Slot {
            identity: Some([2; 16]),
            ..slot.clone()
        }),
        Some(Slot {
            label: "Renamed".into(),
            ..slot.clone()
        }),
        None,
        Some(slot.clone()),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.open_product(pid);
        app.poll_controls(&ctx);
        let Some((read, Job::Inspect(target), arrival)) = script.next_request() else {
            panic!("expected inspection")
        };
        assert_eq!((target, arrival), (pid, Some(unit)));
        script.deliver(None, Reply::CatalogSlot(pid, slot.id, Some(slot.clone())));
        script.deliver(
            Some(read),
            Reply::Controls(pid, Ok(vec![(control, Ok(previous))])),
        );
        app.replies();
        app.send(Job::Change(Change {
            pid,
            control,
            previous,
            next,
        }));
        let Some((write, Job::Change(change), arrival)) = script.next_request() else {
            panic!("expected one brightness edit")
        };
        assert_eq!(
            (
                change.pid,
                change.control,
                change.previous,
                change.next,
                arrival
            ),
            (pid, control, previous, next, Some(unit))
        );

        // The selected local name stays the same even when the device's
        // active bank was replaced. A matching number alone proves nothing.
        let id = observed.as_ref().map_or(slot.id, |s| s.id);
        script.deliver(None, Reply::CatalogSlot(pid, id, observed.clone()));
        script.deliver(
            Some(write),
            Reply::Controls(pid, Ok(vec![(control, Ok(next))])),
        );
        app.replies();
        assert!(app.pending.is_none() && script.next_request().is_none());
        assert_eq!(app.active_catalog_slot(pid), Some(id));
        let expected = (observed.as_ref() == Some(&slot)).then_some(&slot);
        assert_eq!(
            app.saved_settings(unit).and_then(|s| s.slot.as_ref()),
            expected,
            "{observed:?}"
        );
    }
}

#[test]
fn a_saved_restore_stays_with_its_slot_when_one_profile_is_stored_twice() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let pid = 0x0228;
    let unit = Unit::new(pid, b"keyboard", 1);
    let (mut app, script) = editor(&ctx, &dir, unit);
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let change = Change {
        pid,
        control,
        previous: Value::Brightness(127),
        next: Value::Brightness(56),
    };
    let saved = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([2; 16]),
    };
    let other = Slot {
        id: 3,
        label: "Work".into(),
        identity: Some([3; 16]),
    };
    let set = app
        .library
        .products
        .entry(PRODUCTS[&pid].model)
        .or_default();
    set.copy_active("Work".into(), false);
    for slot in [&saved, &other] {
        set.link_slot(slot.id, None, "Work".into());
        set.stored_slots.insert(slot.id, slot.clone());
    }
    set.settings
        .entry("Work".into())
        .or_default()
        .entry(pid)
        .or_default()
        .insert(crate::catalog::saved::setting_key(control), change.next);
    let receipt = Edit::new(unit, "Work".into(), change)
        .unwrap()
        .pin(Some(saved.clone()))
        .unwrap();
    app.save_restore_settings(|book| receipt.confirm(&vec![(control, Ok(change.next))], book));
    assert!(app.saved_settings(unit).is_some());

    let replacement = Slot {
        identity: Some([4; 16]),
        ..saved.clone()
    };
    for slot in [&other, &replacement, &saved] {
        // Even relinking a replacement bank to the same local profile
        // does not transfer an earlier bank's restore receipt.
        app.library
            .products
            .get_mut(&PRODUCTS[&pid].model)
            .unwrap()
            .stored_slots
            .insert(slot.id, slot.clone());
        app.switching.observe(pid, slot.id, Some(slot.clone()));
        app.reconnect.selected(pid);
        assert!(!app.catalog_inactive(pid, false));
        assert_eq!(app.restore_review(pid).0.is_some(), slot == &saved);
        app.poll_restores(&ctx);
        if slot != &saved {
            assert!(
                script.next_request().is_none(),
                "queued an old bank's settings"
            );
        } else {
            assert!(
                matches!(script.next_request(), Some((_, Job::RestoreSettings(_), Some(u))) if u == unit)
            );
        }
    }
}

#[test]
fn identical_keyboards_reconnect_in_reverse_without_sharing_profiles_or_permissions() {
    use crate::catalog::units::Scope;
    use crate::product::{Preference, preference_key};
    use unsynapsed_engine::simulation::{keyboard, with_control_links, with_library_root};

    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let pid = 0x0228;
    let model = PRODUCTS[&pid].model;
    let key = preference_key("Lighting", "Brightness", "Brightness");
    let devices = [(b"left", "Studio", 22, 56), (b"desk", "Work", 65, 166)];
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let slot = Slot {
        id: 2,
        label: "Work".into(),
        identity: Some([2; 16]),
    };
    let open = |dir: &tempfile::TempDir, unit| {
        let (mut app, script) = editor(&ctx, dir, unit);
        app.set_library(Library::load(route(app.pid).model));
        assert!(app.load_error.is_none());
        (app, script)
    };
    with_library_root(dir.path(), || {
        for (port, name, percent, raw) in devices {
            let unit = Unit::new(pid, port, 1);
            Scope::Device(unit).run(|| {
                let (mut app, _script) = open(&dir, unit);
                let mut next = app.library.clone();
                let book = next.products.entry(model).or_default();
                book.copy_active(name.into(), false);
                let prefs = book.preferences.entry(name.into()).or_default();
                prefs.insert(key.clone(), Preference::Number(percent));
                prefs.insert(
                    preference_key("Lighting", "Brightness", "Enabled"),
                    Preference::Toggle(true),
                );
                app.commit_library(next).unwrap();
                let change = Change {
                    pid,
                    control,
                    previous: Value::Brightness(127),
                    next: Value::Brightness(raw),
                };
                let receipt = Edit::new(unit, name.into(), change)
                    .unwrap()
                    .pin(Some(slot.clone()))
                    .unwrap();
                app.save_restore_settings(|book| {
                    receipt.confirm(&vec![(control, Ok(change.next))], book)
                });
                assert!(app.saved_settings(unit).is_some());
            });
        }
        for (port, name, percent, raw) in devices.into_iter().rev() {
            let unit = Unit::new(pid, port, 2);
            Scope::Device(unit).run(|| {
                let (mut app, script) = open(&dir, unit);
                let book = &app.library.products[&model];
                assert_eq!(book.selected, name);
                assert_eq!(book.preferences[name][&key], Preference::Number(percent));
                let saved = app.saved_settings(unit).unwrap();
                let other_port = if port == b"left" { b"desk" } else { b"left" };
                with_control_links(vec![], || {
                    for wrong in [Unit::new(pid, port, 1), Unit::new(pid, other_port, 2)] {
                        let request =
                            Request::from_profile(unit, saved, Some(book), &[], None).unwrap();
                        assert!(
                            request
                                .restore(
                                    wrong,
                                    &Default::default(),
                                    Some(&Default::default()),
                                    |_| false
                                )
                                .is_err()
                        );
                    }
                });
                app.poll_restores(&ctx);
                let Some((_, Job::RestoreSettings(request), arrival)) = script.next_request()
                else {
                    panic!("Missing reconnect check for {name}")
                };
                assert_eq!((arrival, request.unit), (Some(unit), unit));
                let first = keyboard(2, 127, move |d| {
                    if d[7] < 128 {
                        assert_eq!(d[6..11], [15, 4, 2, 5, raw]);
                    }
                });
                let panel = keyboard(2, raw, |d| assert!(d[7] >= 128));
                let writes = with_control_links(vec![first, panel], || {
                    request.restore(unit, &Default::default(), Some(&Default::default()), |_| {
                        false
                    })
                })
                .unwrap();
                assert_eq!(writes, 1);

                // The same profile file alone on another computer cannot
                // grant that installation permission to restore a setting.
                let other = tempfile::tempdir().unwrap();
                with_library_root(other.path(), || {
                    let (mut remote, script) = open(&other, unit);
                    assert!(remote.library.products.is_empty());
                    remote.commit_library(app.library.clone()).unwrap();
                    assert!(remote.saved_settings(unit).is_none());
                    remote.poll_restores(&ctx);
                    assert!(script.next_request().is_none());
                });
            });
        }
    });
}

#[test]
fn a_stopped_smart_latency_rule_cannot_resume_after_an_unreadable_row() {
    use crate::catalog::{
        WriteEvidence::{NotSent, RuleStopped},
        listening::{Field, Mode},
    };
    let ctx = Context::default();
    let pid = 0x0576;
    let control = Control::Listening(Field::Latency);
    let range = Value::AudioMode(Mode::Range);
    let smart = Value::AudioMode(Mode::Smart);
    let always = Value::AudioMode(Mode::Always);
    let unit = Unit::new(pid, b"headset", 1);
    for (manual, panel, evidence, retained) in [
        (
            range,
            Ok(vec![(control, Err("timeout".into()))]),
            NotSent,
            false,
        ),
        (
            range,
            Err("timeout".into()),
            RuleStopped { sent: false },
            false,
        ),
        (
            always,
            Err("timeout".into()),
            RuleStopped { sent: true },
            false,
        ),
        (range, Err("rejected".into()), NotSent, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, script) = editor(&ctx, &dir, unit);
        app.open_product(pid);
        app.hardware.started(pid);
        app.hardware.received(pid, Ok(vec![(control, Ok(range))]));
        for (previous, next, rows, write) in [
            (range, smart, Ok(vec![(control, Ok(smart))]), NotSent),
            (smart, manual, panel, evidence),
        ] {
            app.send(Job::Change(Change {
                pid,
                control,
                previous,
                next,
            }));
            let Some((id, Job::Change(c), arrival)) = script.next_request() else {
                panic!("expected a latency edit")
            };
            assert_eq!((c.next, arrival), (next, Some(unit)));
            script.deliver_with(Some(id), Reply::Controls(pid, rows), Some(write));
            app.replies();
            assert!(app.pending.is_none() && script.next_request().is_none());
            if next == smart {
                let saved = app.shared_settings(unit).unwrap();
                assert_eq!(
                    Request::from_device(unit, saved).unwrap().rules.game,
                    Some((control, smart))
                );
            }
        }
        drop(app);
        let next = Unit::new(pid, b"headset", 2);
        let (mut app, script) = editor(&ctx, &dir, next);
        app.poll_restores(&ctx);
        let mut queued = script.next_request();
        if let Some((id, Job::WirelessPresence(u), _)) = queued {
            assert_eq!(u, next);
            script.deliver(Some(id), Reply::WirelessPresence(u, Ok(true)));
            app.replies();
            app.poll_restores(&ctx);
            queued = script.next_request();
        }
        if retained {
            let Some((_, Job::RestoreSettings(r), arrival)) = queued else {
                panic!("a rejected change must preserve the rule")
            };
            assert_eq!(arrival, Some(next));
            assert_eq!(r.rules.game, Some((control, smart)));
        } else {
            assert!(
                queued.is_none(),
                "the stopped rule was queued after restart"
            );
        }
    }
}

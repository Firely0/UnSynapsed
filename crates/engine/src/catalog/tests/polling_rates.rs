use super::*;

#[test]
fn stored_high_speed_polling_never_writes_the_live_selector() {
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values.insert((0, 0x40, 2, 0), vec![2, 8]);
    let mut link = Link {
        pid: 0x91,
        io: Box::new(sim),
    };
    let settings = BTreeMap::from([("Polling".into(), Value::Polling(4000))]);
    let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
    assert!(writes.borrow().is_empty());
    onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
    assert_eq!(*writes.borrow(), [vec![0xff, 0, 0x40, 2, 2]]);
}

#[test]
fn polling_choices_match_the_captured_mouse_panels() {
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Mouse" && p.variant == "Main")
    {
        let Some(control) = p.controls.iter().find(|c| !c.rates_for(p.pid).is_empty()) else {
            continue;
        };
        let fields = crate::panels::for_tab(p.model, "Performance")
            .iter()
            .flat_map(|panel| &panel.fields);
        for field in fields {
            if field.label == "Smart Polling Rate Switcher" {
                assert!(p.switching(), "{:04x}", p.pid);
            }
            if field.label == "Polling Rate" && field.kind == "choice" {
                let expected = field
                    .options
                    .iter()
                    .map(|s| s.parse::<u16>().unwrap())
                    .collect::<Vec<_>>();
                assert_eq!(control.rates_for(p.pid), expected, "{:04x}", p.pid);
            }
        }
    }
    for pid in [0x62, 0xc7, 0xc8, 0xd0, 0xd1] {
        let mut link = fake(pid);
        let control = Control::Polling(0x1f);
        assert!(PRODUCTS[&pid].controls.contains(&control));
        control
            .change(&mut link, Value::Polling(1000), Value::Polling(250))
            .unwrap();
        assert_eq!(control.read(&mut link).unwrap(), Value::Polling(250));
    }
    for pid in [0x6e, 0x71, 0x62] {
        let mut link = fake(pid);
        let control = PRODUCTS[&pid]
            .controls
            .iter()
            .find(|c| matches!(c, Control::Polling(_)))
            .unwrap();
        assert!(
            control
                .change(&mut link, Value::Polling(1000), Value::Polling(125))
                .is_err()
        );
    }
}

#[test]
fn profile_polling_binds_the_onboard_slot_and_rejects_changes() {
    for (pid, address) in [(0xa7, 0x1f), (0xa8, 0x1f), (0x75, 0)] {
        let product = &PRODUCTS[&pid];
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![3]);
        let writes = sim.writes.clone();
        let mut link = Link {
            pid,
            io: Box::new(sim),
        };
        let (control, old) = read_controls(product, &mut link)
            .into_iter()
            .find(|(c, _)| matches!(c, Control::ProfilePolling(_)))
            .unwrap();
        let old = old.unwrap();
        control.change(&mut link, old, Value::Polling(500)).unwrap();
        assert_eq!(*writes.borrow(), [vec![address, 0, 0x0e, 3, 2]]);
        // Same starting rate but a different active slot must not pass.
        let changed = Simulated::default();
        let writes = changed.writes.clone();
        link.io = Box::new(changed);
        assert!(control.change(&mut link, old, Value::Polling(500)).is_err());
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn smart_polling_uses_selector_zero_and_yields_to_external_changes() {
    let (p, c) = PRODUCTS
        .values()
        .filter(|p| p.native_switching())
        .find_map(|p| {
            p.controls
                .iter()
                .copied()
                .find(|c| {
                    matches!(
                        c,
                        Control::FastPolling {
                            store_tx: Some(_),
                            ..
                        }
                    )
                })
                .map(|c| (p, c))
        })
        .unwrap();
    let fake = Simulated::default();
    let log = fake.writes.clone();
    let mut session = Session::from_controls(
        Link {
            pid: p.pid,
            io: Box::new(fake),
        },
        vec![(c, Value::Polling(1000))],
        onboard::spec(p.pid).filter(|s| s.slots > 1).map(|_| 1),
    );
    let rule = polling::Rule {
        pid: p.pid,
        desktop: 1000,
        fullscreen: 500,
    };
    for invalid in [
        polling::Rule { pid: 0, ..rule },
        polling::Rule {
            desktop: 125,
            ..rule
        },
        polling::Rule {
            fullscreen: 42,
            ..rule
        },
    ] {
        assert!(polling::Switcher::start(&mut session, invalid).is_err());
    }
    let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
    assert_eq!(policy.update(&mut session, Some(false)).unwrap(), None);
    assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
    assert_eq!(policy.update(&mut session, Some(true)).unwrap(), None);
    assert_eq!(policy.update(&mut session, None).unwrap(), Some(1000));
    assert_eq!(policy.update(&mut session, None).unwrap(), None);
    assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
    assert_eq!(
        policy.update(&mut session, Some(false)).unwrap(),
        Some(1000)
    );
    assert_eq!(log.borrow().len(), 4);
    assert!(log.borrow().iter().all(|p| p[1..4] == [0, 0x40, 0]));
    session
        .0
        .as_mut()
        .unwrap()
        .0
        .request(0x1f, 0, 0x40, 2, &[0, 64])
        .unwrap();
    assert!(policy.update(&mut session, Some(true)).is_err());
    assert_eq!(log.borrow().len(), 5);
}

#[test]
fn keyboard_polling_preserves_the_live_selector_when_storing_in_slot() -> Result<()> {
    let mut seen = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| matches!(p.family, "Keyboard" | "Keypad"))
    {
        let Some(&c) = p
            .controls
            .iter()
            .find(|c| matches!(c, Control::FastPolling { .. }))
        else {
            continue;
        };
        assert_eq!(polling::request_size(p.pid), 2);
        assert!(polling::profile_keyboard(p.pid), "{:04x}", p.pid);
        let slot = onboard::spec(p.pid).map_or(1, |s| s.slots);
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![slot]);
        let log = sim.writes.clone();
        let mut l = Link {
            pid: p.pid,
            io: Box::new(sim),
        };
        c.change(&mut l, Value::Polling(1000), Value::Polling(500))?;
        assert_eq!(c.read(&mut l)?, Value::Polling(500));
        assert_eq!(c.read_at(&mut l, 0)?, Value::Polling(1000));
        assert_eq!(log.borrow()[0][1..], [0, 0x40, slot, 16]);
        seen += 1;
    }
    assert!(seen >= 20);
    Ok(())
}

#[test]
fn blackwidow_keeps_wired_and_receiver_rates_separate() {
    for (wired, rx) in [
        (0x2cc, 0x2c9),
        (0x2d4, 0x2d2),
        (0x2d7, 0x2d5),
        (0x2b3, 0x2b4),
    ] {
        for (pid, limit) in [(wired, 1000), (rx, 4000)] {
            let control = PRODUCTS[&pid]
                .controls
                .iter()
                .find(|c| matches!(c, Control::FastPolling { .. } | Control::ProfilePolling(_)))
                .unwrap();
            assert_eq!(control.rates_for(pid).last(), Some(&limit));
            assert!(!control.rates_for(pid).contains(&8000));
            if pid == rx && pid != 0x2b4 {
                let dock = crate::model::DOCK;
                assert_eq!(polling::limit(pid, None, false), 1000);
                assert_eq!(polling::limit(pid, Some(dock), true), 1000);
                assert!(polling::limit(pid, Some(dock), false) >= 4000);
            }
        }
    }
}

#[test]
fn failed_profile_polling_keeps_the_rejection_for_the_bound_slot() {
    struct RejectPolling(Box<dyn crate::link::Transport>);
    impl crate::link::Transport for RejectPolling {
        fn send(&mut self, request: &[u8; 90]) -> Result<()> {
            assert!(request[7] >= 128);
            self.0.send(request)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut response = self.0.recv()?;
            if response[6..8] == [0, 0x8e] {
                response[0] = 5;
            }
            Ok(response)
        }
    }
    let pid = 0xcc;
    let mut link = fake(pid);
    link.io = Box::new(RejectPolling(link.io));
    let mut failure = ReadFailure::default();
    let readings = read_controls_observed(&PRODUCTS[&pid], &mut link, &mut failure, Control::read);
    let (control, _) = readings.iter().find(|(_, v)| v.is_err()).unwrap();
    assert_eq!(control.observed_polling_bank(), Some(1));
    assert_eq!(
        failure.status(&readings).and_then(|s| s.code_for(pid)),
        Some(5)
    );
}

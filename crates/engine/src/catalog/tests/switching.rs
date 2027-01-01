use super::*;

#[test]
fn reviewed_settings_use_only_the_selected_slot_and_skip_global_keys() {
    let mut sim = Simulated::default();
    let writes = sim.writes.clone();
    sim.values
        .insert((4, 6, 0, 0), vec![2, 1, 1, 1, 3, 32, 3, 32, 0, 0]);
    sim.values.insert((15, 2, 2, 4), vec![2, 4, 8, 0, 0, 0]);
    let mut link = Link {
        pid: 0xa7,
        io: Box::new(sim),
    };
    let settings = BTreeMap::from([
        (
            "DPI stages".into(),
            Value::Stages {
                active: 1,
                count: 1,
                dpi: [[1600, 1600], [0; 2], [0; 2], [0; 2], [0; 2]],
            },
        ),
        ("Polling".into(), Value::Polling(500)),
        ("Logo brightness".into(), Value::Brightness(26)),
        ("zone-4".into(), Value::Brightness(26)),
        ("effect-4".into(), Value::Effect(1, [0, 255, 0])),
        ("Sleep after inactivity".into(), Value::Sleep(300)),
    ]);
    let plan = onboard_settings::review(&mut link, 2, &settings).unwrap();
    assert_eq!(plan.len(), 4);
    assert_eq!(plan.skipped, ["Sleep after inactivity"]);
    assert!(writes.borrow().is_empty());
    onboard_settings::store(&mut link, &plan, |_| Ok(())).unwrap();
    assert_eq!(writes.borrow().len(), 4);
    assert!(writes.borrow().iter().all(|packet| packet[3] == 2));
    let now = onboard_settings::review(&mut link, 2, &settings).unwrap();
    assert!(plan.same_scope(&now));
    assert_ne!(plan, now);
    onboard_settings::store(&mut link, &now, |_| Ok(())).unwrap();
    assert!(onboard_settings::store(&mut link, &plan, |_| Ok(())).is_err());
    assert_eq!(writes.borrow().len(), 4);
}

#[test]
fn changing_connection_or_profile_cannot_redirect_a_switch() {
    let pid = 0xcc;
    let mut link = fake(pid);
    let readings = read_controls(&PRODUCTS[&pid], &mut link)
        .into_iter()
        .filter_map(|(c, r)| r.ok().map(|v| (c, v)))
        .collect();
    let slot = onboard::baseline(&mut link).unwrap();
    let mut session = Session::from_controls(link, readings, slot);
    let rule = polling::Rule {
        pid,
        desktop: 1000,
        fullscreen: 500,
    };
    let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
    for (new_pid, slot) in [(0xcd, 1), (pid, 3)] {
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![slot]);
        let log = sim.writes.clone();
        session.0.as_mut().unwrap().0 = Link {
            pid: new_pid,
            io: Box::new(sim),
        };
        assert!(policy.update(&mut session, Some(true)).is_err());
        assert!(log.borrow().is_empty());
    }
    assert_ne!(polling::preference(0xcc), polling::preference(0xcd));
}

#[test]
fn standard_switcher_restores_only_the_original_profile() {
    for pid in [0xc0, 0xcc, 0xcd, 0xd6, 0xd7, 0xde, 0xdf, 0xb00a, 0xb00b] {
        let p = &PRODUCTS[&pid];
        let mut link = fake(pid);
        let readings = read_controls(p, &mut link)
            .into_iter()
            .filter_map(|(c, value)| value.ok().map(|v| (c, v)))
            .collect();
        let slot = onboard::baseline(&mut link).unwrap();
        let mut session = Session::from_controls(link, readings, slot);
        let rule = polling::Rule {
            pid,
            desktop: 1000,
            fullscreen: 500,
        };
        let mut policy = polling::Switcher::start(&mut session, rule).unwrap();
        assert_eq!(policy.update(&mut session, Some(true)).unwrap(), Some(500));
        assert_eq!(policy.update(&mut session, None).unwrap(), Some(1000));
    }
}

#[test]
fn identical_live_values_do_not_authorize_a_different_slot() {
    // Neither of these uses the slot number in its SET report. Changing
    // the physical slot must invalidate a prior read even at equal rates.
    let mut link = fake(0x91);
    let control = PRODUCTS[&link.pid]
        .controls
        .iter()
        .copied()
        .find(|c| matches!(c, Control::FastPolling { .. }))
        .unwrap();
    let slot = onboard::baseline(&mut link).unwrap();
    assert_eq!(slot, Some(1));
    let mut session = Session::from_controls(link, vec![(control, Value::Polling(1000))], slot);
    let mut policy = polling::Switcher::start(
        &mut session,
        polling::Rule {
            pid: 0x91,
            desktop: 1000,
            fullscreen: 500,
        },
    )
    .unwrap();
    let mut sim = Simulated::default();
    sim.values.insert((5, 4, 0, 0), vec![2]);
    let writes = sim.writes.clone();
    session.0.as_mut().unwrap().0.io = Box::new(sim);
    assert!(policy.update(&mut session, Some(true)).is_err());
    assert!(writes.borrow().is_empty());

    let actual = vec![
        (Control::Zone { tx: 0x1f, zone: 4 }, Value::Brightness(127)),
        (Control::Zone { tx: 0x1f, zone: 5 }, Value::Brightness(127)),
    ];
    let plan = quick_lighting::Plan::build(0xa7, &actual, Some(40), None).unwrap();
    let mut sim = Simulated::default();
    sim.values.insert((5, 4, 0, 0), vec![2]);
    let writes = sim.writes.clone();
    let link = Link {
        pid: 0xa7,
        io: Box::new(sim),
    };
    let mut session = Session::from_controls(link, actual, Some(1));
    assert!(session.apply_quick_lighting(plan).is_err());
    assert!(writes.borrow().is_empty());
}

#[test]
fn a_slot_switch_after_the_session_check_cannot_retarget_an_edit() {
    for p in PRODUCTS
        .values()
        .filter(|p| onboard::spec(p.pid).is_some_and(|s| s.slots > 1))
    {
        for &control in &p.controls {
            let (previous, next) = match control {
                Control::Brightness { extended: true, .. } => {
                    (Value::Brightness(127), Value::Brightness(56))
                }
                Control::Dpi { .. } => (Value::Dpi(800, 800), Value::Dpi(1600, 1600)),
                _ => continue,
            };
            let mut sim = Simulated::default();
            sim.values.insert((5, 4, 0, 0), vec![1]);
            let writes = sim.writes.clone();
            let pid = p.pid;
            let link = Link {
                pid,
                io: switched(sim, [5, 0x84]),
            };
            let mut editor = Session::from_controls(link, vec![(control, previous)], Some(1));
            let result = editor.apply(Change {
                pid,
                control,
                previous,
                next,
            });
            assert!(
                writes.borrow().is_empty(),
                "{pid:04X} {control:?} {:?}",
                writes.borrow()
            );
            assert_eq!(
                result.unwrap_err().to_string(),
                "The active profile changed. Read controls again.",
                "{pid:04X} {control:?}"
            );
        }
    }
}

#[test]
fn a_backlight_shortcut_cannot_follow_a_switch_after_its_last_guard() {
    use backlight::{Action, Memory, Request};
    for reviewed in [1, 2] {
        // Capture the active bank, read its level and check it again.
        // The next GET inside change now sees slot 2, at the same level.
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![reviewed]);
        let writes = sim.writes.clone();
        let pid = 0x0228;
        let mut read = false;
        let io = after_reply(sim, move |s| {
            if s.last[6..8] == [15, 0x84] {
                read = true;
            } else if read && s.last[6..8] == [5, 0x84] {
                s.values.insert((5, 4, 0, 0), vec![2]);
            }
        });
        let link = Link { pid, io };
        let request = Request {
            pid,
            action: Action::Toggle,
            expected: Some(reviewed),
            identity: None,
        };
        let unit = units::Unit::new(pid, b"keyboard", 1);
        let outcome = units::Scope::Device(unit).run(|| {
            crate::simulation::with_control_links(vec![link], || {
                Memory::default().apply(request, &Default::default())
            })
        });
        if reviewed == 1 {
            assert!(outcome.is_err());
            assert!(writes.borrow().is_empty(), "{:?}", writes.borrow());
        } else {
            assert_eq!(outcome.unwrap(), 0);
            assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 2, 5, 0]]);
        }
    }
}

#[test]
fn quick_lighting_cannot_verify_a_level_from_a_transient_profile() -> Result<()> {
    let pid = 0x0228;
    let fixed = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let live = Control::Zone { tx: 0x1f, zone: 5 };
    let allowed = vec![
        (fixed, Value::Brightness(127)),
        (live, Value::Brightness(255)),
    ];
    let plan = quick_lighting::Plan::build(pid, &allowed, Some(56), None)?;
    let mut sim = Simulated::default();
    sim.values.insert((15, 0, 0, 0), vec![5, 0, 3, 6, 22]);
    sim.values.insert((15, 4, 2, 5), vec![2, 5, 56]);
    let writes = sim.writes.clone();
    let io = after_reply(sim, |s| {
        // After the first verified read, the physical keyboard changes
        // its level and briefly selects another bank at the target level.
        if s.last[6..10] == [15, 0x84, 1, 5] && !s.writes.borrow().is_empty() {
            s.values.insert((15, 4, 1, 5), vec![1, 5, 80]);
            s.values.insert((5, 4, 0, 0), vec![2]);
        } else if s.last[6..8] == [5, 0x84] {
            s.values.insert((5, 4, 0, 0), vec![1]);
        }
    });
    let mut session = Session::from_controls(Link { pid, io }, allowed, Some(1));
    let result = session.apply_quick_lighting(plan);
    assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, 1, 5, 56]]);
    assert!(
        result.is_err(),
        "Slot 1 is now at 80. Only slot 2 is at 56."
    );
    Ok(())
}

#[test]
fn a_different_slot_cannot_confirm_a_matching_backlight_after_the_write() {
    let pid = 0x0228;
    let control = Control::Brightness {
        tx: 0x1f,
        extended: true,
        zone: 5,
    };
    let previous = Value::Brightness(127);
    for slot in [1, 2] {
        let mut sim = Simulated::default();
        sim.values.insert((5, 4, 0, 0), vec![slot]);
        sim.values.insert((15, 4, 2, 5), vec![2, 5, 56]);
        sim.values.insert((15, 4, slot, 5), vec![slot, 5, 127]);
        let writes = sim.writes.clone();
        let link = Link {
            pid,
            io: switched(sim, [15, 4]),
        };
        let mut editor = Session::from_controls(link, vec![(control, previous)], Some(slot));
        let result = editor.apply(Change {
            pid,
            control,
            previous,
            next: Value::Brightness(56),
        });
        assert_eq!(*writes.borrow(), [vec![0x1f, 15, 4, slot, 5, 56]]);
        assert_eq!(result.is_ok(), slot == 2, "{result:?}");
    }
}

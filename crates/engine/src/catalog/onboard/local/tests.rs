mod layers;
use super::*;
use crate::bindings::{ActionKind, Binding, Step};
use std::cell::RefCell;

#[test]
fn volume_defaults_never_request_driver_mode_but_custom_rotation_still_plays() -> Result<()> {
    let mut models = std::collections::BTreeSet::new();
    for p in PRODUCTS.values().filter(|p| supported(p.pid)) {
        let Some(ids) = inputs::volume_wheel(p) else {
            continue;
        };
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        let rows = &mut set.entries.get_mut(&set.selected).unwrap()[0];
        for (id, value) in ids.into_iter().zip([0xea, 0xe9]) {
            if let Some(binding) = crate::product::defaults::binding(p.model, id, false) {
                assert_eq!(binding.value, value, "{:04x} {id}", p.pid);
            }
            let a = Assignment {
                binding: Binding {
                    value,
                    ..Binding::new(ActionKind::Media)
                },
                name: None,
            };
            rows.insert(id.into(), a);
        }
        let mut plan = Automatic::default();
        plan.record(p, &lib, false, &ids)?;
        assert!(plan.empty());
        let (native, warnings) = rules(p, &lib, false);
        assert!(native.is_empty() && warnings.is_empty());
        let set = lib.products.get_mut(&p.model).unwrap();
        set.entries.get_mut(&set.selected).unwrap()[0]
            .get_mut(ids[0])
            .unwrap()
            .binding
            .value = 0xe9;
        let (custom, warnings) = rules(p, &lib, false);
        assert!(warnings.is_empty());
        assert_eq!(custom.len(), 1);
        assert!(matches!(
            custom[0].trigger,
            Trigger::Volume {
                increment: false,
                ..
            }
        ));
        models.insert(p.model);
    }
    assert!(models.contains(&0x2d7));
    Ok(())
}

#[test]
fn every_local_input_matches_its_model_and_direction() {
    let mut count = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && supported(p.pid))
    {
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        for b in &p.layout().buttons {
            set.entries.get_mut(&set.selected).unwrap()[0]
                .insert(b.id.clone(), Assignment::default());
        }
        for eight in [false, true] {
            if eight && p.family != "Keypad" {
                continue;
            }
            let (rules, warnings) = rules(p, &lib, eight);
            assert!(warnings.is_empty());
            for rule in &rules {
                let active = match rule.trigger {
                    Trigger::Special(ref code) | Trigger::Dynamic(ref code) => {
                        Sample::Keys(std::slice::from_ref(code))
                    }
                    Trigger::Stick(d) => Sample::Dirs([Some(d), None]),
                    Trigger::Keypad(i) => Sample::Button(i, true),
                    Trigger::Cooling(button) => Sample::Cooling(button),
                    Trigger::Pod(gesture) => Sample::Pod(gesture),
                    Trigger::Volume { up, increment } => {
                        assert_eq!(
                            Sample::Pulse(if up { 1 } else { -1 }).pressed(rule.trigger),
                            Some(true)
                        );
                        assert_eq!(
                            Sample::Pulse(if up { -1 } else { 1 }).pressed(rule.trigger),
                            Some(false)
                        );
                        Sample::Media(if increment { 1 } else { -1 })
                    }
                };
                assert_eq!(active.pressed(rule.trigger), Some(true));
                assert_eq!(
                    rules
                        .iter()
                        .filter(|r| active.pressed(r.trigger) == Some(true))
                        .count(),
                    1
                );
                // A physical keypad button is present in both stick modes.
                if !eight || matches!(rule.trigger, Trigger::Stick(_)) {
                    count += 1;
                }
            }
        }
    }
    assert_eq!(count, 287);
}

#[test]
fn automatic_playback_covers_each_assignable_local_control() -> Result<()> {
    let mut count = 0;
    let mut models = std::collections::BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && supported(p.pid))
    {
        for b in &p.layout().buttons {
            if !b.assignment_allowed(p) {
                continue;
            }
            let Some(route) = inputs::route(p, b).filter(|r| r.local()) else {
                continue;
            };
            let eight = route == Route::Stick(true);
            let mut lib = Library::default();
            let set = lib.products.entry(p.model).or_default();
            set.entries.get_mut("Default").unwrap()[0].insert(b.id.clone(), Assignment::default());
            let mut plan = Automatic::default();
            assert!(selected_rules(p, &lib, eight, Some(&plan)).0.is_empty());
            plan.record(p, &lib, eight, &[&b.id])?;
            let (rules, errors, defaults) = selected_rules(p, &lib, eight, Some(&plan));
            assert!(errors.is_empty(), "{} · {errors:?}", b.id);
            assert_eq!(
                rules.len(),
                defaults.count_ones() as usize + 1,
                "{} {}",
                p.name,
                b.id
            );
            let mask = u32::MAX >> (32 - rules.len());
            let ctl = Control::automatic(mask);
            ctl.select_auto(replacement::wheel_mask(&rules), Some(false));
            Selection::new(&rules, mask, &ctl, eight)?;
            ctl.activate_auto();
            assert_eq!(ctl.armed.load(Ordering::Acquire), 0);
            ctl.isolated.store(true, Ordering::Release);
            ctl.activate_auto();
            assert_eq!(ctl.armed.load(Ordering::Acquire), mask);
            models.insert(p.model);
            count += 1;
        }
    }
    assert_eq!((count, models.len()), (287, 52));
    Ok(())
}

#[test]
fn stand_lighting_button_has_one_remap_and_no_implicit_default_action() -> Result<()> {
    for pid in [0x0f59, 0x0f5c] {
        let p = &PRODUCTS[&pid];
        assert!(p.tabs().contains(&"Customize"));
        let buttons = &p.layout().buttons;
        let [tap, hold] = buttons.as_slice() else {
            panic!("Unexpected stand controls")
        };
        assert!(tap.assignment_allowed(p));
        assert_eq!(inputs::route(p, tap), Some(Route::Special(0x5c)));
        assert_eq!(reports::code(p.model, &tap.id), Some(0x5c));
        assert!(!hold.assignment_allowed(p));
        assert_eq!(inputs::route(p, hold), None);
        assert_eq!(reports::code(p.model, &hold.id), None);

        // Neither an untouched profile nor an imported assignment can arm
        // the listener. The two middleware defaults share this single input.
        let mut lib = Library::default();
        lib.products.entry(p.model).or_default();
        assert!(rules(p, &lib, false).0.is_empty());
        let mut plan = Automatic::default();
        for button in buttons {
            lib.products
                .get_mut(&p.model)
                .unwrap()
                .entries
                .get_mut("Default")
                .unwrap()[0]
                .insert(
                    button.id.clone(),
                    Assignment {
                        binding: Binding {
                            value: 104,
                            ..Default::default()
                        },
                        name: None,
                    },
                );
        }
        assert!(selected_rules(p, &lib, false, Some(&plan)).0.is_empty());
        plan.record(p, &lib, false, &[&tap.id])?;
        let (rules, _, _) = selected_rules(p, &lib, false, Some(&plan));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].trigger, Trigger::Special(0x5c));
        for len in [16, 22, 48] {
            let state = Control::automatic(1);
            state.select_auto(0, None);
            state.isolated.store(true, Ordering::Release);
            state.activate_auto();
            let mut gates = [Gate::default()];
            let log = Log::default();
            {
                let mut player = Player::new(&log, 1);
                let start = Instant::now();
                // Tap, hold with repeated snapshots across the middleware
                // threshold, then disconnect while pressed a third time.
                for (ms, down) in [
                    (0, true),
                    (60, false),
                    (110, true),
                    (3109, true),
                    (3110, true),
                    (3510, true),
                    (4010, false),
                    (4100, true),
                ] {
                    let mut report = [0; 48];
                    report[0] = 4;
                    report[len - 1] = if down { 0x5c } else { 0 };
                    dispatch(
                        &rules,
                        &mut gates,
                        &state,
                        Some(&mut player),
                        Signal::Special,
                        Sample::Keys(reports::decode(&report[..len]).unwrap()),
                    )?;
                    player.tick(0, &rules[0].program, start + Duration::from_millis(ms))?;
                }
                assert_eq!(log.0.borrow().len(), 5);
            }
            assert_eq!(*log.0.borrow(), [(104, true), (104, false)].repeat(3));
        }
    }
    Ok(())
}

#[test]
fn legacy_mouse_dpi_buttons_have_distinct_local_press_and_release_events() -> Result<()> {
    for pid in [0x005c, 0x0046] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let mut plan = Automatic::default();
        // A linked F13 action and a separate Ctrl+F20 shortcut.
        for (id, key, mods) in [("DKM_M_01", 104, 0), ("DKM_M_02", 111, 1)] {
            let b = p.layout().buttons.iter().find(|b| b.id == id).unwrap();
            assert!(b.assignment_allowed(p));
            assert!(crate::catalog::buttons::physical(p, id, &b.view).is_none());
            lib.products
                .entry(p.model)
                .or_default()
                .entries
                .get_mut("Default")
                .unwrap()[0]
                .insert(
                    id.into(),
                    Assignment {
                        binding: Binding {
                            value: key,
                            mods,
                            ..Default::default()
                        },
                        name: None,
                    },
                );
            plan.record(p, &lib, false, &[id])?;
        }
        let (rules, errors, _) = selected_rules(p, &lib, false, Some(&plan));
        assert!(errors.is_empty() && rules.len() == 2);
        let state = Control::automatic(3);
        state.select_auto(0, None);
        let selection = Selection::new(&rules, 3, &state, false)?;
        assert!(selection.mode.is_some() && selection.wheel.is_none());
        state.isolated.store(true, Ordering::Release);
        state.activate_auto();
        let log = Log::default();
        let mut player = Player::new(&log, rules.len());
        let mut gates = [Gate::default(), Gate::default()];
        let desc = [
            5, 1, 9, 0, 0xa1, 1, 0x85, 4, 9, 3, 0x75, 8, 0x95, 7, 0x81, 0, 0xc0,
        ];
        let layout = reports::MouseKeys::layout(pid, &desc).unwrap();
        for (a, b) in [(0x20, 0), (0x20, 0x21), (0x21, 0), (0x21, 0), (0, 0)] {
            let mut report = [0; if cfg!(windows) { 16 } else { 8 }];
            report[..3].copy_from_slice(&[4, a, b]);
            dispatch(
                &rules,
                &mut gates,
                &state,
                Some(&mut player),
                Signal::Special,
                Sample::Keys(layout.decode(&report).unwrap()),
            )?;
        }
        assert_eq!(
            *log.0.borrow(),
            [
                (104, true),
                (224, true),
                (111, true),
                (104, false),
                (111, false),
                (224, false)
            ]
        );
    }
    Ok(())
}

#[test]
fn switchblade_keys_are_local_and_do_not_enter_a_device_mode() -> Result<()> {
    for pid in [0x0114, 0x0116] {
        let p = &PRODUCTS[&pid];
        assert_eq!(p.layout().buttons.len(), 10);
        assert!(inputs::mode_tx(pid).is_none());
        for i in [-1, 0, 1, 2, 3] {
            assert_eq!(reports::input_interface(pid, i), i == 1);
        }
        for (index, key) in p.layout().buttons.iter().enumerate() {
            let mut lib = Library::default();
            lib.products
                .entry(p.model)
                .or_default()
                .entries
                .get_mut("Default")
                .unwrap()[0]
                .insert(
                    key.id.clone(),
                    Assignment {
                        binding: Binding {
                            value: 4,
                            ..Default::default()
                        },
                        name: None,
                    },
                );
            let mut plan = Automatic::default();
            plan.record(p, &lib, false, &[&key.id])?;
            let (rules, errors, _) = selected_rules(p, &lib, false, Some(&plan));
            let code = 0x50 + index as u8;
            assert!(errors.is_empty() && rules.len() == 1);
            assert_eq!(rules[0].trigger, Trigger::Dynamic(code));
            assert!(key.accepts_macro(p, false));
            let state = Control::automatic(1);
            state.select_auto(0, None);
            let capture = Selection::new(&rules, 1, &state, false)?;
            assert!(capture.mode.is_none() && capture.wheel.is_none());
            state.isolated.store(true, Ordering::Release);
            state.activate_auto();
            let mut gates = [Gate::default()];
            let log = Log::default();
            let mut player = Player::new(&log, 1);
            let mut sample = |signal, event| {
                dispatch(&rules, &mut gates, &state, Some(&mut player), signal, event)
            };
            sample(Signal::Consumer, Sample::Media(-1))?;
            sample(Signal::Consumer, Sample::Media(0))?;
            assert!(log.0.borrow().is_empty());
            let mut release = [0; 16];
            release[0] = 4;
            let mut press = release;
            press[1] = code;
            for len in [8, 16] {
                for report in [&press, &press, &release] {
                    sample(
                        Signal::Special,
                        Sample::Keys(
                            listener::key_report(listener::DYNAMIC, &report[..len]).unwrap(),
                        ),
                    )?;
                }
            }
            assert_eq!(
                *log.0.borrow(),
                [(4, true), (4, false), (4, true), (4, false)]
            );
            let mut session = wheel_session(rules);
            session.model = p.model;
            session.checked = 1;
            assert!(!session.needs_mode());
        }
    }
    Ok(())
}

#[test]
fn automatic_playback_delivers_the_first_press_and_release_only_after_isolation() -> Result<()> {
    let p = &PRODUCTS[&0x22b];
    let mut lib = Library::default();
    let layer = &mut lib
        .products
        .entry(p.model)
        .or_default()
        .entries
        .get_mut("Default")
        .unwrap()[0];
    for id in ["KEY_1", "KEY_2"] {
        layer.insert(
            id.into(),
            Assignment {
                binding: Binding {
                    value: 4,
                    ..Default::default()
                },
                name: None,
            },
        );
    }
    let mut plan = Automatic::default();
    plan.record(p, &lib, false, &["KEY_2"])?;
    let (rules, _, _) = selected_rules(p, &lib, false, Some(&plan));
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].trigger, Trigger::Keypad(1));
    let state = Control::automatic(1);
    state.select_auto(0, None);
    let mut gates = [Gate::default()];
    let log = Log::default();
    let mut player = Player::new(&log, 1);
    let mut press = |k, down| {
        dispatch(
            &rules,
            &mut gates,
            &state,
            Some(&mut player),
            Signal::Keypad,
            Sample::Button(k, down),
        )
    };
    press(1, true)?;
    assert!(log.0.borrow().is_empty());
    state.isolated.store(true, Ordering::Release);
    state.activate_auto();
    press(0, true)?;
    press(1, true)?;
    press(1, true)?;
    press(1, false)?;
    assert_eq!(*log.0.borrow(), [(4, true), (4, false)]);
    state.cancel.store(true, Ordering::Release);
    press(1, true)?;
    assert_eq!(log.0.borrow().len(), 2);
    Ok(())
}

#[test]
fn automatic_playback_rechecks_each_action_and_never_enables_an_import_as_a_group() -> Result<()> {
    let p = &PRODUCTS[&0x22b];
    let mut lib = Library::default();
    lib.macros.push(Sequence {
        name: "First".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    });
    let set = lib.products.entry(p.model).or_default();
    let keys = &mut set.entries.get_mut("Default").unwrap()[0];
    keys.insert(
        "KEY_1".into(),
        Assignment {
            binding: Binding::new(ActionKind::MacroRepeat),
            name: Some("First".into()),
        },
    );
    keys.insert("KEY_2".into(), Assignment::default());
    set.copy_active("Other".into(), false);
    set.selected = "Default".into();
    let mut plan = Automatic::default();
    plan.record(p, &lib, false, &["KEY_1"])?;
    plan.record(p, &lib, false, &["KEY_2"])?;
    let count = |lib: &Library, plan: &Automatic| selected_rules(p, lib, false, Some(plan)).0.len();
    assert_eq!(count(&lib, &plan), 2);
    lib.products.get_mut(&p.model).unwrap().selected = "Other".into();
    // An editor selection is not an activation. Explicitly selecting the
    // other profile cannot grant its copied actions any permissions.
    assert_eq!(count(&lib, &plan), 2);
    plan.select("Other");
    assert_eq!(count(&lib, &plan), 0);
    lib.products.get_mut(&p.model).unwrap().selected = "Default".into();
    plan.select("Default");
    lib.macros[0].steps = vec![Step::Down(5), Step::Up(5)];
    assert_eq!(count(&lib, &plan), 1);
    plan.record(p, &lib, false, &["KEY_1"])?;
    assert_eq!(count(&lib, &plan), 2);
    plan.forget("Default", &["KEY_2"]);
    assert_eq!(count(&lib, &plan), 1);
    lib.products
        .get_mut(&p.model)
        .unwrap()
        .entries
        .get_mut("Default")
        .unwrap()[0]
        .remove("KEY_1");
    plan.record(p, &lib, false, &["KEY_1"])?;
    assert!(plan.empty());
    Ok(())
}

#[test]
fn automatic_keypad_uses_the_last_explicit_selection_after_a_preview_and_reload() -> Result<()> {
    let p = &PRODUCTS[&0x022b];
    let mut lib = Library::default();
    let mut plan = Automatic::default();
    for (name, key) in [("Review", 5), ("Default", 4)] {
        let set = lib.products.entry(p.model).or_default();
        set.selected = name.into();
        set.entries.entry(name.into()).or_default()[0].insert(
            "KEY_1".into(),
            Assignment {
                binding: Binding {
                    value: key,
                    ..Default::default()
                },
                name: None,
            },
        );
        plan.record(p, &lib, false, &["KEY_1"])?;
    }
    lib.products.get_mut(&p.model).unwrap().selected = "Review".into();
    let mut lib: Library = serde_json::from_slice(&serde_json::to_vec(&lib)?)?;
    let mut plan: Automatic = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
    let check = |lib: &Library, plan: &Automatic, expected: Option<u8>| {
        let (rules, warnings, defaults) = selected_rules(p, lib, false, Some(plan));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(defaults, 0);
        assert_eq!(rules.len(), usize::from(expected.is_some()));
        if let Some(key) = expected {
            assert_eq!(rules[0].trigger, Trigger::Keypad(0));
            assert_eq!(rules[0].program.standard(), &Program::Chord(vec![key]));
        }
    };
    check(&lib, &plan, Some(4));
    assert_eq!(
        playback_rules(p, &lib, false).0[0].program.standard(),
        &Program::Chord(vec![5])
    );
    plan.paused = true;
    plan.select("Review");
    check(&lib, &plan, None);
    plan.paused = false;
    check(&lib, &plan, Some(5));
    plan.select("Default");
    let original = plan.clone();
    lib.products
        .get_mut(&p.model)
        .unwrap()
        .entries
        .get_mut("Default")
        .unwrap()[0]
        .get_mut("KEY_1")
        .unwrap()
        .binding
        .value = 6;
    check(&lib, &plan, None);
    plan.forget("Default", &["KEY_1"]);
    assert!(!original.same_approval(&plan));
    assert!(!plan.requested(&lib.products[&p.model]));
    check(&lib, &plan, None);
    plan.select("Review");
    plan.follow("Review", None);
    check(&lib, &plan, None);
    Ok(())
}

#[test]
fn automatic_playback_waits_for_a_wheel_source_and_cannot_arm_after_cancellation() {
    let ctl = Control::automatic(3);
    ctl.select_auto(3, None);
    assert!(ctl.identifying.load(Ordering::Acquire));
    assert_eq!(ctl.replace.load(Ordering::Acquire), 0);
    ctl.select_auto(3, Some(true));
    assert!(!ctl.identifying.load(Ordering::Acquire));
    assert_eq!(ctl.media.load(Ordering::Acquire), 3);
    assert_eq!(ctl.pulses.load(Ordering::Acquire), 0);
    ctl.isolated.store(true, Ordering::Release);
    ctl.cancel.store(true, Ordering::Release);
    ctl.activate_auto();
    assert_eq!(ctl.armed.load(Ordering::Acquire), 0);
}

#[test]
fn a_second_interface_cannot_double_fire_a_tested_input() {
    let mut gate = Gate::default();
    assert!(!gate.edge(Signal::Special, false));
    assert!(gate.edge(Signal::Consumer, true));
    assert!(!gate.edge(Signal::Wheel, true));
    assert!(!gate.edge(Signal::Consumer, true));
    assert!(gate.edge(Signal::Consumer, false));
    assert!(!gate.edge(Signal::Consumer, false));
    let mut pulses = Gate::default();
    for _ in 0..3 {
        assert!(pulses.edge(Signal::Wheel, true));
    }
    assert!(!pulses.edge(Signal::Consumer, true));
}

#[test]
fn enabling_is_limited_to_tested_keys_and_expires_on_profile_edits() {
    let mut lib = Library::default();
    let model = 0x28d;
    let set = lib.products.entry(model).or_default();
    let mut session = Session {
        approval: None,
        model,
        name: set.selected.clone(),
        assignments: Default::default(),
        bank: None,
        switches: None,
        macros: vec![],
        rules: vec![],
        eight: false,
        checked: 3,
        travel: 0,
        defaults: 0,
        keep_native: true,
        checked_native: false,
        state: Default::default(),
        worker: None,
    };
    assert!(session.current(&lib));
    session.enable(3);
    assert_eq!(session.armed(), 0);
    session.state.seen.store(1, Ordering::Release);
    session.enable(3);
    assert_eq!(session.armed(), 0);
    session.checked = 1;
    session.enable(1);
    assert_eq!(session.armed(), 1);
    session.state.seen.store(3, Ordering::Release);
    session.enable(3);
    assert_eq!(session.armed(), 1);
    lib.products
        .get_mut(&model)
        .unwrap()
        .copy_active("Game".into(), false);
    assert!(!session.current(&lib));
}

#[derive(Default)]
pub(super) struct Log(pub(super) RefCell<Vec<(u8, bool)>>);
impl player::Sink for &Log {
    fn send(&mut self, key: player::Key, down: bool) -> Result<()> {
        let player::Key::Keyboard(key) = key else {
            panic!("Unexpected non-keyboard event")
        };
        self.0.borrow_mut().push((key, down));
        Ok(())
    }
}

#[test]
fn overlapping_shortcuts_release_shared_modifiers_only_once() -> Result<()> {
    let chord = |key| {
        Program::compile(
            &Assignment {
                binding: Binding {
                    mods: 1,
                    value: key,
                    ..Default::default()
                },
                name: None,
            },
            &[],
        )
    };
    let log = Log::default();
    {
        let mut player = Player::new(&log, 2);
        player.event(0, &chord(4)?, true)?;
        player.event(1, &chord(5)?, true)?;
        player.event(0, &chord(4)?, false)?;
        assert_eq!(
            *log.0.borrow(),
            [(224, true), (4, true), (5, true), (4, false)]
        );
    }
    assert_eq!(log.0.borrow()[4..], [(5, false), (224, false)]);
    Ok(())
}

#[test]
fn keyboard_macros_are_balanced_cancellable_and_never_run_programs() -> Result<()> {
    let binding = |kind| Assignment {
        binding: Binding::new(kind),
        name: Some("macro".into()),
    };
    let seq = |steps| Sequence {
        name: "macro".into(),
        steps,
    };
    for bad in [
        Step::RunCommand("example".into()),
        Step::Down(4),
        Step::Up(4),
        Step::Buttons(1),
    ] {
        assert!(Program::compile(&binding(ActionKind::MacroRepeat), &[seq(vec![bad])]).is_err());
    }
    let start = Instant::now();
    for kind in [
        ActionKind::MacroHeld,
        ActionKind::MacroToggle,
        ActionKind::MacroRepeat,
    ] {
        let log = Log::default();
        let mut player = Player::new(&log, 1);
        let program = Program::compile(
            &binding(kind),
            &[seq(vec![Step::Down(4), Step::Delay(200), Step::Up(4)])],
        )?;
        player.event(0, &program, true)?;
        player.tick(0, &program, start)?;
        player.tick(0, &program, start + Duration::from_millis(100))?;
        assert_eq!(*log.0.borrow(), [(4, true)]);
        player.event(0, &program, false)?;
        if kind == ActionKind::MacroToggle {
            player.event(0, &program, true)?;
        }
        if kind == ActionKind::MacroRepeat {
            player.tick(0, &program, start + Duration::from_millis(210))?;
        }
        assert_eq!(*log.0.borrow(), [(4, true), (4, false)]);
        player.tick(0, &program, start + Duration::from_secs(1))?;
        assert_eq!(log.0.borrow().len(), 2);
    }
    Ok(())
}

#[test]
fn test_mode_requires_a_release_and_never_generates_output() -> Result<()> {
    let rules = [
        Rule {
            trigger: Trigger::Special(37),
            input: "M6",
            caption: Caption::Default(None),
            program: Program::Chord(vec![4]),
        },
        Rule {
            trigger: Trigger::Volume {
                up: true,
                increment: true,
            },
            input: "Volume",
            caption: Caption::Default(None),
            program: Program::Chord(vec![5]),
        },
    ];
    let mut gates = [Gate::default(), Gate::default()];
    let ctl = Control::default();
    let log = Log::default();
    let mut player = Player::new(&log, 2);
    let mut sample =
        |kind, event| dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, event);
    sample(Signal::Special, Sample::Keys(&[37]))?;
    assert_eq!(ctl.seen.load(Ordering::Acquire), 0);
    sample(Signal::Special, Sample::Keys(&[]))?;
    sample(Signal::Wheel, Sample::Pulse(1))?;
    assert_eq!(ctl.seen.load(Ordering::Acquire), 3);
    assert!(log.0.borrow().is_empty());
    ctl.armed.store(2, Ordering::Release);
    sample(Signal::Special, Sample::Keys(&[37]))?;
    sample(Signal::Wheel, Sample::Pulse(1))?;
    sample(Signal::Consumer, Sample::Media(1))?;
    ctl.cancel.store(true, Ordering::Release);
    sample(Signal::Wheel, Sample::Pulse(1))?;
    assert_eq!(*log.0.borrow(), [(5, true), (5, false)]);
    Ok(())
}

fn wheel_session(rules: Vec<Rule>) -> Session {
    let mut s = Session {
        approval: None,
        model: 0,
        name: String::new(),
        assignments: Default::default(),
        bank: None,
        switches: None,
        macros: vec![],
        rules,
        eight: false,
        checked: 0,
        travel: 0,
        defaults: 0,
        keep_native: false,
        checked_native: false,
        state: Default::default(),
        worker: None,
    };
    s.checked = s.wheels();
    s
}

#[test]
fn special_indicator_requires_the_current_armed_control_and_a_running_player() {
    for (model, ids) in [
        (0x005c, ["DKM_M_01", "DKM_M_02"]),
        (0x0046, ["DKM_M_04", "DKM_M_03"]),
        (0x0228, ["DKM_KBMK_01", "DKM_KBMK_04"]),
    ] {
        let p = &PRODUCTS[&model];
        let mut lib = Library::default();
        let set = lib.products.entry(model).or_default();
        for id in ids {
            set.entries.get_mut(&set.selected).unwrap()[0].insert(
                id.into(),
                Assignment {
                    binding: Binding {
                        mods: 1,
                        value: 0x6f, // Ctrl+F20
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
        }
        let (rules, errors) = rules(p, &lib, false);
        assert!(errors.is_empty() && rules.len() == 2);
        let set = &lib.products[&model];
        let mut s = wheel_session(rules);
        s.model = model;
        s.name.clone_from(&set.selected);
        s.assignments.clone_from(&set.entries[&set.selected]);
        let ctl = s.state.clone();
        s.worker = Some(thread::spawn(move || {
            while !ctl.cancel.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        }));
        s.state.armed.store(1, Ordering::Release);
        assert!(!s.playing_special(&lib, ids[0], false));
        s.state.playing.store(true, Ordering::Release);
        assert!(s.playing_special(&lib, ids[0], false));
        assert!(!s.playing_special(&lib, ids[0], true));
        assert!(!s.playing_special(&lib, ids[1], false));
        s.state.armed.store(2, Ordering::Release);
        assert!(s.playing_special(&lib, ids[1], false));
        assert!(!s.playing_special(&lib, ids[0], false));
        let before = lib.clone();
        lib.products
            .get_mut(&model)
            .unwrap()
            .entries
            .get_mut(&s.name)
            .unwrap()[0]
            .remove(ids[1]);
        assert!(!s.playing_special(&lib, ids[1], false));
        s.stop().unwrap();
        assert!(!s.playing_special(&before, ids[1], false));
    }
}

#[test]
fn only_a_clean_automatic_desktop_interruption_can_resume() {
    let interrupted = || Err(anyhow::Error::new(DesktopChanged));
    let wrapped = || interrupted().context("Could not isolate the selected keypad inputs");
    assert!(finish_playback(true, interrupted(), Ok(()), Ok(())).is_ok());
    assert!(finish_playback(true, wrapped(), Ok(()), Ok(())).is_ok());
    assert!(finish_playback(false, interrupted(), Ok(()), Ok(())).is_err());
    let text = anyhow::Error::msg(DesktopChanged.to_string());
    assert!(finish_playback(true, Err(text), Ok(()), Ok(())).is_err());
    for (keys, filter) in [(false, true), (true, false), (true, true)] {
        let released = keys.then(|| anyhow::anyhow!("Key release failed"));
        let restored = filter.then(|| anyhow::anyhow!("Mode restoration failed"));
        let e = finish_playback(
            true,
            wrapped(),
            released.map_or(Ok(()), Err),
            restored.map_or(Ok(()), Err),
        )
        .unwrap_err();
        let message = format!("{e:#}");
        assert!(message.contains(&DesktopChanged.to_string()));
        assert_eq!(message.contains("Key release failed"), keys);
        assert_eq!(message.contains("Mode restoration failed"), filter);
        assert_eq!(message.contains("Reconnect the device"), filter);
    }
}

#[test]
fn tartarus_v2_live_read_exception_is_limited_to_windows_and_the_verified_model() {
    let mut session = wheel_session(vec![Rule {
        input: "Key 01",
        caption: Caption::Default(None),
        trigger: Trigger::Keypad(0),
        program: Program::Disabled,
    }]);
    session.checked = 1;
    assert!(!session.blocks_inspect());
    session.test_replacement();
    for pid in [0x022b, 0x0244, 0x02eb, 0x0053] {
        session.model = pid;
        assert!(session.needs_mode());
        assert_eq!(session.blocks_inspect(), !cfg!(windows) || pid != 0x022b);
    }
}

#[test]
fn manual_wheel_tests_never_fire_from_passive_copies() -> Result<()> {
    let mut models = 0;
    let mut reversed = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && inputs::mode_tx(p.pid).is_some())
    {
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        for b in &p.layout().buttons {
            if matches!(inputs::route(p, b), Some(Route::Volume(_))) {
                set.entries.get_mut(&set.selected).unwrap()[0]
                    .insert(b.id.clone(), Assignment::default());
            }
        }
        let (mut actions, warnings) = rules(p, &lib, false);
        if actions.is_empty() {
            continue;
        }
        assert!(warnings.is_empty());
        assert_eq!(actions.len(), 2);
        assert_eq!(p.family, "Keyboard");
        models += 1;
        for (i, r) in actions.iter_mut().enumerate() {
            r.program = Program::Chord(vec![4 + i as u8]);
        }
        for media in [false, true] {
            for selected in [1, 2, 3] {
                let mut s = wheel_session(actions.clone());
                s.checked = selected;
                assert!(!s.keep_native);
                let ctl = &s.state;
                let mut gates = [Gate::default(), Gate::default()];
                let log = Log::default();
                let mut player = Player::new(&log, 2);
                let mut feed = |kind, sample| {
                    dispatch(&s.rules, &mut gates, ctl, Some(&mut player), kind, sample)
                };
                for step in [1, -1] {
                    if media {
                        feed(Signal::Consumer, Sample::Media(step))?;
                        feed(Signal::Consumer, Sample::Media(0))?;
                    } else {
                        feed(Signal::Wheel, Sample::Pulse(step))?;
                    }
                }
                assert_eq!(s.seen(), 3);
                s.enable(selected);
                assert_eq!(s.armed(), 0);
                s.test_replacement();
                let plan = Plan::new(&s.rules, selected, ctl)?;
                assert_eq!(plan.media, media);
                if media && selected == 3 && plan.convert(1) < 0 {
                    reversed += 1;
                }
                assert_eq!(s.replacing(), selected);
                // A stale pre-grab pulse cannot complete the second test.
                feed(Signal::Replaced, Sample::Pulse(1))?;
                assert_eq!(s.verified(), 0);
                for (i, rule) in actions.iter().enumerate() {
                    let Trigger::Volume { up, increment } = rule.trigger else {
                        unreachable!()
                    };
                    let raw = if up { 1 } else { -1 };
                    assert_eq!(plan.convert(raw), if increment { 1 } else { -1 });
                    assert_eq!(plan.takes(raw), selected & (1 << i) != 0);
                }
                // The listener resets all gates at the isolation boundary.
                let mut isolated = [Gate::default(), Gate::default()];
                ctl.isolated.store(true, Ordering::Release);
                let mut verified = |kind, sample| {
                    dispatch(
                        &s.rules,
                        &mut isolated,
                        ctl,
                        Some(&mut player),
                        kind,
                        sample,
                    )
                };
                for delta in [1, -1] {
                    verified(Signal::Replaced, Sample::Pulse(delta))?;
                    if s.verified() != selected {
                        s.enable(selected);
                        assert_eq!(s.armed(), 0);
                    }
                }
                assert!(log.0.borrow().is_empty());
                assert_eq!(s.verified(), selected);
                s.enable(selected);
                assert_eq!(s.armed(), selected);
                for delta in [1, -1] {
                    verified(Signal::Wheel, Sample::Pulse(delta))?;
                    verified(Signal::Consumer, Sample::Media(delta))?;
                    verified(Signal::Consumer, Sample::Media(0))?;
                }
                assert!(log.0.borrow().is_empty());
                let mut expected = Vec::new();
                for (i, rule) in actions.iter().enumerate() {
                    let Trigger::Volume { up, .. } = rule.trigger else {
                        unreachable!()
                    };
                    verified(Signal::Replaced, Sample::Pulse(if up { 1 } else { -1 }))?;
                    if selected & (1 << i) != 0 {
                        let key = 4 + i as u8;
                        expected.extend([(key, true), (key, false)]);
                    }
                }
                assert_eq!(*log.0.borrow(), expected);
            }
        }
    }
    assert_eq!((models, reversed), (27, 5));
    Ok(())
}

#[test]
fn ambiguous_reports_refuse_replacement_and_additive_playback_needs_explicit_opt_in() {
    let mut s = wheel_session(vec![Rule {
        input: "Turn",
        caption: Caption::Default(None),
        trigger: Trigger::Volume {
            up: true,
            increment: false,
        },
        program: Program::Chord(vec![4]),
    }]);
    s.state.seen.store(1, Ordering::Release);
    s.state.pulses.store(1, Ordering::Release);
    s.state.media.store(1, Ordering::Release);
    assert!(Plan::new(&s.rules, 1, &s.state).is_err());
    s.enable(1);
    assert_eq!(s.armed(), 0);
    s.keep_native = true;
    s.test_replacement();
    assert_eq!(s.replacing(), 0);
    s.enable(1);
    assert_eq!(s.armed(), 1);
}

fn stick_sample(id: &str, eight: bool) -> Sample<'static> {
    let axis = |positive: &str, negative: &str| -> [u8; 2] {
        (if id.contains(positive) {
            24576_i16
        } else if id.contains(negative) {
            -24576
        } else {
            0
        })
        .to_be_bytes()
    };
    let [xh, xl] = axis("RIGHT", "LEFT");
    let [yh, yl] = axis("UP", "DOWN");
    Sample::Dirs(stick::decode_all(&[11, 0xfb, xh, xl, 0xfc, yh, yl, 0], eight).unwrap())
}

#[test]
fn manual_special_key_and_stick_tests_require_a_complete_vendor_cycle() -> Result<()> {
    use crate::input_mode::Mode;
    let (mut keys, mut directions) = (0, 0);
    for p in PRODUCTS
        .values()
        .filter(|p| p.pid == p.model && inputs::mode_tx(p.pid).is_some())
    {
        for b in &p.layout().buttons {
            let mut packet = [0u8; 22];
            packet[0] = 4;
            let (eight, mode, signal, press, release) = match inputs::route(p, b) {
                Some(Route::Special(_)) => {
                    keys += 1;
                    packet[1] = reports::code(p.model, &b.id).unwrap();
                    (
                        false,
                        Mode::Buttons {
                            special: true,
                            media_wheel: false,
                        },
                        Signal::Special,
                        Sample::Keys(reports::decode(&packet).unwrap()),
                        Sample::Keys(&[0; 21]),
                    )
                }
                Some(Route::Stick(eight)) => {
                    directions += 1;
                    (
                        eight,
                        Mode::Stick { eight },
                        Signal::Stick,
                        stick_sample(&b.id, eight),
                        stick_sample("", eight),
                    )
                }
                _ => continue,
            };
            let mut lib = Library::default();
            let set = lib.products.entry(p.model).or_default();
            set.entries.get_mut(&set.selected).unwrap()[0]
                .insert(b.id.clone(), Assignment::default());
            let (mut actions, warnings) = rules(p, &lib, eight);
            assert_eq!(actions.len(), 1, "{} {warnings:?}", b.id);
            actions[0].program = Program::Chord(vec![4]);
            let mut s = wheel_session(actions);
            s.checked = 1;
            s.eight = eight;
            assert!(s.ready_to_test());
            s.test_replacement();
            let selection = Selection::new(&s.rules, s.replacing(), &s.state, eight)?;
            assert_eq!(selection.mode, Some(mode));
            assert!(selection.wheel.is_none());
            let mut gates = [Gate::default()];
            let log = Log::default();
            let mut player = Player::new(&log, 1);
            let mut feed = |signal, sample| {
                dispatch(
                    &s.rules,
                    &mut gates,
                    &s.state,
                    Some(&mut player),
                    signal,
                    sample,
                )
            };
            feed(signal, press)?;
            feed(signal, release)?;
            assert_eq!(s.verified(), 0);
            s.state.isolated.store(true, Ordering::Release);
            feed(signal, release)?;
            feed(signal, press)?;
            feed(signal, press)?;
            assert_eq!(s.verified(), 0);
            s.enable(1);
            assert_eq!(s.armed(), 0);
            feed(signal, release)?;
            assert_eq!(s.verified(), 1);
            // A vendor report alone cannot prove another program didn't
            // still act on the same physical button.
            assert!(!s.ready_to_enable());
            s.checked_native = true;
            feed(signal, press)?;
            assert!(!s.ready_to_enable());
            feed(signal, release)?;
            assert!(s.ready_to_enable());
            s.enable(1);
            assert_eq!(s.armed(), 1);
            assert!(log.0.borrow().is_empty());
            feed(signal, press)?;
            feed(signal, press)?;
            feed(signal, release)?;
            feed(signal, release)?;
            assert_eq!(*log.0.borrow(), [(4, true), (4, false)]);
        }
    }
    assert_eq!((keys, directions), (102, 12));
    Ok(())
}

#[test]
fn keyboard_wheel_preflight_is_independent_of_approved_keys_across_the_catalog() -> Result<()> {
    let mut models = std::collections::BTreeSet::new();
    for p in PRODUCTS
        .values()
        .filter(|p| p.family == "Keyboard" && supported(p.pid))
    {
        let Some(wheel) = inputs::volume_wheel(p) else {
            continue;
        };
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        let layer = &mut set.entries.get_mut("Default").unwrap()[0];
        let mut ids = wheel.to_vec();
        ids.extend(
            p.layout()
                .buttons
                .iter()
                .filter(|b| {
                    b.assignment_allowed(p)
                        && matches!(inputs::route(p, b), Some(Route::Special(_)))
                })
                .map(|b| b.id.as_str()),
        );
        for &id in &ids {
            layer.insert(
                id.into(),
                Assignment {
                    binding: Binding {
                        mods: 1,
                        value: 0x6f,
                        ..Binding::new(ActionKind::Shortcut)
                    },
                    name: None,
                },
            );
        }
        let mut plan = Automatic::default();
        plan.record(p, &lib, false, &ids)?;
        let (rules, warnings, _) = selected_rules(p, &lib, false, Some(&plan));
        assert!(warnings.is_empty(), "{:04X} {warnings:?}", p.pid);
        assert_eq!(rules.len(), ids.len(), "{:04X}", p.pid);
        let mask = u32::MAX >> (32 - rules.len());
        let turns = replacement::wheel_mask(&rules);
        assert_eq!(turns.count_ones(), 2);
        let ctl = Control::automatic(mask);
        let opened = ctl.open_inputs(
            p.pid,
            &rules,
            |_| Ok(Some("missing filter")),
            Ok,
            |_, _| None,
        );
        if turns == mask {
            let error = opened.unwrap_err().to_string();
            assert!(error.contains("missing filter"));
            assert!(rules.iter().all(|r| error.contains(r.input)));
            assert_eq!(ctl.armed.load(Ordering::Acquire), 0);
            continue;
        }
        models.insert(p.model);
        let keys = opened?;
        assert!(keys.iter().all(|t| matches!(t, Trigger::Special(_))));
        assert_eq!(ctl.inactive.get().unwrap(), &[(turns, "missing filter")]);
        ctl.select_auto(turns, None);
        assert!(!ctl.identifying.load(Ordering::Acquire));
        assert_eq!(ctl.replace.load(Ordering::Acquire), mask & !turns);
        let selection = Selection::new(&rules, ctl.available(), &ctl, false)?;
        assert!(selection.wheel.is_none());
        assert!(matches!(
            selection.mode,
            Some(crate::input_mode::Mode::Buttons {
                special: true,
                media_wheel: false
            })
        ));
        ctl.activate_auto();
        assert_eq!(ctl.armed.load(Ordering::Acquire), 0);
        ctl.isolated.store(true, Ordering::Release);
        ctl.activate_auto();
        assert_eq!(ctl.armed.load(Ordering::Acquire), mask & !turns);
        let mut gates: Vec<_> = rules.iter().map(|_| Gate::default()).collect();
        let log = Log::default();
        let mut player = Player::new(&log, rules.len());
        let mut send =
            |kind, sample| dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, sample);
        send(Signal::Wheel, Sample::Pulse(1))?;
        send(Signal::Consumer, Sample::Media(-1))?;
        assert!(log.0.borrow().is_empty());
        for (i, t) in keys.iter().enumerate() {
            let Trigger::Special(code) = t else {
                unreachable!()
            };
            send(Signal::Special, Sample::Keys(std::slice::from_ref(code)))?;
            send(Signal::Special, Sample::Keys(&[]))?;
            assert_eq!(
                &log.0.borrow()[4 * i..],
                &[(224, true), (111, true), (111, false), (224, false)]
            );
        }
        // Retry must use the same saved approvals and prove the wheel route again.
        assert_eq!(selected_rules(p, &lib, false, Some(&plan)).0, rules);
        let retry = Control::automatic(mask);
        let all = retry.open_inputs(p.pid, &rules, |_| Ok(None), Ok, |_, _| None)?;
        assert_eq!(all.len(), ids.len());
        retry.select_auto(turns, None);
        assert!(retry.identifying.load(Ordering::Acquire));
        assert_eq!(retry.armed.load(Ordering::Acquire), 0);
        retry.select_auto(turns, Some(true));
        assert_eq!(retry.replace.load(Ordering::Acquire), mask);
    }
    assert!([0x0228, 0x0295].iter().all(|id| models.contains(id)));
    Ok(())
}

#[test]
fn keyboard_preflight_rejects_ambiguous_routes_and_never_falls_back_to_native_keys() -> Result<()> {
    let rules = [
        Rule {
            input: "Mute",
            trigger: Trigger::Special(0x52),
            caption: Caption::Default(None),
            program: Program::Chord(vec![4]),
        },
        Rule {
            input: "Up",
            trigger: Trigger::Volume {
                up: true,
                increment: true,
            },
            caption: Caption::Default(None),
            program: Program::Chord(vec![5]),
        },
    ];
    for ctl in [Control::automatic(0), Control::automatic(3)] {
        let pid = if ctl.automatic == 0 { 0x0228 } else { 0x022b };
        assert_eq!(
            ctl.open_inputs(pid, &rules, |_| panic!(), Ok, |_, _| panic!())?
                .len(),
            2
        );
        assert!(ctl.inactive.get().is_none());
    }
    let ctl = Control::automatic(3);
    assert!(
        ctl.open_inputs(
            0x0228,
            &rules,
            |_| anyhow::bail!("ambiguous"),
            Ok,
            |_, _| None
        )
        .is_err()
    );
    assert!(ctl.inactive.get().is_none());
    assert_eq!(ctl.replace.load(Ordering::Acquire), 0);
    let blocked = ctl
        .open_inputs(
            0x0228,
            &rules,
            |_| Ok(Some("no filter")),
            Ok,
            |_, _| Some("no key report"),
        )
        .unwrap_err();
    for expected in ["Mute", "Up", "no filter", "no key report"] {
        assert!(blocked.to_string().contains(expected));
    }
    assert_eq!(ctl.armed.load(Ordering::Acquire), 0);
    let ctl = Control::automatic(3);
    ctl.open_inputs(
        0x0228,
        &rules,
        |_| Ok(None),
        Ok,
        |_, _| Some("no key report"),
    )?;
    assert_eq!(ctl.inactive.get().unwrap(), &[(1, "no key report")]);
    ctl.select_auto(2, Some(false));
    ctl.isolated.store(true, Ordering::Release);
    ctl.activate_auto();
    assert_eq!(ctl.armed.load(Ordering::Acquire), 2);
    let mut gates = [Gate::default(), Gate::default()];
    let log = Log::default();
    let mut player = Player::new(&log, 2);
    let mut send =
        |kind, sample| dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, sample);
    send(Signal::Consumer, Sample::Media(2))?;
    send(Signal::Special, Sample::Keys(&[0x52]))?;
    assert!(log.0.borrow().is_empty());
    send(Signal::Replaced, Sample::Pulse(1))?;
    assert_eq!(*log.0.borrow(), [(5, true), (5, false)]);
    Ok(())
}

#[test]
fn private_media_keys_wait_for_the_native_report_check_in_either_order() -> Result<()> {
    let rules = [Rule {
        input: "Mute",
        caption: Caption::Default(None),
        trigger: Trigger::Special(0x52),
        program: Program::Chord(vec![104]),
    }];
    for native_first in [false, true] {
        let ctl = Control::automatic(1);
        ctl.select_auto(0, None);
        ctl.isolated.store(true, Ordering::Release);
        ctl.activate_auto();
        let mut gates = [Gate::default()];
        let log = Log::default();
        let mut player = Player::new(&log, 1);
        let mut batch = |consumer| {
            check_media_first(
                |receive| {
                    if native_first {
                        receive(Signal::Consumer, Sample::Media(consumer))?;
                    }
                    receive(Signal::Special, Sample::Keys(&[0x52]))?;
                    receive(Signal::Special, Sample::Keys(&[]))?;
                    if !native_first {
                        receive(Signal::Consumer, Sample::Media(consumer))?;
                    }
                    Ok(())
                },
                |kind, sample| dispatch(&rules, &mut gates, &ctl, Some(&mut player), kind, sample),
            )
        };
        assert!(batch(2).unwrap_err().to_string().contains("Mute"));
        assert!(log.0.borrow().is_empty());
        batch(1)?;
        assert_eq!(*log.0.borrow(), [(104, true), (104, false)]);
    }
    Ok(())
}

#[test]
fn mute_and_wheel_share_one_mode_and_native_mute_can_never_arm_or_play() -> Result<()> {
    let mut s = wheel_session(vec![
        Rule {
            input: "Mute",
            caption: Caption::Default(None),
            trigger: Trigger::Special(0x52),
            program: Program::Chord(vec![4]),
        },
        Rule {
            input: "Up",
            caption: Caption::Default(None),
            trigger: Trigger::Volume {
                up: true,
                increment: true,
            },
            program: Program::Chord(vec![5]),
        },
    ]);
    s.checked = 3;
    assert!(!s.ready_to_test());
    let mut gates = [Gate::default(), Gate::default()];
    let log = Log::default();
    let mut player = Player::new(&log, 2);
    s.state.media.store(2, Ordering::Release);
    s.state.seen.store(2, Ordering::Release);
    let mut feed = |kind, sample| {
        dispatch(
            &s.rules,
            &mut gates,
            &s.state,
            Some(&mut player),
            kind,
            sample,
        )
    };
    assert!(s.ready_to_test());
    s.test_replacement();
    let selection = Selection::new(&s.rules, 3, &s.state, false)?;
    assert!(selection.wheel.unwrap().media);
    assert!(matches!(
        selection.mode,
        Some(crate::input_mode::Mode::Buttons { special: true, .. })
    ));
    s.state.isolated.store(true, Ordering::Release);
    assert!(feed(Signal::Consumer, Sample::Media(2)).is_err());
    assert_eq!(s.verified(), 0);
    // A separate run in which the device reports the private key only.
    feed(Signal::Special, Sample::Keys(&[0x52]))?;
    feed(Signal::Special, Sample::Keys(&[]))?;
    assert_eq!(s.verified(), 1);
    feed(Signal::Replaced, Sample::Pulse(1))?;
    s.checked_native = true;
    s.enable(3);
    assert_eq!(s.armed(), 3);
    assert!(feed(Signal::Consumer, Sample::Media(2)).is_err());
    assert!(log.0.borrow().is_empty());
    Ok(())
}

#[test]
fn stick_selection_and_alternate_directions_round_trip_per_profile() -> Result<()> {
    for pid in [0x22b, 0x244, 0x2eb] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let set = lib.products.entry(p.model).or_default();
        assert_eq!(inputs::stick_preference(p, set), None);
        set.entries.get_mut("Default").unwrap()[0]
            .insert("KEY_UP_LEFT_ARROW".into(), Assignment::default());
        assert_eq!(inputs::stick_preference(p, set), Some(true));
        inputs::set_stick_preference(set, true);
        set.copy_active("Other".into(), false);
        set.entries.get_mut("Other").unwrap()[0]
            .insert("KEY_UP_ARROW".into(), Assignment::default());
        inputs::set_stick_preference(set, false);
        let mut set: crate::product::Profiles = serde_json::from_slice(&serde_json::to_vec(set)?)?;
        for (name, eight, count) in [("Other", false, 4), ("Default", true, 8)] {
            set.selected = name.into();
            assert_eq!(inputs::stick_preference(p, &set), Some(eight));
            lib.products.insert(p.model, set.clone());
            let (selected, warnings, defaults) = playback_rules(p, &lib, eight);
            assert!(warnings.is_empty());
            assert_eq!(selected.len(), count);
            assert_eq!(defaults.count_ones() as usize, count - 1);
            assert_eq!(defaults & 1, 0);
        }
    }
    Ok(())
}

#[test]
fn all_legacy_pad_controls_fit_including_eight_directions() -> Result<()> {
    for pid in [0x22b, 0x244] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        for b in &p.layout().buttons {
            if matches!(inputs::route(p, b), Some(Route::Keypad(_))) || b.id == "KEY_UP_DPAD" {
                set.entries.get_mut("Default").unwrap()[0]
                    .insert(b.id.clone(), Assignment::default());
            }
        }
        let (r, warnings, defaults) = playback_rules(p, &lib, true);
        assert!(warnings.is_empty());
        assert_eq!((r.len(), defaults.count_ones()), (32, 7));
        assert_ne!(defaults & (1 << 31), 0);
        let selection = Selection::new(&r, u32::MAX, &Control::default(), true)?;
        assert!(selection.wheel.is_none());
        assert_eq!(
            selection.mode,
            Some(crate::input_mode::Mode::Stick { eight: true })
        );
    }
    Ok(())
}

#[test]
fn only_explicit_pod_source_mappings_emit_a_chord_and_click_counts_stay_independent() {
    let p = &PRODUCTS[&pod::PID];
    let mut lib = Library::default();
    assert!(playback_rules(p, &lib, false).0.is_empty());
    for (id, gesture, key) in [
        ("ControlPodSourceClick", pod::Gesture::Source, 104),
        (
            "ControlPodSourceDoubleClick",
            pod::Gesture::SourceDouble,
            105,
        ),
    ] {
        let set = lib.products.entry(p.model).or_default();
        set.entries.get_mut(&set.selected).unwrap()[0].insert(
            id.into(),
            Assignment {
                binding: Binding {
                    value: key,
                    ..Default::default()
                },
                name: None,
            },
        );
        let (rules, warnings, defaults) = playback_rules(p, &lib, false);
        assert!(warnings.is_empty(), "{warnings:?}");
        let (i, r) = rules
            .iter()
            .enumerate()
            .find(|(_, r)| r.trigger == Trigger::Pod(gesture))
            .unwrap();
        assert_eq!(defaults & (1 << i), 0);
        assert_eq!(r.program, Program::Chord(vec![key as u8]));
        if gesture == pod::Gesture::Source {
            assert!(
                !rules
                    .iter()
                    .any(|r| r.trigger == Trigger::Pod(pod::Gesture::SourceDouble))
            );
        } else {
            assert!(
                rules
                    .iter()
                    .any(|r| r.trigger == Trigger::Pod(pod::Gesture::Source)
                        && r.program == Program::Chord(vec![104]))
            );
        }
    }
}

#[test]
fn pod_gestures_preserve_the_other_media_defaults_and_block_double_actions() -> Result<()> {
    let p = &PRODUCTS[&pod::PID];
    let mut lib = Library::default();
    let set = lib.products.entry(p.model).or_default();
    set.entries.get_mut(&set.selected).unwrap()[0]
        .insert("ControlPodClockwise".into(), Assignment::default());
    let (mut rules, errors, defaults) = playback_rules(p, &lib, false);
    assert!(errors.is_empty());
    assert_eq!(rules.len(), 5);
    assert!(rules.iter().all(|r| !matches!(
        r.trigger,
        Trigger::Pod(pod::Gesture::Source | pod::Gesture::SourceDouble)
    )));
    assert_eq!(defaults, 0b11110);
    assert_eq!(rules[0].trigger, Trigger::Pod(pod::Gesture::Clockwise));
    rules[0].program = Program::Chord(vec![4]);
    for usage in [0xe2, 0xea, 0xcd, 0xb5] {
        assert!(
            rules
                .iter()
                .any(|r| r.program == Program::Direct(player::Key::Media(usage)))
        );
    }
    let mut s = wheel_session(rules);
    s.model = p.model;
    s.checked = 0b11111;
    assert!(!s.permits_native());
    assert!(Selection::new(&s.rules, 1, &s.state, false).is_err());
    Selection::new(&s.rules, s.checked, &s.state, false)?;
    s.test_replacement();
    s.state.isolated.store(true, Ordering::Release);
    let log = Log::default();
    let mut player = Player::new(&log, 5);
    let mut gates: Vec<Gate> = (0..5).map(|_| Gate::default()).collect();
    for r in &s.rules {
        let Trigger::Pod(g) = r.trigger else { panic!() };
        dispatch(
            &s.rules,
            &mut gates,
            &s.state,
            Some(&mut player),
            Signal::Pod,
            Sample::Pod(g),
        )?;
    }
    assert!(log.0.borrow().is_empty());
    assert!(!s.ready_to_enable());
    s.checked_native = true;
    assert!(s.ready_to_enable());
    s.enable(s.checked);
    for _ in 0..2 {
        dispatch(
            &s.rules,
            &mut gates,
            &s.state,
            Some(&mut player),
            Signal::Pod,
            Sample::Pod(pod::Gesture::Clockwise),
        )?;
    }
    assert_eq!(
        *log.0.borrow(),
        [(4, true), (4, false), (4, true), (4, false)]
    );
    assert!(
        dispatch(
            &s.rules,
            &mut gates,
            &s.state,
            Some(&mut player),
            Signal::Consumer,
            Sample::Media(1)
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn joystick_directions_take_priority_over_default_arrows_only_in_local_playback() -> Result<()> {
    use crate::game_keys::{
        depth::Action,
        pad::{Destination, Direction, Mapping},
    };
    for pid in [0x22b, 0x244, 0x2eb] {
        for (eight, key) in [(false, "KEY_LEFT_ARROW"), (true, "KEY_UP_LEFT_ARROW")] {
            let p = &PRODUCTS[&pid];
            let mut lib = Library::default();
            let s = lib.products.entry(p.model).or_default();
            let mut m = Mappings::default();
            let dest = Destination::Axis(Direction::Left);
            m.0.insert(key.into(), Action::Pad(Mapping::new(p.model, dest)));
            m.validate(p)?;
            m.save(s.preferences.entry(s.selected.clone()).or_default());
            assert_eq!(inputs::stick_preference(p, s), Some(eight));
            let (items, warnings, defaults) = playback_rules(p, &lib, eight);
            assert!(warnings.is_empty());
            let matched: Vec<_> = items
                .iter()
                .filter(|r| r.trigger == Trigger::Stick(key))
                .collect();
            assert_eq!(matched.len(), 1);
            assert_eq!(matched[0].program, Program::Direct(player::Key::Pad(dest)));
            assert_eq!(defaults.count_ones(), if eight { 7 } else { 3 });
            assert!(rules(p, &lib, !eight).0.is_empty());
        }
    }
    Ok(())
}

#[test]
fn held_keymap_preserves_original_key_release_and_returns_to_the_active_bank() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    for pid in [0x22b, 0x244] {
        let p = &PRODUCTS[&pid];
        let mut library = Library::default();
        let set = library.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (4, "Alternate")] {
            let inputs = &mut set.entries.entry(name.into()).or_default()[0];
            if id == 1 {
                inputs.insert(
                    "KEY_1".into(),
                    Assignment {
                        binding: Action::Hold(4).binding(),
                        name: None,
                    },
                );
            }
            inputs.insert(
                "KEY_2".into(),
                Assignment {
                    binding: Binding {
                        value: if id == 1 { 26 } else { 22 },
                        ..Default::default()
                    },
                    name: None,
                },
            );
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Play".into(),
                }),
            )?;
        }
        assert!(set.validate());
        let (rules, errors, _) = playback_rules(p, &library, false);
        assert!(errors.is_empty(), "{errors:?}");
        let i = rules
            .iter()
            .position(|r| r.trigger == Trigger::Keypad(0))
            .unwrap();
        let j = rules
            .iter()
            .position(|r| r.trigger == Trigger::Keypad(1))
            .unwrap();
        let output = Log::default();
        let mut player = Player::new(&output, rules.len());
        let mut gates = Vec::<Gate>::new();
        gates.resize_with(rules.len(), Default::default);
        let ctl = Control::default();
        ctl.armed.store((1 << i) | (1 << j), Ordering::Release);
        let mut press = |key, down| {
            dispatch(
                &rules,
                &mut gates,
                &ctl,
                Some(&mut player),
                Signal::Keypad,
                Sample::Button(key, down),
            )
        };
        press(1, true)?;
        press(0, true)?;
        assert_eq!(ctl.active_map.load(Ordering::Acquire), 4);
        press(1, false)?;
        press(1, true)?;
        press(0, false)?;
        assert_eq!(ctl.active_map.load(Ordering::Acquire), 1);
        press(1, false)?;
        assert_eq!(
            *output.0.borrow(),
            [(26, true), (26, false), (22, true), (22, false)]
        );
    }
    Ok(())
}

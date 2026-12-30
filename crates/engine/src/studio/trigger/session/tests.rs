use super::*;

const MODEL: u16 = 0x26c;
fn unit() -> Unit {
    Unit::new(MODEL, b"source", 11)
}

fn linked(target: Output, kind: Kind) -> Program {
    let map = layout::find(MODEL, 1).unwrap();
    let cells = map
        .visible()
        .filter(|c| matches!(c.key, Some(4 | 5)))
        .map(|c| c.id)
        .collect();
    let mut layer = Layer::new(kind, 4000);
    layer.target = Some(target);
    layer.motion.trigger = Some(Trigger::Input {
        keys: Keys::Linked {
            model: MODEL,
            selection: layout::Selection { layout: 1, cells },
        },
        edge: Edge::Press,
        stop: Stop::End,
    });
    Program::Layers(Timeline {
        layers: vec![layer],
        ..Default::default()
    })
}

fn group() -> Group {
    Group {
        pid: 1,
        token: 7,
        slot: 1,
        targets: [
            (Output::Mouse, linked(Output::Mouse, Kind::Reactive)),
            (Output::Dock, linked(Output::Dock, Kind::Static)),
        ]
        .into(),
        panels: BTreeMap::new(),
        replacing: BTreeMap::new(),
        start: Instant::now(),
    }
}

fn approved() -> Result<(Focus, Group)> {
    let focus = Focus::begin(true)?;
    let mut g = group();
    for (&target, program) in &mut g.targets {
        let review = Review::resolve(target, program, |_| Some((unit(), 1)))?;
        let sources = review.sources().collect::<Vec<_>>();
        assert_eq!(sources, [(unit(), &[4, 5].into())]);
        review.approve(program, &focus)?;
    }
    g.route()?;
    Ok((focus, g))
}

#[test]
fn sources_are_explicit_arrival_and_layout_scoped() -> Result<()> {
    let mut raw = group();
    raw.route()?;
    let dock = &raw.targets[&Output::Dock];
    assert!(dock.supports(true));
    assert!(!dock.startup_safe(Output::Dock));
    assert!(Focus::begin(false).is_err());
    for selected in [
        None,
        Some((unit(), 254)),
        Some((Unit::paired(MODEL, b"bt"), 1)),
        Some((Unit::new(0x295, b"another board", 11), 1)),
    ] {
        assert!(Review::resolve(Output::Dock, dock, |_| selected).is_err());
    }
    // No unapproved request may reach even the OS input opener.
    assert!(raw.arm_buttons(|_| true).is_err());
    let (focus, mut g) = approved()?;
    g.check_buttons(|u| u == unit())?;
    let replacement = Unit::new(MODEL, b"source", 12);
    assert!(g.arm_buttons(|u| u == replacement).is_err());
    assert!(focus.update(true));
    let mut changed = g.clone();
    let mut moved = changed.targets.remove(&Output::Dock).unwrap();
    let Program::Layers(t) = &mut moved else {
        unreachable!()
    };
    t.layers[0].target = Some(Output::Mouse);
    changed.targets.insert(Output::Mouse, moved);
    assert!(changed.check_buttons(|_| true).is_err());
    let Program::Layers(t) = g.targets.get_mut(&Output::Dock).unwrap() else {
        unreachable!()
    };
    let Some(Trigger::Input {
        keys: Keys::Linked { selection, .. },
        ..
    }) = t.layers[0].motion.trigger.as_mut()
    else {
        unreachable!()
    };
    selection.cells.pop_last();
    assert!(g.check_buttons(|_| true).is_err());
    Ok(())
}

#[test]
fn one_source_drives_two_outputs_once_and_the_editor_never_keeps_permission() -> Result<()> {
    let (focus, mut g) = approved()?;
    let mut resumed = g.clone();
    let mut plan = Plan::take(&mut g)?.unwrap();
    assert!(resumed.check_buttons(|_| true).is_err());
    assert!(resumed.arm_buttons(|_| true).is_err());
    assert_eq!(plan.outputs, [Output::Mouse, Output::Dock].into());
    assert_eq!(plan.links.len(), 1);
    let links = plan.links.get_mut(&unit()).unwrap();
    assert_eq!(links.len(), 1);
    let Program::Layers(mouse) = &g.targets[&Output::Mouse] else {
        unreachable!()
    };
    let Program::Layers(dock) = &g.targets[&Output::Dock] else {
        unreachable!()
    };
    assert!(mouse.reactive() && mouse.native_reactive().is_none() && !mouse.local_reactive());
    assert!(dock.reactive() && !dock.local_reactive());
    let colors = || -> Result<_> {
        [mouse, dock]
            .map(|t| t.sample(123, 1, 0, None, 0.))
            .into_iter()
            .collect::<Result<Vec<_>>>()
    };
    assert!(colors()?.iter().all(|&rgb| rgb == [0; 3]));
    let now = Instant::now();
    let mut keyboard = inputs::State::new([false; 256]);
    keyboard.set(10, true);
    update(links, &keyboard.take(), now)?;
    assert!(colors()?.iter().all(|&rgb| rgb == [0; 3]));
    keyboard.set(4, true);
    keyboard.set(5, true);
    update(links, &keyboard.take(), now)?;
    assert!(colors()?.iter().all(|&rgb| rgb != [0; 3]));
    assert!(links.values().next().unwrap().button.press_toggle);
    let copy: Timeline = serde_json::from_slice(&serde_json::to_vec(mouse)?)?;
    assert!(copy.layers[0].binding.is_none());
    assert_eq!(copy.sample(123, 1, 0, None, 0.)?, [0; 3]);
    update(links, &keyboard.take(), now + Duration::from_millis(2000))?;
    assert_eq!(colors()?[0], [0; 3]);
    assert_ne!(colors()?[1], [0; 3]);
    assert!(!focus.update(false));
    assert!(colors().is_err());
    assert!(!focus.update(true));
    Ok(())
}

#[test]
fn no_revival_after_lost_window_close_or_expired_heartbeat() -> Result<()> {
    let (focus, mut g) = approved()?;
    drop(focus);
    assert!(g.arm_buttons(|_| true).is_err());
    let (focus, mut g) = approved()?;
    *focus.0.last.lock().unwrap() = Instant::now() - LEASE;
    assert!(!focus.update(true));
    assert!(g.arm_buttons(|_| true).is_err());
    Ok(())
}

#[test]
fn mouse_sources_require_known_buttons_on_an_exact_direct_product() -> Result<()> {
    let mut candidates = BTreeSet::new();
    for p in PRODUCTS.values().filter(|p| p.family == "Mouse") {
        let controls = mouse_buttons(p.model);
        if p.mouse_receiver()
            || p.pid == 0x0069
            || p.bluetooth
            || !matches!(p.variant, "Main" | "USB")
        {
            assert_eq!(mouse_model(p.pid), None);
            continue;
        }
        if !controls.contains(&MouseButton::Left) {
            continue;
        }
        assert_eq!(mouse_model(p.pid), Some(p.model));
        let mut layer = Layer::new(Kind::Reactive, 4000);
        layer.target = Some(Output::Dock);
        layer.motion.trigger = Some(Trigger::Input {
            keys: Keys::Mouse {
                model: p.model,
                buttons: controls,
            },
            edge: Edge::Press,
            stop: Stop::End,
        });
        let source = Unit::new(p.pid, b"mouse", 11);
        let t = Timeline {
            layers: vec![layer],
            ..Default::default()
        };
        t.validate()?;
        let decoded: Timeline = serde_json::from_slice(&serde_json::to_vec(&t)?)?;
        assert_eq!(decoded, t);
        let program = Program::Layers(decoded);
        let review = Review::resolve(Output::Dock, &program, |_| Some((source, 0)))?;
        assert!(
            review
                .sources()
                .any(|(unit, buttons)| unit == source && buttons.contains(&1))
        );
        assert!(Review::resolve(Output::Dock, &program, |_| Some((unit(), 0))).is_err());
        candidates.insert(p.model);
    }
    for model in [0x0046, 0x00a3, 0x008a, 0x00e7] {
        assert!(candidates.contains(&model), "{model:04X}");
    }
    assert!(candidates.len() >= 40);
    for pid in [0x0069, 0x00b9, 0x00b3, 0x00f1, 0xb005, 0xb007, MODEL] {
        assert_eq!(mouse_model(pid), None);
    }
    Ok(())
}

#[test]
fn a_mouse_button_and_a_keyboard_usage_with_the_same_number_remain_separate() -> Result<()> {
    let (focus, mut g) = approved()?;
    let source = Unit::new(0x008a, b"pointer", 18);
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Dock);
    layer.motion.trigger = Some(Trigger::Input {
        keys: Keys::Mouse {
            model: source.pid,
            buttons: [MouseButton::Back].into(),
        },
        edge: Edge::Press,
        stop: Stop::Release,
    });
    let mut dock = Program::Layers(Timeline {
        layers: vec![layer],
        ..Default::default()
    });
    Review::resolve(Output::Dock, &dock, |_| Some((source, 0)))?.approve(&mut dock, &focus)?;
    g.targets.insert(Output::Dock, dock);
    g.check_buttons(|u| u == source || u == unit())?;
    let mut plan = Plan::take(&mut g)?.unwrap();
    assert_eq!(plan.links.len(), 2);
    let mut pointer = inputs::State::new([false; 256]);
    pointer.set(4, true);
    update(
        plan.links.get_mut(&source).unwrap(),
        &pointer.take(),
        Instant::now(),
    )?;
    let sample = |t| {
        let Program::Layers(layer) = &g.targets[&t] else {
            unreachable!()
        };
        layer.sample(0, 1, 0, None, 0.).unwrap()
    };
    assert_eq!(sample(Output::Mouse), [0; 3]);
    assert_ne!(sample(Output::Dock), [0; 3]);
    pointer.set(4, false);
    update(
        plan.links.get_mut(&source).unwrap(),
        &pointer.take(),
        Instant::now(),
    )?;
    assert_eq!(sample(Output::Dock), [0; 3]);
    Ok(())
}

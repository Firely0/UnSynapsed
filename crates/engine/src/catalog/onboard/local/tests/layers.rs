use super::*;

fn key(value: u16) -> Assignment {
    Assignment {
        binding: Binding {
            value,
            ..Binding::new(ActionKind::Shortcut)
        },
        name: None,
    }
}

fn modifier() -> Assignment {
    Assignment {
        binding: Binding::new(ActionKind::HyperShift),
        name: None,
    }
}

fn layer(lib: &mut Library, pid: u16, shift: bool) -> &mut BTreeMap<String, Assignment> {
    let set = lib.products.entry(pid).or_default();
    &mut set.entries.get_mut(&set.selected).unwrap()[usize::from(shift)]
}

fn index(rules: &[Rule], trigger: Trigger) -> usize {
    rules.iter().position(|r| r.trigger == trigger).unwrap()
}

#[test]
fn only_independently_holdable_controls_offer_the_modifier() {
    let mut models = std::collections::BTreeSet::new();
    let mut private = std::collections::BTreeSet::new();
    let mut holds = std::collections::BTreeSet::new();
    for p in PRODUCTS.values() {
        for b in &p.layout().buttons {
            let Some(route) = inputs::route(p, b) else {
                continue;
            };
            let special = matches!(route, Route::Special(_))
                && b.editable(p)
                && crate::product::defaults::menu(p.model, &b.id)
                    .is_some_and(|m| !m.locked && m.has("RAZER_HYPERSHIFT"));
            let supported = special
                || matches!(
                    (p.model, route),
                    (0x50 | 0x53 | 0x22b | 0x244, Route::Keypad(_))
                        | (0x22b | 0x244 | 0x2eb, Route::Stick(_))
                );
            assert_eq!(
                route.local_layers(p.model),
                supported,
                "{:04x} {}",
                p.pid,
                b.id
            );
            if special {
                private.insert((p.model, &b.id));
                if route.local_modifier(p.model) {
                    holds.insert((p.model, &b.id));
                }
            }
            if supported {
                models.insert(p.model);
            }
            assert_eq!(
                validate_layer(p, route, false, &modifier(), &[]).is_ok(),
                supported
                    && !route.pulse()
                    && (p.model != 0x2eb || route != Route::Stick(true))
                    && !matches!(
                        p.model,
                        0x287 | 0x2a5 | 0x2c5 | 0x2cc | 0x2cd | 0x2d4 | 0x2f0
                    ),
                "{:04x} {}",
                p.pid,
                b.id
            );
            assert!(validate_layer(p, route, true, &modifier(), &[]).is_err());
            assert_eq!(
                validate_layer(p, route, true, &key(4), &[]).is_ok(),
                supported
            );
        }
    }
    assert_eq!(models.len(), 28);
    assert_eq!((private.len(), holds.len()), (93, 86));
    for p in PRODUCTS.values() {
        assert_eq!(inputs::layer_target(p.model), models.contains(&p.model));
    }
}

#[test]
fn private_snapshots_select_the_right_layer_and_stop_on_a_native_media_duplicate() -> Result<()> {
    let pid = 0x228;
    let p = &PRODUCTS[&pid];
    let mut lib = Library::default();
    layer(&mut lib, pid, false).insert("DKM_KBMK_01".into(), modifier());
    layer(&mut lib, pid, true).insert("DKM_KBMK_02".into(), key(6));
    let mut auto = Automatic::default();
    auto.record(p, &lib, false, &["DKM_KBMK_01"])?;
    assert!(selected_rules(p, &lib, false, Some(&auto)).0.is_empty());
    auto.record_layer(p, &lib, false, &["DKM_KBMK_02"], true)?;
    let (rules, errors, _) = selected_rules(p, &lib, false, Some(&auto));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(rules.len(), 2);
    let target = &rules[index(&rules, Trigger::Special(0x55))].program;
    assert_eq!(target.standard(), &Program::Direct(player::Key::Media(205)));
    let ctl = Control::automatic(3);
    ctl.select_auto(0, None);
    ctl.isolated.store(true, Ordering::Release);
    ctl.activate_auto();
    let out = Log::default();
    let mut player = Player::new(&out, rules.len());
    let mut gates = [Gate::default(), Gate::default()];
    for keys in [&[0x55, 0x54][..], &[0x55], &[]] {
        dispatch(
            &rules,
            &mut gates,
            &ctl,
            Some(&mut player),
            Signal::Special,
            Sample::Keys(keys),
        )?;
    }
    assert_eq!(*out.0.borrow(), [(6, true), (6, false)]);
    assert!(
        dispatch(
            &rules,
            &mut gates,
            &ctl,
            Some(&mut player),
            Signal::Consumer,
            Sample::Media(5)
        )
        .is_err()
    );
    assert!(
        Control::automatic(3)
            .open_inputs(
                pid,
                &rules,
                |_| Ok(None),
                |_| Ok(()),
                |_, code| (code == 0x54).then_some("Missing modifier")
            )
            .is_err()
    );
    Ok(())
}

#[test]
fn unknown_and_device_only_defaults_require_a_reviewed_standard_assignment() -> Result<()> {
    for (pid, modifier_id, id) in [(0x5c, "DKM_M_01", "DKM_M_02"), (0x2c6, "DKM_D2", "DKM_03")] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        layer(&mut lib, pid, false).insert(modifier_id.into(), modifier());
        layer(&mut lib, pid, false).insert(id.into(), key(7));
        layer(&mut lib, pid, true).insert(id.into(), key(8));
        let mut plan = Automatic::default();
        plan.record(p, &lib, false, &[modifier_id])?;
        plan.record_layer(p, &lib, false, &[id], true)?;
        assert!(plan.awaits_standard(p, &lib, &[id]));
        let (rules, issues, _) = selected_rules(p, &lib, false, Some(&plan));
        assert!(rules.is_empty());
        assert!(issues[0].contains("Standard assignment"));
        plan.record(p, &lib, false, &[id])?;
        assert!(!plan.awaits_standard(p, &lib, &[id]));
        let (rules, issues, _) = selected_rules(p, &lib, false, Some(&plan));
        assert!(issues.is_empty());
        let program =
            &rules[index(&rules, Trigger::Special(reports::code(pid, id).unwrap()))].program;
        assert_eq!(program.standard(), &Program::Chord(vec![7]));
        assert_eq!(program.layer(true), &Program::Chord(vec![8]));
    }
    Ok(())
}

#[test]
fn legacy_mouse_layers_restore_number_keys_instead_of_tartarus_keys() -> Result<()> {
    for pid in [0x50, 0x53] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        layer(&mut lib, pid, false).insert("KEY_1".into(), modifier());
        for &(name, ..) in &keypad::switches(pid)[1..] {
            layer(&mut lib, pid, true).insert(name.into(), key(4));
        }
        let (rules, errors, _) = playback_rules(p, &lib, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(rules.len(), keypad::switches(pid).len());
        for (n, &(_, usage, _)) in keypad::switches(pid).iter().enumerate().skip(1) {
            let program = &rules[index(&rules, Trigger::Keypad(n as u8))].program;
            assert_eq!(program.standard(), &Program::Chord(vec![usage]));
            assert_eq!(program.layer(true), &Program::Chord(vec![4]));
        }
        let mut gates = Vec::<Gate>::new();
        gates.resize_with(rules.len(), Default::default);
        let ctl = Control::automatic((1 << rules.len()) - 1);
        ctl.select_auto(0, None);
        ctl.isolated.store(true, Ordering::Release);
        ctl.activate_auto();
        let out = Log::default();
        let mut player = Player::new(&out, rules.len());
        for (n, down) in [(0, true), (5, true), (0, false), (5, false), (5, true)] {
            dispatch(
                &rules,
                &mut gates,
                &ctl,
                Some(&mut player),
                Signal::Keypad,
                Sample::Button(n, down),
            )?;
        }
        player.release_all()?;
        assert_eq!(
            *out.0.borrow(),
            [(4, true), (4, false), (35, true), (35, false)]
        );
    }
    Ok(())
}

#[test]
fn both_stick_axes_can_arrive_together_and_diagonals_follow_only_external_holds() -> Result<()> {
    let pid = 0x2eb;
    let p = &PRODUCTS[&pid];
    assert!(supported(pid));
    let mut lib = Library::default();
    layer(&mut lib, pid, false).insert("KEY_UP_ARROW".into(), modifier());
    layer(&mut lib, pid, true).insert("KEY_LEFT_ARROW".into(), key(6));
    let (rules, errors, _) = playback_rules(p, &lib, false);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(rules.len(), 4);
    let mut gates = Vec::<Gate>::new();
    gates.resize_with(rules.len(), Default::default);
    let ctl = Control::automatic(15);
    ctl.select_auto(0, None);
    ctl.isolated.store(true, Ordering::Release);
    ctl.activate_auto();
    let out = Log::default();
    let mut player = Player::new(&out, rules.len());
    for raw in [
        &[11, 0xfb, 0x80, 0, 0xfc, 0x7f, 0xff][..],
        &[11, 0xfb, 0x80, 0],
        &[11, 0, 0, 0],
    ] {
        dispatch(
            &rules,
            &mut gates,
            &ctl,
            Some(&mut player),
            Signal::Stick,
            Sample::Dirs(stick::decode_all(raw, false).unwrap()),
        )?;
    }
    assert_eq!(*out.0.borrow(), [(6, true), (6, false)]);
    layer(&mut lib, pid, true).insert("KEY_UP_LEFT_ARROW".into(), key(7));
    let mut plan = Automatic::default();
    plan.record_layer(p, &lib, true, &["KEY_UP_LEFT_ARROW"], true)?;
    assert!(plan.awaits_modifier(p, &lib, true));
    assert!(selected_rules(p, &lib, true, Some(&plan)).0.is_empty());
    let linked = plan.with_links(
        [Chord {
            usage: 104,
            mods: 0,
        }]
        .into(),
        None,
    );
    let (rules, errors, _) = selected_rules(p, &lib, true, Some(&linked));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(rules.len(), 8);
    let dir = &rules[index(&rules, Trigger::Stick("KEY_UP_LEFT_ARROW"))].program;
    assert_eq!(dir.standard(), &Program::Chord(vec![0x4a]));
    assert_eq!(dir.layer(true), &Program::Chord(vec![7]));
    Ok(())
}

#[test]
fn automatic_playback_leaves_unused_keypad_modifiers_native() -> Result<()> {
    for (pid, source, target) in [
        (0x0050, "KEY_1", "KEY_2"),
        (0x0053, "KEY_1", "KEY_2"),
        (0x022b, "KEY_SPACEBAR", "KEY_2"),
        (0x0244, "KEY_SPACEBAR", "KEY_2"),
        (0x022b, "KEY_RIGHT_ARROW", "KEY_UP_ARROW"),
        (0x0244, "KEY_RIGHT_ARROW", "KEY_UP_ARROW"),
        (0x02eb, "KEY_RIGHT_ARROW", "KEY_UP_ARROW"),
    ] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        layer(&mut lib, pid, false).insert(source.into(), modifier());
        layer(&mut lib, pid, true).insert(target.into(), key(9));
        let mut plan = Automatic::default();
        plan.record(p, &lib, false, &[source])?;
        assert!(!plan.can_resume(p, &lib), "{pid:04x} {source}");
        assert!(plan.awaits_target(p, &lib.products[&pid], false));
        plan.record_layer(p, &lib, false, &[target], true)?;
        assert!(!plan.awaits_target(p, &lib.products[&pid], false));
        assert!(plan.can_resume(p, &lib));
        layer(&mut lib, pid, true).insert(target.into(), key(10));
        assert!(!plan.can_resume(p, &lib));
        layer(&mut lib, pid, true).insert(target.into(), key(9));
        assert!(plan.can_resume(p, &lib));
        plan.forget_layer("Default", &[target], true);
        assert!(!plan.can_resume(p, &lib));
        assert!(plan.awaits_target(p, &lib.products[&pid], true));
        // Another reviewed direction keeps the whole stick in navigation
        // mode. Restore right instead of silently swallowing it.
        layer(&mut lib, pid, false).insert(target.into(), key(4));
        plan.record(p, &lib, false, &[target])?;
        assert!(!plan.awaits_target(p, &lib.products[&pid], false));
        let (rules, errors, _) = selected_rules(p, &lib, false, Some(&plan));
        assert!(errors.is_empty());
        assert!(!rules.iter().any(|r| r.program == Program::Modifier));
        if source == "KEY_RIGHT_ARROW" {
            assert_eq!(rules.len(), 4);
            assert_eq!(
                rules[index(&rules, Trigger::Stick("KEY_RIGHT_ARROW"))].program,
                Program::Chord(vec![0x4f])
            );
        } else {
            assert_eq!(rules.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn a_bank_keeps_a_modifier_while_another_map_can_use_it() -> Result<()> {
    use crate::product::keymaps::{self, Member};
    for pid in [0x022b, 0x0244, 0x02eb] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (8, "End")] {
            set.entries.entry(name.into()).or_default();
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Maps".into(),
                }),
            )?;
        }
        let mut plan = Automatic::default();
        set.selected = "End".into();
        layer(&mut lib, pid, true).insert("KEY_UP_ARROW".into(), key(8));
        plan.record_layer(p, &lib, false, &["KEY_UP_ARROW"], true)?;
        lib.products.get_mut(&pid).unwrap().selected = "Default".into();
        layer(&mut lib, pid, false).insert("KEY_RIGHT_ARROW".into(), modifier());
        plan.record(p, &lib, false, &["KEY_RIGHT_ARROW"])?;
        assert!(!plan.can_resume(p, &lib));
        assert!(plan.awaits_target(p, &lib.products[&pid], false));
        assert!(!plan.awaits_target(p, &lib.products[&pid], true));
        let linked = plan.with_links(
            [Chord {
                usage: 104,
                mods: 0,
            }]
            .into(),
            None,
        );
        let (rules, errors, _) = selected_rules(p, &lib, false, Some(&linked));
        assert!(errors.is_empty());
        assert_eq!(rules.len(), 4);
        let right = index(&rules, Trigger::Stick("KEY_RIGHT_ARROW"));
        let up = index(&rules, Trigger::Stick("KEY_UP_ARROW"));
        assert!(linked.can_resume(p, &lib));
        let sleeping = linked.with_links(Default::default(), None);
        assert!(!sleeping.can_resume(p, &lib));
        assert!(sleeping.awaits_target(p, &lib.products[&pid], false));
        let out = Log::default();
        let mut player = Player::new(&out, rules.len());
        let Program::Bank(bank) = &rules[right].program else {
            unreachable!()
        };
        player.event(right, &rules[right].program, true)?;
        player.step(bank, crate::bindings::keymaps::Action::Next)?;
        player.event(up, &rules[up].program, true)?;
        player.event(right, &rules[right].program, false)?;
        player.event(up, &rules[up].program, false)?;
        assert_eq!(*out.0.borrow(), [(8, true), (8, false)]);
    }
    Ok(())
}

#[test]
fn a_saved_layer_neither_arms_a_neighbor_nor_gives_an_import_approval() -> Result<()> {
    for pid in [0x22b, 0x244] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        layer(&mut lib, pid, false).insert("KEY_SPACEBAR".into(), modifier());
        layer(&mut lib, pid, false).insert("KEY_2".into(), key(8));
        layer(&mut lib, pid, true).insert("KEY_2".into(), key(9));
        layer(&mut lib, pid, true).insert("KEY_3".into(), key(10));
        assert!(lib.products[&pid].validate());
        let read = |lib: &Library, plan: &Automatic| selected_rules(p, lib, false, Some(plan)).0;
        let mut plan = Automatic::default();
        plan.record_layer(p, &lib, false, &["KEY_2"], true)?;
        assert!(plan.awaits_modifier(p, &lib, false));
        assert!(!plan.requested(&lib.products[&pid]));
        assert!(read(&lib, &plan).is_empty());
        plan.record(p, &lib, false, &["KEY_SPACEBAR"])?;
        assert!(!plan.awaits_modifier(p, &lib, false));
        let mut plan: Automatic = serde_json::from_slice(&serde_json::to_vec(&plan)?)?;
        let rules = read(&lib, &plan);
        assert_eq!(rules.len(), 2);
        let btn = &rules[index(&rules, Trigger::Keypad(1))].program;
        assert_eq!(btn.standard(), &Program::Chord(vec![31])); // Physical default, not 8.
        assert_eq!(btn.layer(true), &Program::Chord(vec![9]));
        plan.record(p, &lib, false, &["KEY_2"])?;
        let rules = read(&lib, &plan);
        let btn = &rules[index(&rules, Trigger::Keypad(1))].program;
        assert_eq!(btn.standard(), &Program::Chord(vec![8]));
        assert_eq!(btn.layer(true), &Program::Chord(vec![9]));
        layer(&mut lib, pid, true).insert("KEY_2".into(), key(11));
        let rules = read(&lib, &plan);
        assert_eq!(
            rules[index(&rules, Trigger::Keypad(1))].program,
            Program::Chord(vec![8])
        );
        layer(&mut lib, pid, true).insert("KEY_2".into(), key(9));
        plan.forget_layer("Default", &["KEY_2"], true);
        let rules = read(&lib, &plan);
        assert_eq!(
            rules[index(&rules, Trigger::Keypad(1))].program,
            Program::Chord(vec![8])
        );
        let old = serde_json::to_string(&plan)?;
        assert!(!old.contains("shifted"));
        assert_eq!(serde_json::from_str::<Automatic>(&old)?, plan);
        plan.record_layer(p, &lib, false, &["KEY_2"], true)?;
        plan.follow("Default", Some("Alternate"));
        assert!(read(&lib, &plan).is_empty());
        plan.follow("Alternate", None);
        assert!(plan.empty());
    }
    Ok(())
}

#[test]
fn two_modifiers_keep_the_layer_active_and_release_the_original_key_after_a_switch() -> Result<()> {
    for pid in [0x22b, 0x244] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        for name in ["KEY_SPACEBAR", "KEY_LEFT_ALT"] {
            layer(&mut lib, pid, false).insert(name.into(), modifier());
        }
        layer(&mut lib, pid, true).insert("KEY_SPACEBAR".into(), key(12));
        layer(&mut lib, pid, false).insert("KEY_1".into(), key(4));
        layer(&mut lib, pid, true).insert("KEY_1".into(), key(5));
        let (rules, errors, _) = playback_rules(p, &lib, false);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(rules.len(), 3);
        let mut gates = Vec::<Gate>::new();
        gates.resize_with(rules.len(), Default::default);
        let ctl = Control::automatic(7);
        ctl.select_auto(0, None);
        ctl.isolated.store(true, Ordering::Release);
        ctl.activate_auto();
        let out = Log::default();
        let mut player = Player::new(&out, rules.len());
        let mut press = |b, down| {
            dispatch(
                &rules,
                &mut gates,
                &ctl,
                Some(&mut player),
                Signal::Keypad,
                Sample::Button(b, down),
            )
        };
        for (k, d) in [
            (0, true),
            (19, true),
            (0, false),
            (20, true),
            (19, false),
            (0, true),
            (0, true),
            (20, false),
            (0, false),
            (0, true),
            (0, false),
        ] {
            press(k, d)?;
        }
        assert_eq!(
            *out.0.borrow(),
            [
                (4, true),
                (4, false),
                (5, true),
                (5, false),
                (4, true),
                (4, false)
            ]
        );
    }
    Ok(())
}

#[test]
fn manual_tests_only_require_a_selected_modifier_on_maps_that_use_it() -> Result<()> {
    use crate::product::keymaps::{self, Member};
    let mut lib = Library::default();
    let set = lib.products.entry(0x22b).or_default();
    for (id, name, modifier_id, target) in [
        (1, "Default", "KEY_SPACEBAR", "KEY_1"),
        (2, "Other", "KEY_LEFT_ALT", "KEY_2"),
    ] {
        let layers = set.entries.entry(name.into()).or_default();
        layers[0].insert(modifier_id.into(), modifier());
        layers[0].insert("KEY_3".into(), key(10));
        layers[1].insert(target.into(), key(11));
        keymaps::attach(
            set,
            name,
            Some(Member {
                id,
                bank: "Test".into(),
            }),
        )?;
    }
    let (rules, errors, _) = playback_rules(&PRODUCTS[&0x22b], &lib, false);
    assert!(errors.is_empty(), "{errors:?}");
    let key = |n| 1u32 << index(&rules, Trigger::Keypad(n));
    let missing = |mask| maps::missing_modifier(&rules, mask);
    assert!(!missing(key(2)));
    assert!(missing(key(0)));
    assert!(missing(key(0) | key(20)));
    assert!(!missing(key(0) | key(19)));
    assert!(missing(key(0) | key(1) | key(19)));
    assert!(!missing(key(0) | key(1) | key(19) | key(20)));
    Ok(())
}

#[test]
fn approved_bank_starts_on_the_activated_map_even_with_a_different_editor_selection() -> Result<()>
{
    use crate::product::keymaps::{self, Member};
    for pid in [0x22b, 0x244] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let mut plan = Automatic::default();
        for (id, name) in [(1, "Default"), (3, "Other")] {
            let set = lib.products.entry(p.model).or_default();
            set.selected = name.into();
            set.entries.entry(name.into()).or_default()[0]
                .insert("KEY_1".into(), key(8 + u16::from(id)));
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Maps".into(),
                }),
            )?;
            plan.record(p, &lib, false, &["KEY_1"])?;
        }
        lib.products.get_mut(&p.model).unwrap().selected = "Default".into();
        for (requested, expected) in [(Some(&plan), 3), (None, 1)] {
            let (rules, errors, _) = selected_rules(p, &lib, false, requested);
            assert!(errors.is_empty(), "{errors:?}");
            let Program::Bank(bank) = &rules[index(&rules, Trigger::Keypad(0))].program else {
                panic!("Expected local keymap bank")
            };
            assert_eq!(bank.start, expected);
        }
        let mut removed = plan.clone();
        removed.follow("Other", None);
        // The library still has both names, as after importing a new map
        // that reuses the deleted name. Only a new activation can resume it.
        assert!(!removed.empty());
        assert!(!removed.requested(&lib.products[&p.model]));
        assert!(!removed.can_resume(p, &lib));
        removed.select("Default");
        assert!(removed.can_resume(p, &lib));
        plan.follow("Other", Some("Renamed"));
        assert_eq!(plan.selection(), Some("Renamed"));
        assert!(selected_rules(p, &lib, false, Some(&plan)).0.is_empty());
    }
    Ok(())
}

#[test]
fn a_map_clutch_with_a_shifted_override_precedes_the_other_stick_axis() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    for pid in [0x022b, 0x0244, 0x02eb] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        let mut plan = Automatic::default();
        for (id, name) in [(6, "Alternate"), (1, "Default")] {
            let set = lib.products.entry(pid).or_default();
            set.selected = name.into();
            let layers = set.entries.entry(name.into()).or_default();
            if id == 1 {
                layers[0].insert(
                    "KEY_RIGHT_ARROW".into(),
                    Assignment {
                        binding: Action::Hold(6).binding(),
                        name: None,
                    },
                );
                layers[1].insert("KEY_RIGHT_ARROW".into(), key(18));
                layers[0].insert("KEY_DOWN_ARROW".into(), modifier());
            }
            layers[0].insert("KEY_UP_ARROW".into(), key(4 + u16::from(id)));
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Maps".into(),
                }),
            )?;
            plan.record(
                p,
                &lib,
                false,
                &["KEY_RIGHT_ARROW", "KEY_UP_ARROW", "KEY_DOWN_ARROW"],
            )?;
            plan.record_layer(p, &lib, false, &["KEY_RIGHT_ARROW"], true)?;
        }
        let linked = plan.with_links(
            [Chord {
                usage: 104,
                mods: 0,
            }]
            .into(),
            None,
        );
        let (mut rules, errors, _) = selected_rules(p, &lib, false, Some(&linked));
        assert!(errors.is_empty());
        assert_eq!(rules.len(), 4);
        // Both layouts should select map 6 even if Up is visited first.
        for _ in 0..2 {
            rules.reverse();
            for (shifted, local) in [(false, false), (true, false), (false, true)] {
                let out = Log::default();
                let ctl = Control::default();
                ctl.armed.store(15, Ordering::Release);
                let mut gates = Vec::new();
                gates.resize_with(4, Gate::default);
                let mut player = Player::new(&out, 4);
                player.external_shift(shifted)?;
                let mut sample = |p: &mut Player<_>, axes| {
                    dispatch(
                        &rules,
                        &mut gates,
                        &ctl,
                        Some(p),
                        Signal::Stick,
                        Sample::Dirs(axes),
                    )
                };
                if local {
                    sample(
                        &mut player,
                        [Some("KEY_DOWN_ARROW"), Some("KEY_RIGHT_ARROW")],
                    )?;
                    assert_eq!(player.active_map(), 1);
                    sample(&mut player, [None, Some("KEY_RIGHT_ARROW")])?;
                    sample(&mut player, [None, None])?;
                    assert_eq!(*out.0.borrow(), [(18, true), (18, false)]);
                    continue;
                }
                sample(&mut player, [Some("KEY_UP_ARROW"), Some("KEY_RIGHT_ARROW")])?;
                assert_eq!(player.active_map(), if shifted { 1 } else { 6 });
                player.external_shift(!shifted)?;
                sample(&mut player, [Some("KEY_UP_ARROW"), None])?;
                assert_eq!(player.active_map(), 1);
                sample(&mut player, [None, None])?;
                if shifted {
                    assert_eq!(out.0.borrow().len(), 4);
                    for edge in [(5, true), (5, false), (18, true), (18, false)] {
                        assert!(out.0.borrow().contains(&edge));
                    }
                } else {
                    assert_eq!(*out.0.borrow(), [(10, true), (10, false)], "{pid:04x}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn v2_pro_stick_clutch_applies_before_the_other_axis_and_releases_the_pinned_key() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    let pid = 0x2eb;
    let mut lib = Library::default();
    let set = lib.products.entry(pid).or_default();
    for (id, name) in [(1, "Default"), (6, "Alternate")] {
        let layers = set.entries.entry(name.into()).or_default();
        if id == 1 {
            layers[0].insert(
                "KEY_RIGHT_ARROW".into(),
                Assignment {
                    binding: Action::Hold(6).binding(),
                    name: None,
                },
            );
        }
        layers[0].insert("KEY_UP_ARROW".into(), key(4));
        layers[1].insert("KEY_UP_ARROW".into(), key(4 + u16::from(id)));
        keymaps::attach(
            set,
            name,
            Some(Member {
                id,
                bank: "Maps".into(),
            }),
        )?;
    }
    let p = &PRODUCTS[&pid];
    let (manual, _, _) = playback_rules(p, &lib, false);
    assert!(!maps::missing_modifier(&manual, 15));
    let mut plan = Automatic::default();
    for name in ["Alternate", "Default"] {
        lib.products.get_mut(&pid).unwrap().selected = name.into();
        plan.record(p, &lib, false, &["KEY_RIGHT_ARROW", "KEY_UP_ARROW"])?;
        plan.record_layer(p, &lib, false, &["KEY_UP_ARROW"], true)?;
    }
    let linked = plan.with_links(
        [Chord {
            usage: 104,
            mods: 0,
        }]
        .into(),
        None,
    );
    let (mut rules, warnings, _) = selected_rules(p, &lib, false, Some(&linked));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(rules.len(), 4);
    for disconnect in [false, true] {
        rules.reverse();
        let out = Log::default();
        let ctl = Control::default();
        ctl.armed.store(15, Ordering::Release);
        let mut gates = Vec::new();
        gates.resize_with(4, Gate::default);
        let mut player = Player::new(&out, 4);
        player.external_shift(true)?;
        let mut sample = |p: &mut Player<_>, axes| {
            dispatch(
                &rules,
                &mut gates,
                &ctl,
                Some(p),
                Signal::Stick,
                Sample::Dirs(axes),
            )
        };
        sample(&mut player, [Some("KEY_UP_ARROW"), Some("KEY_RIGHT_ARROW")])?;
        assert_eq!(player.active_map(), 6);
        if !disconnect {
            player.external_shift(false)?;
            sample(&mut player, [Some("KEY_UP_ARROW"), None])?;
            assert_eq!(player.active_map(), 1);
            sample(&mut player, [None, None])?;
        }
        drop(player);
        assert_eq!(*out.0.borrow(), [(10, true), (10, false)]);
    }
    Ok(())
}

#[test]
fn an_end_stop_from_a_shortcut_or_keypad_preserves_the_clutch_and_indicator() -> Result<()> {
    use crate::{
        bindings::keymaps::Action::*,
        catalog::units::Unit,
        product::keymaps::{self, Member},
    };
    for pid in [0x022b, 0x0244, 0x02eb] {
        for (first, end, step) in [(1, 8, Next), (8, 1, Previous)] {
            let mut lib = Library::default();
            let set = lib.products.entry(pid).or_default();
            for (id, name, input, action) in [
                (first, "Default", "KEY_RIGHT_ARROW", Hold(end)),
                (end, "Temporary", "KEY_UP_ARROW", step),
            ] {
                set.entries.entry(name.into()).or_default()[0].insert(
                    input.into(),
                    Assignment {
                        binding: action.binding(),
                        name: None,
                    },
                );
                keymaps::attach(
                    set,
                    name,
                    Some(Member {
                        id,
                        bank: "Maps".into(),
                    }),
                )?;
            }
            let (rules, warnings, _) = playback_rules(&PRODUCTS[&pid], &lib, false);
            assert!(warnings.is_empty(), "{pid:04x} {warnings:?}");
            let unit = Unit::new(pid, b"keypad", 8);
            let mut session = wheel_session(rules);
            session.model = pid;
            session.name = "Default".into();
            session.eight = false;
            session.assignments = lib.products[&pid].entries["Default"].clone();
            session.bank = Some(Box::new(lib.products[&pid].clone()));
            session.state = Arc::new(Control {
                steps: Some(maps::Steps::new(unit)),
                ..Default::default()
            });
            let watch = session.watch_map(crate::wake::Wake::default());
            let ctl = &session.state;
            ctl.armed
                .store((1 << session.rules.len()) - 1, Ordering::Release);
            ctl.steps.as_ref().unwrap().activate();
            ctl.playing.store(true, Ordering::Release);
            let observe = |id| {
                assert_eq!(session.keymap(), Some(id));
                if let Some(w) = &watch {
                    assert_eq!(w.map(), Some(id));
                }
            };
            for shortcut in [true, false] {
                let out = Log::default();
                let mut player = Player::new(&out, session.rules.len());
                let mut gates = Vec::new();
                gates.resize_with(session.rules.len(), Gate::default);
                let mut sample = |player: &mut Player<_>, up: bool, right: bool| {
                    dispatch(
                        &session.rules,
                        &mut gates,
                        ctl,
                        Some(player),
                        Signal::Stick,
                        Sample::Dirs([
                            up.then_some("KEY_UP_ARROW"),
                            right.then_some("KEY_RIGHT_ARROW"),
                        ]),
                    )
                };
                observe(first);
                sample(&mut player, false, true)?;
                observe(end);
                if shortcut {
                    assert!(session.step_keymap(&lib, unit, PressTime::now(), step));
                    ctl.advance_keymap(&session.rules, &mut player)?;
                } else {
                    sample(&mut player, true, true)?;
                }
                observe(end);
                sample(&mut player, !shortcut, false)?;
                observe(first);
                sample(&mut player, false, false)?;
                observe(first);
                drop(player);
                assert!(out.0.borrow().is_empty());
            }
            session.stop()?;
            if let Some(w) = &watch {
                assert_eq!(w.map(), None);
            }
        }
    }
    Ok(())
}

#[test]
fn shortcuts_step_the_armed_bank_only_and_release_the_original_output() -> Result<()> {
    use crate::{
        bindings::keymaps::Action::*,
        catalog::units::Unit,
        product::keymaps::{self, Member},
    };
    for pid in [0x22b, 0x244, 0x2eb] {
        let unit = Unit::new(pid, b"keypad", 10);
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (4, "Middle"), (8, "End")] {
            set.entries.entry(name.into()).or_default()[0]
                .insert("KEY_UP_DPAD".into(), key(id + 4));
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id: id as u8,
                    bank: "Test".into(),
                }),
            )?;
        }
        assert!(set.stored_slots.is_empty());
        let (rules, errors, _) = playback_rules(&PRODUCTS[&pid], &lib, true);
        assert!(errors.is_empty(), "{errors:?}");
        let i = index(&rules, Trigger::Stick("KEY_UP_DPAD"));
        let mut session = wheel_session(rules);
        session.model = pid;
        session.name = "Default".into();
        session.eight = true;
        session.assignments = lib.products[&pid].entries["Default"].clone();
        session.bank = Some(Box::new(lib.products[&pid].clone()));
        session.state = Arc::new(Control {
            steps: Some(maps::Steps::new(unit)),
            ..Default::default()
        });
        let watch = session.watch_map(crate::wake::Wake::default());
        assert_eq!(watch.is_some(), pid != 0x2eb);
        if let Some(w) = &watch {
            assert_eq!(w.unit(), unit);
            assert_eq!(w.map(), Some(0));
        }
        let ctl = &session.state;
        assert!(!session.can_step(unit));
        ctl.armed.store(1 << i, Ordering::Release);
        ctl.playing.store(true, Ordering::Release);
        assert!(!session.step_keymap(&lib, unit, PressTime::now(), Next));
        ctl.steps.as_ref().unwrap().activate();
        assert!(session.keymap_unit_current(Some(unit)));
        assert!(!session.keymap_unit_current(None));
        assert!(!session.keymap_unit_current(Some(Unit::new(pid, b"keypad", 11))));
        assert_eq!(session.keymap(), Some(1));
        assert!(!session.step_keymap(
            &lib,
            unit,
            (Instant::now() - Duration::from_secs(1)).into(),
            Next
        ));
        assert!(!session.step_keymap(&lib, Unit::new(pid, b"keypad", 11), PressTime::now(), Next));
        assert!(!session.step_keymap(&lib, unit, PressTime::now(), Hold(4)));
        let mut edited = lib.clone();
        edited
            .products
            .get_mut(&pid)
            .unwrap()
            .entries
            .remove("Middle");
        assert!(!session.step_keymap(&edited, unit, PressTime::now(), Next));
        let out = Log::default();
        let mut p = Player::new(&out, session.rules.len());
        let key = &session.rules[i].program;
        for (a, want) in [
            (Previous, 1),
            (CycleDown, 8),
            (Next, 8),
            (CycleUp, 1),
            (Next, 4),
            (Previous, 1),
        ] {
            if a == CycleDown {
                p.event(i, key, true)?;
            }
            assert!(session.step_keymap(&lib, unit, PressTime::now(), a));
            ctl.advance_keymap(&session.rules, &mut p)?;
            assert_eq!(session.keymap(), Some(want));
            if let Some(w) = &watch {
                assert_eq!(w.map(), Some(want));
            }
            if a == CycleDown {
                p.event(i, key, false)?;
                p.event(i, key, true)?;
                p.event(i, key, false)?;
            }
        }
        assert_eq!(
            *out.0.borrow(),
            [(5, true), (5, false), (12, true), (12, false)]
        );
        // The worker can resume long after the UI accepted a step.
        #[cfg(target_os = "linux")]
        {
            assert!(session.step_keymap(&lib, unit, PressTime::now(), CycleDown));
            ctl.steps
                .as_ref()
                .unwrap()
                .suspend_queue(Duration::from_secs(5));
            ctl.advance_keymap(&session.rules, &mut p)?;
            assert_eq!(session.keymap(), Some(1));
        }
        for _ in 0..2 {
            assert!(session.step_keymap(&lib, unit, PressTime::now(), Next));
        }
        ctl.advance_keymap(&session.rules, &mut p)?;
        assert_eq!(session.keymap(), Some(8));
        assert!(session.step_keymap(&lib, unit, PressTime::now(), CycleUp));
        ctl.cancel.store(true, Ordering::Release);
        if let Some(w) = &watch {
            assert_eq!(w.map(), None);
        }
        assert!(!session.can_step(unit));
        ctl.advance_keymap(&session.rules, &mut p)?;
        assert_eq!(session.keymap(), Some(8));
    }
    Ok(())
}

#[test]
fn a_held_map_and_secondary_key_release_in_any_order() -> Result<()> {
    use crate::{
        bindings::keymaps::Action,
        product::keymaps::{self, Member},
    };
    for pid in [0x22b, 0x244] {
        let mut lib = Library::default();
        let set = lib.products.entry(pid).or_default();
        for (id, name) in [(1, "Default"), (3, "Extra")] {
            let layers = set.entries.entry(name.into()).or_default();
            layers[0].insert("KEY_SPACEBAR".into(), modifier());
            if id == 1 {
                layers[0].insert(
                    "KEY_1".into(),
                    Assignment {
                        binding: Action::Hold(3).binding(),
                        name: None,
                    },
                );
            }
            layers[1].insert("KEY_2".into(), key(8 + u16::from(id)));
            keymaps::attach(
                set,
                name,
                Some(Member {
                    id,
                    bank: "Maps".into(),
                }),
            )?;
        }
        let (rules, errors, _) = playback_rules(&PRODUCTS[&pid], &lib, false);
        assert!(errors.is_empty(), "{errors:?}");
        for order in [
            [0, 19, 1],
            [19, 0, 1],
            [1, 0, 19],
            [1, 19, 0],
            [19, 1, 0],
            [0, 1, 19],
        ] {
            let out = Log::default();
            let mut player = Player::new(&out, rules.len());
            for (buttons, down) in [([0, 19, 1], true), (order, false)] {
                for b in buttons {
                    let i = index(&rules, Trigger::Keypad(b));
                    player.event(i, &rules[i].program, down)?;
                }
                assert_eq!(player.active_map(), if down { 3 } else { 1 });
            }
            assert_eq!(*out.0.borrow(), [(11, true), (11, false)]);
            let i = index(&rules, Trigger::Keypad(1));
            player.event(i, &rules[i].program, true)?;
            player.event(i, &rules[i].program, false)?;
            assert_eq!(&out.0.borrow()[2..], &[(31, true), (31, false)]);
        }
    }
    Ok(())
}

#[test]
fn a_shifted_macro_keeps_its_timing_and_unreachable_toggles_release() -> Result<()> {
    for kind in [
        ActionKind::MacroRepeat,
        ActionKind::MacroToggle,
        ActionKind::MacroQueue,
        ActionKind::MacroHeld,
    ] {
        let sequence = Program::Macro(kind, 1, vec![Step::Down(4), Step::Delay(20), Step::Up(4)]);
        let target = Program::Layers(Box::new([Program::Chord(vec![5]), sequence]));
        let out = Log::default();
        let mut player = Player::new(&out, 2);
        player.event(0, &Program::Modifier, true)?;
        player.event(1, &target, true)?;
        let t = Instant::now();
        player.tick(1, &target, t)?;
        assert_eq!(*out.0.borrow(), [(4, true)]);
        player.event(0, &Program::Modifier, false)?;
        assert_eq!(
            out.0.borrow().len(),
            if matches!(kind, ActionKind::MacroToggle | ActionKind::MacroQueue) {
                2
            } else {
                1
            }
        );
        player.tick(1, &target, t + Duration::from_millis(25))?;
        player.event(1, &target, false)?;
        assert_eq!(*out.0.borrow(), [(4, true), (4, false)]);
        player.event(1, &target, true)?;
        player.event(1, &target, false)?;
        assert_eq!(&out.0.borrow()[2..], &[(5, true), (5, false)]);
    }
    Ok(())
}

#[test]
fn keypad_layer_changes_do_not_interrupt_other_switches() -> Result<()> {
    for kind in [ActionKind::MacroToggle, ActionKind::MacroQueue] {
        let plain = Program::Macro(kind, 1, vec![Step::Down(4), Step::Delay(20), Step::Up(4)]);
        let shifted = Program::Layers(Box::new([plain.clone(), Program::Chord(vec![8])]));
        let out = Log::default();
        let mut player = Player::new(&out, 3);
        let now = Instant::now();
        player.event(0, &plain, true)?;
        player.event(0, &plain, false)?;
        player.tick(0, &plain, now)?;
        player.event(1, &shifted, true)?;
        player.event(1, &shifted, false)?;
        player.event(2, &Program::Modifier, true)?;
        assert_eq!(*out.0.borrow(), [(4, true)]);
        player.tick(0, &plain, now + Duration::from_millis(25))?;
        assert!(out.0.borrow().contains(&(4, false)));
        player.release_all()?;
    }
    Ok(())
}

#[test]
fn inter_device_holds_only_enable_approved_keys_and_release_the_pressed_layer() -> Result<()> {
    for pid in [0x022b, 0x0244, 0x50, 0x53] {
        let p = &PRODUCTS[&pid];
        let mut lib = Library::default();
        layer(&mut lib, pid, false).insert("KEY_2".into(), key(7));
        layer(&mut lib, pid, true).insert("KEY_2".into(), key(9));
        layer(&mut lib, pid, true).insert("KEY_3".into(), key(10));
        let mut plan = Automatic::default();
        plan.record_layer(p, &lib, false, &["KEY_2"], true)?;
        let linked = plan.with_links(
            [Chord {
                usage: 104,
                mods: 0,
            }]
            .into(),
            None,
        );
        assert!(linked.requested(&lib.products[&pid]));
        assert!(!linked.awaits_modifier(p, &lib, false));
        let cold: Automatic = serde_json::from_slice(&serde_json::to_vec(&linked)?)?;
        assert_eq!(cold, plan);
        assert!(selected_rules(p, &lib, false, Some(&cold)).0.is_empty());
        let (rules, errors, _) = selected_rules(p, &lib, false, Some(&linked));
        assert!(errors.is_empty());
        assert_eq!(rules.len(), 1);
        let key = &rules[0].program;
        let out = Log::default();
        let mut player = Player::new(&out, 2);
        player.external_shift(true)?;
        player.event(0, key, true)?;
        player.external_shift(false)?;
        player.event(0, key, false)?;
        player.event(1, &Program::Modifier, true)?;
        player.external_shift(true)?;
        player.event(1, &Program::Modifier, false)?;
        player.event(0, key, true)?;
        player.event(0, key, false)?;
        player.external_shift(false)?;
        player.event(0, key, true)?;
        player.external_shift(true)?;
        player.event(0, key, false)?;
        assert_eq!(
            *out.0.borrow(),
            [
                (9, true),
                (9, false),
                (9, true),
                (9, false),
                (31, true),
                (31, false)
            ]
        );
        layer(&mut lib, pid, true).remove("KEY_2");
        assert!(selected_rules(p, &lib, false, Some(&linked)).0.is_empty());
    }
    Ok(())
}

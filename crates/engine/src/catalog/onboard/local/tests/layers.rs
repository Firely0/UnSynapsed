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
fn only_holdable_tartarus_controls_offer_the_modifier() {
    let mut models = std::collections::BTreeSet::new();
    for p in PRODUCTS.values() {
        for b in &p.layout().buttons {
            let Some(route) = inputs::route(p, b) else {
                continue;
            };
            let supported = matches!(p.model, 0x22b | 0x244)
                && matches!(route, Route::Keypad(_) | Route::Stick(_));
            assert_eq!(route.local_layers(p.model), supported);
            if supported {
                models.insert(p.model);
            }
            assert_eq!(
                validate_layer(p, route, false, &modifier(), &[]).is_ok(),
                supported && !route.pulse()
            );
            assert!(validate_layer(p, route, true, &modifier(), &[]).is_err());
            assert_eq!(
                validate_layer(p, route, true, &key(4), &[]).is_ok(),
                supported
            );
        }
    }
    assert_eq!(models, [0x22b, 0x244].into());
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
        plan.follow("Other", Some("Renamed"));
        assert_eq!(plan.selection(), Some("Renamed"));
        assert!(selected_rules(p, &lib, false, Some(&plan)).0.is_empty());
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
            }
            assert_eq!(player.active_map(), 1);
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
    for pid in [0x022b, 0x0244] {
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

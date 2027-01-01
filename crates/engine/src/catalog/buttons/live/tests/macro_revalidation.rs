//! An ID resolved during live profile preflight can change after an earlier SET.
use super::*;
use crate::bindings::Step as Event;

const HEAL: [u8; 7] = [3, 3, 0, 7, 1, 0, 0];

fn heal() -> Sequence {
    Sequence {
        name: "Heal".into(),
        steps: vec![Event::Down(4), Event::Up(4)],
    }
}

fn macro_request() -> Result<Request> {
    let seq = heal();
    let mut set = Profiles::default();
    let mut layers = Layers::default();
    for id in ["side-2-KEY_2", "side-2-KEY_3"] {
        layers[0].insert(
            id.into(),
            Assignment {
                binding: Binding::new(ActionKind::MacroRepeat),
                name: Some(seq.name.clone()),
            },
        );
    }
    set.entries.insert("Game".into(), layers);
    let plan = Plan::manual(
        &PRODUCTS[&0xa7],
        &set,
        "Game",
        Some(6),
        Some(1),
        &[seq],
        false,
    )?
    .unwrap();
    assert_eq!(plan.key_count(), 2);
    Ok(Request { plan, focus: None })
}

#[test]
fn an_outside_button_edit_during_macro_verification_survives_apply_and_undo() -> Result<()> {
    for undo in [false, true] {
        let (link, device) = mouse();
        device.borrow_mut().values[0] = HEAL;
        let mut active = Active::overlay(link, Some(1), Some(6), None)?;
        let mut keys = request()?.plan.keys;
        keys.retain(|k| k.id == 81);
        // The first read captures the original macro. The next verifies
        // it just before assignment. Undo verifies that same original.
        let interfere = |s: &mut State| {
            if s.macro_reads >= 2 {
                s.values[0] = TWO;
            }
        };
        let result = if undo {
            active.write(keys, &[])?;
            assert_eq!(device.borrow().values[0], FOUR);
            device.borrow_mut().during_macro = Some(interfere);
            active.restore()
        } else {
            device.borrow_mut().during_macro = Some(interfere);
            active.write(keys, &[]).map(drop)
        };
        let s = device.borrow();
        assert!(result.is_err(), "undo={undo}, writes={:?}", s.writes);
        assert_eq!(s.values[0], TWO);
        assert_eq!(s.writes.len(), usize::from(undo));
    }
    Ok(())
}

#[test]
fn rechecks_the_requested_macro_and_rolls_back_only_the_sent_button() -> Result<()> {
    let changes: [fn(&mut State); 3] = [
        |s| s.macro_key = 5,
        |s| s.macro_identity += 1,
        |s| s.macro_key = 0,
    ];
    for change in changes {
        let (link, device) = mouse();
        let mut profiles = BTreeMap::new();
        let request = macro_request()?;
        let first = request.plan.keys[0].id;
        device.borrow_mut().after_button = Some(change);
        let error = request
            .apply_on(link, &mut profiles)
            .err()
            .expect("accepted a different macro");
        assert_eq!(
            error.downcast_ref::<Step>(),
            Some(&Step::Macro),
            "{error:#}"
        );
        assert!(profiles.is_empty());
        let state = device.borrow();
        assert_eq!(state.values, [TWO, [0; 7]]);
        assert_eq!(state.writes, [first, first]);
    }
    Ok(())
}

#[test]
fn rechecks_a_restored_macro_when_releasing_buttons_from_a_prior_profile() -> Result<()> {
    let (link, device) = mouse();
    let mut profiles = BTreeMap::new();
    device.borrow_mut().values[1] = HEAL;
    request()?.apply_on(link, &mut profiles)?;
    let mut next = request()?;
    next.plan.keys.retain(|key| key.id == 81);
    next.plan.keys[0].action = Output::Encoded(TWO);
    device.borrow_mut().writes.clear();
    device.borrow_mut().after_button = Some(|s| s.macro_key = 5);
    let link = Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    assert!(next.apply_on(link, &mut profiles).is_err());
    let state = device.borrow();
    assert_eq!(state.writes, [81, 81]);
    assert_eq!(state.values, [FOUR, FOUR]);
    assert_eq!(profiles[&0xa7].changed_buttons(), 2);
    Ok(())
}

fn assign_heal(link: Link, manual: bool) -> Result<()> {
    use crate::catalog::{Session, Value, buttons};
    if manual {
        let mut req = macro_request()?;
        req.plan.keys.retain(|key| key.id == 81);
        return req.apply_on(link, &mut BTreeMap::new()).map(drop);
    }
    let pid = link.pid;
    let dpi = buttons::mouse_dpi(&PRODUCTS[&pid]).unwrap();
    let mut editor = Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], Some(1));
    let target = Target {
        pid,
        id: 81,
        shift: false,
    };
    let edit = buttons::Edit {
        old: TWO,
        binding: Binding::new(ActionKind::MacroRepeat),
        profile: "Game".into(),
        overlay: None,
        sequence: Some(heal()),
        upload: None,
    };
    editor.button(target, Some(edit)).map(drop)
}

#[test]
fn a_slow_layer_check_cannot_assign_a_replaced_macro() -> Result<()> {
    for manual in [false, true] {
        // Either the current or the projected pair needs a different
        // switch to prove the two selectors are independent.
        for sibling in [TWO, HEAL] {
            let (link, device) = mouse();
            device.borrow_mut().fixed_siblings = Some([sibling, TWO]);
            device.borrow_mut().during_witness = Some(|s| s.macro_key = 5);
            let result = assign_heal(link, manual);
            let s = device.borrow();
            assert!(s.during_witness.is_none());
            assert!(
                s.writes.is_empty(),
                "manual={manual}, writes={:?}",
                s.writes
            );
            assert_eq!(s.values[0], TWO);
            assert!(result.is_err());
        }
    }
    Ok(())
}

#[test]
fn identical_live_layers_do_not_restart_the_bank_scan_after_macro_verification() -> Result<()> {
    for manual in [false, true] {
        let (link, device) = mouse();
        device.borrow_mut().fixed_siblings = Some([TWO, TWO]);
        // A late scan could replace the contents of slot 7 while leaving
        // both actions on button 81 intact. Arm it on the final flash read.
        device.borrow_mut().during_macro = Some(if manual {
            |s| {
                if s.macro_reads == 3 {
                    s.during_witness = Some(|s| s.macro_key = 5);
                }
            }
        } else {
            |s| {
                if s.macro_reads == 2 {
                    s.during_witness = Some(|s| s.macro_key = 5);
                }
            }
        });
        assign_heal(link, manual)?;
        let s = device.borrow();
        assert_eq!(s.writes, [81]);
        assert_eq!(s.values[0], HEAL);
        assert_eq!(s.macro_key, 4, "manual={manual} assigned a different macro");
        assert!(s.during_witness.is_some());
    }
    Ok(())
}

#[test]
fn a_final_flash_read_cannot_hide_a_changed_input_or_layer() {
    let changes: [fn(&mut State); 4] = [
        |s| s.during_macro = Some(|s| s.values[0] = FOUR),
        |s| s.during_macro = Some(|s| s.fixed_siblings.as_mut().unwrap()[0] = FOUR),
        |s| s.during_macro = Some(|s| s.echoes_both = Some(81)),
        |s| s.during_macro = Some(|s| s.switches[0].0 = 80),
    ];
    for change in changes {
        let (link, device) = mouse();
        device.borrow_mut().fixed_siblings = Some([TWO, TWO]);
        device.borrow_mut().during_witness = Some(change);
        assert!(assign_heal(link, false).is_err());
        let s = device.borrow();
        assert!(s.during_witness.is_none());
        assert_eq!(s.macro_reads, 2);
        assert!(s.writes.is_empty());
    }
}

#[test]
fn a_refused_macro_write_owns_neither_layer() {
    for sibling in [TWO, FOUR, HEAL] {
        let (link, device) = mouse();
        let pid = link.pid;
        device.borrow_mut().fixed_siblings = Some([sibling, TWO]);
        device.borrow_mut().reject_button = Some(81);
        let error = assign_heal(link, true).unwrap_err();
        let status = error.downcast_ref::<crate::link::DeviceStatus>().unwrap();
        assert_eq!(status.code_for(pid), Some(5));
        let s = device.borrow();
        assert_eq!(s.writes, [81]);
        assert_eq!(s.values[0], HEAL);
        assert_eq!(s.fixed_siblings, Some([sibling, TWO]));
    }
}

#[test]
fn restoring_a_macro_over_identical_live_layers_keeps_the_last_check_current() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().values[0] = HEAL;
    device.borrow_mut().fixed_siblings = Some([FOUR, TWO]);
    let mut active = Active::overlay(link, Some(1), Some(6), None)?;
    let mut keys = request()?.plan.keys;
    keys.retain(|key| key.id == 81);
    active.write(keys, &[])?;
    assert_eq!(device.borrow().values[0], FOUR);
    device.borrow_mut().macro_reads = 0;
    device.borrow_mut().during_macro = Some(|s| {
        if s.macro_reads == 2 {
            s.during_witness = Some(|s| s.macro_key = 5);
        }
    });
    active.restore()?;
    let s = device.borrow();
    assert_eq!(s.writes, [81, 81]);
    assert_eq!(s.values[0], HEAL);
    assert_eq!(s.macro_key, 4, "restored a different macro");
    assert!(s.during_witness.is_some());
    Ok(())
}

#[test]
fn resolves_a_shared_name_once_and_only_revalidates_pending_assignments() -> Result<()> {
    let (link, device) = mouse();
    let mut profiles = BTreeMap::new();
    macro_request()?.apply_on(link, &mut profiles)?;
    assert_eq!(device.borrow().values, [HEAL; 2]);
    assert_eq!(device.borrow().macro_reads, 3);
    let link = Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    macro_request()?.apply_on(link, &mut profiles)?;
    assert_eq!(device.borrow().macro_reads, 4);
    assert_eq!(device.borrow().writes.len(), 2);
    Ok(())
}

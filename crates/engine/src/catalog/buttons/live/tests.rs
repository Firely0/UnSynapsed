use super::*;
use crate::{link::Transport, product::Assignment};
use std::{cell::RefCell, rc::Rc};

const TWO: [u8; 7] = [2, 1, 0, 31, 0, 0, 0];
const FOUR: [u8; 7] = [2, 2, 0, 33, 0, 0, 0];
struct State {
    values: [[u8; 7]; 2],
    switches: [(u8, u8); 2],
    writes: Vec<u8>,
    slot: u8,
    identity: u8,
    plate: u8,
    lose_ack: bool,
    macro_key: u8,
}
struct Mouse(Rc<RefCell<State>>, [u8; 90]);
impl Transport for Mouse {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut state = self.0.borrow_mut();
        let data = match (b[6], b[7]) {
            (0, 0x84) => vec![0, 0],
            (0, 0xb9) => vec![state.plate],
            (5, 0x84) => vec![state.slot],
            (5, 0x88) => {
                assert_eq!(b[8], state.slot);
                let mut data = vec![0; b[5] as usize];
                data[..3].copy_from_slice(&b[8..11]);
                if b[9..11] == [0, 0] {
                    data[5..21].fill(state.identity);
                    data[21..25].copy_from_slice(b"Work");
                }
                data
            }
            (6, 0x80) => vec![0, 1],
            (6, 0x8b) => vec![0, 0, 0, 1, 0, 7],
            (6, 0x8c) => {
                let mut data = vec![0; 70];
                data[1] = 7;
                data[26..30].copy_from_slice(b"Heal");
                data
            }
            (6, 0x88) => vec![0, 7, 0, 0, 0, 4],
            (6, 0x89) => vec![0, 7, 0, 0, 0, 0, 4, 1, state.macro_key, 2, state.macro_key],
            (2, 0x84) => vec![2, state.switches[0].0, state.switches[1].0],
            (2, 0x8c | 0x0c) => {
                assert_eq!((b[5], b[8]), (10, 0));
                let i = state.switches.iter().position(|&s| s == (b[9], b[10]));
                if b[7] == 12 {
                    let i = i.unwrap();
                    state.values[i] = b[11..18].try_into()?;
                    state.writes.push(b[9]);
                    if state.lose_ack && i == 1 {
                        state.lose_ack = false;
                        bail!("Missing acknowledgment")
                    }
                    vec![]
                } else {
                    let action = i.map(|i| state.values[i]).unwrap_or_else(|| {
                        assert!(b[1] < 31 && state.switches.contains(&(b[9], b[10] ^ 1)));
                        [0; 7]
                    });
                    [b[8..11].to_vec(), action.to_vec()].concat()
                }
            }
            _ => panic!("unexpected request"),
        };
        let r = &mut self.1;
        *r = [0; 90];
        r[0] = 2;
        r[1] = b[1];
        r[5] = data.len() as u8;
        r[6..8].copy_from_slice(&b[6..8]);
        r[8..8 + data.len()].copy_from_slice(&data);
        r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.1)
    }
}
fn mouse() -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State {
        values: [TWO, [0; 7]],
        switches: [(81, 0), (82, 0)],
        writes: vec![],
        slot: 1,
        identity: 2,
        plate: 4,
        lose_ack: false,
        macro_key: 4,
    }));
    (
        Link {
            pid: 0xa7,
            io: Box::new(Mouse(state.clone(), [0; 90])),
        },
        state,
    )
}
fn request() -> Result<Request> {
    let mut set = Profiles::default();
    let mut keys = Layers::default();
    for id in ["side-2-KEY_2", "side-2-KEY_3"] {
        keys[0].insert(
            id.into(),
            Assignment {
                binding: Binding::from_report(&FOUR).unwrap(),
                name: None,
            },
        );
    }
    set.entries.insert("Game".into(), keys);
    let plan = Plan::manual(&PRODUCTS[&0xa7], &set, "Game", Some(6), Some(1), &[], false)?.unwrap();
    assert_eq!(plan.key_count(), 2);
    Ok(Request { plan, focus: None })
}
#[test]
fn reconnect_replays_only_confirmed_buttons_on_the_expected_layer_and_plate() -> Result<()> {
    use crate::catalog::{Session, Value, buttons};
    let (link, device) = mouse();
    let p = &PRODUCTS[&link.pid];
    let target = Target {
        pid: p.pid,
        id: 81,
        shift: false,
    };
    let edit = buttons::Edit {
        old: TWO,
        binding: Binding::from_report(&FOUR).unwrap(),
        profile: "Game".into(),
        overlay: None,
        upload: None,
        sequence: None,
    };
    let mut saved = vec![];
    for _ in 0..2 {
        ConfirmedButton::capture(target, &edit)
            .unwrap()
            .replace(&mut saved);
    }
    assert_eq!(saved.len(), 1);
    let saved: Vec<ConfirmedButton> = serde_json::from_slice(&serde_json::to_vec(&saved)?)?;
    let mut set = Profiles {
        selected: edit.profile.clone(),
        ..Profiles::default()
    };
    let mut layers = Layers::default();
    for layer in &mut layers {
        for input in ["side-2-KEY_2", "side-2-KEY_3"] {
            layer.insert(
                input.into(),
                Assignment {
                    binding: edit.binding.clone(),
                    name: None,
                },
            );
        }
    }
    set.entries.insert(set.selected.clone(), layers);
    let slot = Slot::named(1, "Default");
    let resume = |set: &Profiles, plate| {
        Plan::confirmed_buttons(p, set, &[], Some(plate), &saved, Some(&slot))
    };
    assert!(resume(&set, 12).is_none());
    let plan = resume(&set, 6).unwrap();
    assert_eq!(plan.key_count(), 1);
    assert!(plan.dpi.is_none());
    let dpi = buttons::mouse_dpi(p).unwrap();
    let session = |link| Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], Some(1));
    let another = || Link {
        pid: p.pid,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    device.borrow_mut().slot = 2;
    assert!(
        plan.clone()
            .restore_buttons(&mut session(another()))
            .is_err()
    );
    assert!(device.borrow().writes.is_empty());
    device.borrow_mut().slot = 1;
    assert_eq!(plan.restore_buttons(&mut session(link))?, 1);
    assert_eq!(
        resume(&set, 6)
            .unwrap()
            .restore_buttons(&mut session(another()))?,
        0
    );
    assert_eq!(device.borrow().writes, [81]);
    assert_eq!(device.borrow().values, [FOUR, [0; 7]]);
    set.entries.get_mut("Game").unwrap()[0]
        .get_mut("side-2-KEY_2")
        .unwrap()
        .binding = Binding::from_report(&TWO).unwrap();
    assert!(resume(&set, 6).is_none());
    Ok(())
}

#[test]
fn local_inputs_outlive_the_underlying_bank_but_do_not_replace_the_runtime_guard() -> Result<()> {
    let plan = request()?.plan;
    let mut other = plan.clone();
    other.manual = Some(("Renamed".into(), Some(3)));
    other.expected_key = Some(Slot::named(3, "Stored"));
    let inputs = serde_json::to_vec(&plan.local_inputs())?;
    assert_ne!(other, plan);
    assert_eq!(inputs, serde_json::to_vec(&other.local_inputs())?);
    other.keys.pop();
    assert_ne!(inputs, serde_json::to_vec(&other.local_inputs())?);
    other.keys.clone_from(&plan.keys);
    other.dpi = Some([1600, 1600]);
    assert_ne!(inputs, serde_json::to_vec(&other.local_inputs())?);
    Ok(())
}

#[test]
fn manual_tilts_address_the_live_switch_and_layer_not_the_output_id() -> Result<()> {
    for pid in [0x8f, 0x90] {
        let p = &PRODUCTS[&pid];
        let mut set = Profiles::default();
        let mut layers = Layers::default();
        let outputs = [[1, 1, 104, 0, 0, 0, 0], [14, 3, 105, 0, 142, 0, 0]];
        for (index, name) in ["RepeatScrollLeft", "RepeatScrollRight"]
            .into_iter()
            .enumerate()
        {
            let input = p.layout().buttons.iter().find(|b| b.input == name).unwrap();
            layers[index].insert(
                input.id.clone(),
                Assignment {
                    binding: Binding::from_report(&outputs[index]).unwrap(),
                    name: None,
                },
            );
        }
        assert!(Plan::for_profile(p, &layers, Some(12))?.is_none());
        set.entries.insert("Browser".into(), layers);
        let plan = Plan::manual(p, &set, "Browser", Some(12), Some(1), &[], false)?.unwrap();
        assert_eq!(plan.plate, None);
        let (mut link, device) = mouse();
        link.pid = pid;
        device.borrow_mut().switches = [(52, 0), (53, 1)];
        Request { plan, focus: None }.apply_on(link, &mut BTreeMap::new())?;
        assert_eq!(device.borrow().values, outputs);
    }
    Ok(())
}
#[test]
fn live_bank_changes_even_disabled_keys_without_a_stored_write() -> Result<()> {
    let (link, device) = mouse();
    assert!(request()?.apply_on(link, &mut BTreeMap::new())?.is_none());
    assert_eq!(device.borrow().values, [FOUR, FOUR]);
    assert_eq!(device.borrow().writes.len(), 2);
    Ok(())
}
#[test]
fn switching_local_profiles_restores_the_real_prior_value_and_preserves_an_outside_edit()
-> Result<()> {
    let (link, device) = mouse();
    let mut active = BTreeMap::new();
    request()?.apply_on(link, &mut active)?;
    let again = || Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    request()?.apply_on(again(), &mut active)?;
    let external = [1, 1, 105, 0, 0, 0, 0];
    device.borrow_mut().values[1] = external;
    let set = Profiles::default();
    let plan = Plan::manual(
        &PRODUCTS[&0xa7],
        &set,
        &set.selected,
        Some(6),
        Some(1),
        &[],
        true,
    )?
    .unwrap();
    Request { plan, focus: None }.apply_on(again(), &mut active)?;
    assert_eq!(device.borrow().values, [TWO, external]);
    assert_eq!(device.borrow().writes.len(), 3);
    Ok(())
}
#[test]
fn manual_edit_preserves_the_original_value_until_a_profile_switch() -> Result<()> {
    manual_edits("Game", "Other")
}

#[test]
fn manual_edits_follow_a_rename_but_not_a_reused_name() -> Result<()> {
    manual_edits("Renamed", "Game")
}

fn manual_edits(active_name: &str, unrelated_name: &str) -> Result<()> {
    use crate::catalog::{Session, Value, buttons};
    let (link, device) = mouse();
    let mut active = BTreeMap::new();
    request()?.apply_on(link, &mut active)?;
    let changed = [1, 1, 104, 0, 0, 0, 0];
    let dpi = buttons::mouse_dpi(&PRODUCTS[&0xa7]).unwrap();
    let edit_link = Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    let mut editor = Session::from_controls(edit_link, vec![(dpi, Value::Dpi(800, 800))], Some(1));
    for id in [81, 82] {
        let target = Target {
            pid: 0xa7,
            id,
            shift: false,
        };
        let profile = if id == 81 {
            active_name
        } else {
            unrelated_name
        };
        let edit = buttons::Edit {
            old: FOUR,
            profile: profile.into(),
            overlay: (id == 81).then(|| "Game".into()),
            binding: Binding::from_report(&changed).unwrap(),
            sequence: None,
            upload: None,
        };
        active
            .get_mut(&0xa7)
            .unwrap()
            .edit(&mut editor, target, edit, None)?;
    }
    let set = Profiles::default();
    let plan = Plan::manual(
        &PRODUCTS[&0xa7],
        &set,
        &set.selected,
        Some(6),
        Some(1),
        &[],
        true,
    )?
    .unwrap();
    let again = Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    Request { plan, focus: None }.apply_on(again, &mut active)?;
    assert_eq!(device.borrow().values, [TWO, changed]);
    Ok(())
}
#[test]
fn reused_macro_id_with_same_name_cannot_be_restored_over_a_live_key() -> Result<()> {
    let (link, device) = mouse();
    let mut active = BTreeMap::new();
    let original = [3, 3, 0, 7, 1, 0, 0];
    device.borrow_mut().values[1] = original;
    request()?.apply_on(link, &mut active)?;
    let again = || Link {
        pid: 0xa7,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    let set = Profiles::default();
    let plan = Plan::manual(
        &PRODUCTS[&0xa7],
        &set,
        &set.selected,
        Some(6),
        Some(1),
        &[],
        true,
    )?
    .unwrap();
    device.borrow_mut().macro_key = 5;
    let result = Request {
        plan: plan.clone(),
        focus: None,
    }
    .apply_on(again(), &mut active);
    assert!(
        result
            .err()
            .unwrap()
            .to_string()
            .contains("missing or changed")
    );
    assert_eq!(device.borrow().values, [FOUR, FOUR]);
    assert_eq!(device.borrow().writes.len(), 2);
    device.borrow_mut().macro_key = 4;
    Request { plan, focus: None }.apply_on(again(), &mut active)?;
    assert_eq!(device.borrow().values, [TWO, original]);
    Ok(())
}
#[test]
fn matching_slot_and_name_do_not_authorize_a_replaced_profile() -> Result<()> {
    for identity in [1, 2] {
        let (link, device) = mouse();
        device.borrow_mut().slot = 2;
        let mut req = request()?;
        req.plan.manual = Some(("Game".into(), Some(2)));
        req.plan.expected_key = Some(Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([identity; 16]),
        });
        let result = req.apply_on(link, &mut BTreeMap::new());
        if identity == 1 {
            assert!(result.err().unwrap().to_string().contains("replaced"));
            assert!(device.borrow().writes.is_empty());
        } else {
            result?;
            assert_eq!(device.borrow().values, [FOUR, FOUR]);
        }
    }
    Ok(())
}
#[test]
fn linked_buttons_restore_only_to_the_original_slot_even_if_the_name_is_reused() -> Result<()> {
    for replacement in [false, true] {
        let (link, device) = mouse();
        device.borrow_mut().slot = 2;
        let mut active = Active::overlay(link, Some(2), Some(6), None)?;
        active.write(request()?.plan.keys, &[])?;
        assert_eq!(device.borrow().values, [FOUR, FOUR]);
        if replacement {
            device.borrow_mut().identity = 3;
            assert!(active.restore().is_err());
            assert_eq!(device.borrow().writes.len(), 2);
        } else {
            active.restore()?;
            assert_eq!(device.borrow().values, [TWO, [0; 7]]);
            assert_eq!(device.borrow().writes.len(), 4);
        }
    }
    Ok(())
}
#[test]
fn wrong_slot_plate_or_unknown_assignment_abort_before_writing() -> Result<()> {
    for test in 0..3 {
        let (link, device) = mouse();
        match test {
            0 => device.borrow_mut().slot = 2,
            1 => device.borrow_mut().plate = 3,
            _ => device.borrow_mut().values[1] = [255, 0, 0, 0, 0, 0, 0],
        }
        assert!(request()?.apply_on(link, &mut BTreeMap::new()).is_err());
        assert!(device.borrow().writes.is_empty());
    }
    Ok(())
}
#[test]
fn lost_ack_restores_the_observed_changes_in_reverse_order() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().lose_ack = true;
    assert!(request()?.apply_on(link, &mut BTreeMap::new()).is_err());
    let state = device.borrow();
    assert_eq!(state.values, [TWO, [0; 7]]);
    assert_eq!(state.writes.len(), 4);
    assert_eq!(state.writes[0], state.writes[3]);
    assert_eq!(state.writes[1], state.writes[2]);
    Ok(())
}
#[test]
fn changed_sibling_prevents_a_second_write_when_undoing_a_paired_edit() -> Result<()> {
    let (mut link, state) = mouse();
    link.pid = 0x90;
    state.borrow_mut().switches = [(9, 0), (9, 1)];
    let target = Target {
        pid: link.pid,
        id: 9,
        shift: false,
    };
    let mut change = Change::capture(&mut link, target, TWO, FOUR)?;
    change.sibling = target.read_layers(&mut link)?.other;
    state.borrow_mut().values = [FOUR, TWO];
    let active = Active {
        link,
        slot: Some(1),
        key: None,
        plate: None,
        driver: false,
        focus: None,
        changed: vec![change],
    };
    assert!(active.restore().is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn restore_leaves_an_external_edit_intact() -> Result<()> {
    let (link, device) = mouse();
    let mut active = Active {
        link,
        slot: Some(1),
        key: None,
        plate: Some(6),
        driver: false,
        focus: None,
        changed: vec![],
    };
    active.write(request()?.plan.keys, &[])?;
    let external = [2, 2, 0, 30, 0, 0, 0];
    device.borrow_mut().values[1] = external;
    assert!(active.restore().is_err());
    assert_eq!(device.borrow().values, [TWO, external]);
    Ok(())
}

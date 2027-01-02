use super::*;
use crate::{link::Transport, product::Assignment};
use anyhow::bail;
use std::{cell::RefCell, rc::Rc};

mod macro_revalidation;

const TWO: [u8; 7] = [2, 1, 0, 31, 0, 0, 0];
const FOUR: [u8; 7] = [2, 2, 0, 33, 0, 0, 0];
struct State {
    values: [[u8; 7]; 2],
    switches: [(u8, u8); 2],
    writes: Vec<u8>,
    slot: u8,
    slot_timeouts: u8,
    identity: u8,
    replace_after_header: bool,
    dpi: [u8; 4],
    plate: u8,
    lose_ack: bool,
    macro_key: u8,
    macro_identity: u8,
    macro_reads: usize,
    during_macro: Option<fn(&mut State)>,
    after_button: Option<fn(&mut State)>,
    driver: u8,
    fixed_siblings: Option<[[u8; 7]; 2]>,
    echoes_both: Option<u8>,
    during_witness: Option<fn(&mut State)>,
    reject_before_send: bool,
    reject_button: Option<u8>,
    slot_on_refusal: Option<u8>,
    receiver: Option<(u16, bool)>,
}
struct Mouse(Rc<RefCell<State>>, [u8; 90]);
impl Transport for Mouse {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.0.borrow().receiver
    }
    fn send_observed(&mut self, b: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        if b[7] < 128 {
            let mut state = self.0.borrow_mut();
            if std::mem::take(&mut state.reject_before_send) {
                // A receiver can refuse the SET before forwarding to its child.
                // An outside edit to the same value is not ours to undo.
                state.values[0] = FOUR;
                bail!("Receiver changed");
            }
            written.set(true);
        }
        self.send(b)
    }
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        let mut state = self.0.borrow_mut();
        let data = match (b[6], b[7]) {
            (0, 0x84) => vec![state.driver, 0],
            (0, 0xb9) => vec![state.plate],
            (5, 0x84) => vec![state.slot],
            (5, 0x88) => {
                assert_eq!(b[8], state.slot);
                let mut data = vec![0; b[5] as usize];
                data[..3].copy_from_slice(&b[8..11]);
                if b[9..11] == [0, 0] {
                    data[5..21].fill(state.identity);
                    data[21..25].copy_from_slice(b"Work");
                    if std::mem::take(&mut state.replace_after_header) {
                        state.identity += 1;
                    }
                }
                data
            }
            (4, 0x85) => [vec![0], state.dpi.to_vec(), vec![0, 0]].concat(),
            (4, 5) => {
                assert_eq!(b[8], 0);
                state.dpi.copy_from_slice(&b[9..13]);
                state.writes.push(b[8]);
                vec![]
            }
            (6, 0x80) => vec![0, u8::from(state.macro_key != 0)],
            (6, 0x8b) => vec![0, 0, 0, 1, 0, 7],
            (6, 0x8c) => {
                let mut data = vec![0; 70];
                data[1] = 7;
                data[6] = state.macro_identity;
                data[26..30].copy_from_slice(b"Heal");
                data
            }
            (6, 0x88) => vec![0, 7, 0, 0, 0, 4],
            (6, 0x89) => {
                state.macro_reads += 1;
                if let Some(change) = state.during_macro {
                    change(&mut state);
                }
                vec![0, 7, 0, 0, 0, 0, 4, 1, state.macro_key, 2, state.macro_key]
            }
            (2, 0x84) => vec![2, state.switches[0].0, state.switches[1].0],
            (2, 0x8c | 0x0c) => {
                assert_eq!((b[5], b[8]), (10, 0));
                let i = state.switches.iter().position(|&s| s == (b[9], b[10]));
                if b[7] == 12 {
                    let i = i.unwrap();
                    state.values[i] = b[11..18].try_into()?;
                    state.writes.push(b[9]);
                    if let Some(change) = state.after_button.take() {
                        change(&mut state);
                    }
                    if state.lose_ack && i == 1 {
                        state.lose_ack = false;
                        bail!("Missing acknowledgment")
                    }
                    vec![]
                } else {
                    if b[9] == state.switches[1].0
                        && let Some(change) = state.during_witness.take()
                    {
                        change(&mut state);
                    }
                    let mut address = b[8..11].to_vec();
                    if state.fixed_siblings.is_some() && state.echoes_both != Some(b[9]) {
                        address[2] = 0;
                    }
                    let action = i.map(|i| state.values[i]).unwrap_or_else(|| {
                        assert!(b[1] < 31 && state.switches.contains(&(b[9], b[10] ^ 1)));
                        state.fixed_siblings.map_or([0; 7], |actions| {
                            actions[usize::from(b[9] == state.switches[1].0)]
                        })
                    });
                    [address, action.to_vec()].concat()
                }
            }
            _ => panic!("unexpected request"),
        };
        let r = &mut self.1;
        *r = [0; 90];
        r[0] = if b[6..8] == [2, 0x0c] && state.reject_button == Some(b[9]) {
            // A matching value can also be an outside edit. The failed
            // command must never give us permission to restore this button.
            state.reject_button = None;
            if let Some(slot) = state.slot_on_refusal.take() {
                state.slot = slot;
            }
            5
        } else if b[6..8] == [5, 0x84] && state.slot_timeouts > 0 {
            state.slot_timeouts -= 1;
            4
        } else {
            2
        };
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
        slot_timeouts: 0,
        identity: 2,
        replace_after_header: false,
        dpi: [3, 32, 3, 32],
        plate: 4,
        lose_ack: false,
        macro_key: 4,
        macro_identity: 1,
        macro_reads: 0,
        during_macro: None,
        after_button: None,
        driver: 0,
        fixed_siblings: None,
        echoes_both: None,
        during_witness: None,
        reject_before_send: false,
        reject_button: None,
        slot_on_refusal: None,
        receiver: None,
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
    for identity in [None, Some([0; 16]), Some([0xff; 16])] {
        let erased = Slot {
            identity,
            ..Slot::named(2, "Game")
        };
        assert!(Plan::confirmed_buttons(p, &set, &[], Some(6), &saved, Some(&erased)).is_none());
    }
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
fn activate_only_supported_clutches_without_changing_the_sensor_or_stored_slot() -> Result<()> {
    for pid in [0x99, 0xaa, 0xab, 0xcc, 0xcd] {
        let p = &PRODUCTS[&pid];
        let mut set = Profiles::default();
        let mut layers = Layers::default();
        for (key, binding) in [
            (
                "DKM_SB_02",
                Binding {
                    value: 400,
                    ..Binding::new(ActionKind::DpiClutch)
                },
            ),
            ("Button4", Binding::from_report(&FOUR).unwrap()),
        ] {
            layers[0].insert(
                key.into(),
                Assignment {
                    binding,
                    name: None,
                },
            );
        }
        set.entries.insert("Imported".into(), layers);
        let activate = |set: &Profiles| Plan::manual(p, set, "Imported", None, Some(1), &[], false);
        let plan = activate(&set)?.unwrap();
        assert_eq!(plan.key_count(), 2);
        assert_eq!(plan.dpi, None);
        let (mut link, mouse) = mouse();
        link.pid = pid;
        mouse.borrow_mut().switches = [(15, 0), (4, 0)];
        Request { plan, focus: None }.apply_on(link, &mut BTreeMap::new())?;
        assert_eq!(mouse.borrow().values, [[6, 5, 5, 1, 144, 1, 144], FOUR]);
        // A portable profile from a higher-DPI device cannot exceed this sensor.
        set.entries.get_mut("Imported").unwrap()[0]
            .get_mut("DKM_SB_02")
            .unwrap()
            .binding
            .value = 50000;
        assert_eq!(activate(&set)?.unwrap().key_count(), 1);
        assert!(Plan::for_profile(p, &set.entries["Imported"], None)?.is_none());
    }
    Ok(())
}
#[test]
fn wired_basilisk_requires_fresh_evidence_in_the_live_bank() -> Result<()> {
    let p = &PRODUCTS[&0x99];
    let mut set = Profiles::default();
    let mut layers = Layers::default();
    layers[1].insert(
        "Button4".into(),
        Assignment {
            binding: Binding::from_report(&FOUR).unwrap(),
            name: None,
        },
    );
    set.entries.insert("Imported".into(), layers);
    let plan = Plan::manual(p, &set, "Imported", None, Some(1), &[], false)?.unwrap();
    for (witness, change_slot, accepted) in [
        (TWO, false, true),
        ([0; 7], false, false),
        (TWO, true, false),
    ] {
        let (mut link, mouse) = mouse();
        link.pid = p.pid;
        {
            let mut state = mouse.borrow_mut();
            state.switches = [(4, 1), (5, 0)];
            state.values = [[0; 7], witness];
            state.fixed_siblings = Some([[0; 7]; 2]);
            if change_slot {
                state.during_witness = Some(|s| s.slot = 2);
            }
        }
        let mut applied = BTreeMap::new();
        let result = Request {
            plan: plan.clone(),
            focus: None,
        }
        .apply_on(link, &mut applied);
        assert_eq!(result.is_ok(), accepted);
        assert_eq!(applied.contains_key(&p.pid), accepted);
        let state = mouse.borrow();
        assert_eq!(state.writes.len(), usize::from(accepted));
        assert_eq!(state.values[0], if accepted { FOUR } else { [0; 7] });
        assert_eq!(state.values[1], witness);
    }
    Ok(())
}
#[test]
fn restoring_a_factory_hypershift_action_keeps_all_five_parameters() -> Result<()> {
    // Distinct synthetic bytes make a lossy translation visible.
    for (pid, old, next) in [
        (0xe2, [12, 5, 1, 2, 3, 4, 5], [0; 7]),
        (0xe3, [17, 1, 89, 0, 0, 0, 0], [2, 2, 0, 17, 0, 0, 0]),
        (0xea, [12, 1, 0, 0, 0, 0, 0], [2, 2, 0, 31, 0, 0, 0]),
        (0xeb, [12, 5, 1, 2, 3, 4, 5], FOUR),
    ] {
        let p = &PRODUCTS[&pid];
        let mut set = Profiles::default();
        let mut layers = Layers::default();
        layers[0].insert(
            "DKM_HYPERSHIFT".into(),
            Assignment {
                binding: Binding::from_report(&next).unwrap(),
                name: None,
            },
        );
        set.entries.insert("Work".into(), layers);
        let plan = Plan::manual(p, &set, "Work", None, Some(2), &[], false)?.unwrap();
        assert_eq!(plan.keys.len(), 1);
        assert_eq!(plan.keys[0].id, 57);
        let (mut link, state) = mouse();
        link.pid = pid;
        let key = Target {
            pid,
            id: 57,
            shift: false,
        };
        assert!(!Target { id: 4, ..key }.can_restore(&old));
        assert!(!Target { pid: 0xa7, ..key }.can_restore(&old));
        assert!(!key.can_restore(&[17, 1, 88, 0, 0, 0, 0]));
        assert!(!key.can_restore(&[17, 1, 89, 1, 0, 0, 0]));
        assert!(!key.can_restore(&[12, 2, 1, 1, 0, 0, 0]));
        assert!(!key.can_restore(&[12, 1, 255, 0, 0, 0, 0]));
        assert!(!key.can_restore(&[22, 4, 0, 1, 0, 0, 0]));
        assert!(Binding::from_report(&old).is_none());
        {
            let mut mouse = state.borrow_mut();
            mouse.switches = [(57, 0), (4, 0)];
            mouse.values = [old, TWO];
            if pid == 0xe3 {
                // A fixed echo on input 57 (#17). Another live switch
                // distinguishes both layers even when 57 is disabled.
                mouse.fixed_siblings = Some([[0; 7]; 2]);
            }
            mouse.slot = 2;
        }
        let mut active = BTreeMap::new();
        Request { plan, focus: None }.apply_on(link, &mut active)?;
        assert_eq!(state.borrow().values, [next, TWO]);
        let plan = Plan::manual(p, &set, &set.selected, None, Some(2), &[], true)?.unwrap();
        let link = Link {
            pid,
            io: Box::new(Mouse(state.clone(), [0; 90])),
        };
        Request { plan, focus: None }.apply_on(link, &mut active)?;
        assert_eq!(state.borrow().values, [old, TWO]);
        assert_eq!(state.borrow().writes, [57, 57]);
        // A lost acknowledgement after the switch changed must undo the
        // exact mode parameters, just as a successful profile return does.
        {
            let mut mouse = state.borrow_mut();
            mouse.switches.swap(0, 1);
            mouse.values.swap(0, 1);
            mouse.lose_ack = true;
            mouse.writes.clear();
        }
        let plan = Plan::manual(p, &set, "Work", None, Some(2), &[], false)?.unwrap();
        let link = Link {
            pid,
            io: Box::new(Mouse(state.clone(), [0; 90])),
        };
        let error = Request { plan, focus: None }
            .apply_on(link, &mut active)
            .err()
            .unwrap();
        assert_eq!(error.downcast_ref::<Step>(), Some(&Step::Write));
        assert_eq!(active[&pid].changed_buttons(), 0);
        assert_eq!(state.borrow().values, [TWO, old]);
        assert_eq!(state.borrow().writes, [57, 57]);
    }
    Ok(())
}

#[test]
fn manual_tilts_address_the_live_switch_and_layer_not_the_output_id() -> Result<()> {
    for pid in [0x8f, 0x90, 0x99] {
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
fn a_timed_out_profile_read_never_guesses_which_bank_is_active() -> Result<()> {
    for pid in [0x00cc, 0x00cd, 0x00d6, 0x00d7, 0xb00a, 0xb00b] {
        let p = &PRODUCTS[&pid];
        let mut set = Profiles::default();
        let mut layers = Layers::default();
        layers[0].insert(
            "RepeatScrollLeft".into(),
            Assignment {
                binding: Binding::from_report(&FOUR).unwrap(),
                name: None,
            },
        );
        set.entries.insert("Work".into(), layers);
        for (slot, timeouts, ok) in [(1, 1, true), (2, 1, false), (1, 10, false)] {
            let plan = Plan::manual(p, &set, "Work", None, Some(1), &[], false)?.unwrap();
            let (mut link, state) = mouse();
            link.pid = pid;
            state.borrow_mut().switches = [(52, 0), (53, 0)];
            state.borrow_mut().slot = slot;
            state.borrow_mut().slot_timeouts = timeouts;
            let result = Request { plan, focus: None }.apply_on(link, &mut BTreeMap::new());
            assert_eq!(result.is_ok(), ok, "{pid:04X}: {:?}", result.err());
            let state = state.borrow();
            assert_eq!(state.slot_timeouts, timeouts.saturating_sub(4));
            assert_eq!(state.writes, if ok { vec![52] } else { vec![] });
        }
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
fn a_game_return_requires_every_original_button_and_the_same_plate_and_slot() -> Result<()> {
    use crate::simulation::with_control_links;
    let routes = radio::Routes::new();
    let slot = Slot::named(1, "Default");
    let external = [1, 1, 105, 0, 0, 0, 0];
    for edit in 0..=4 {
        let (link, device) = mouse();
        let pid = link.pid;
        let mut active = BTreeMap::new();
        let req = request()?;
        let plan = req.plan.clone();
        req.apply_on(link, &mut active)?;
        let again = || Link {
            pid,
            io: Box::new(Mouse(device.clone(), [0; 90])),
        };
        let value = active.remove(&pid).unwrap();
        if edit == 4 {
            device.borrow_mut().values[0] = external;
            with_control_links(vec![again()], || {
                assert!(value.suspend(plan, &routes, &slot).is_err());
            });
            assert_eq!(device.borrow().writes.len(), 2);
            continue;
        }
        with_control_links(vec![again(), again(), again()], || -> Result<()> {
            let archived = value.suspend(plan, &routes, &slot)?;
            value.release(pid, &routes, slot.id)?;
            assert_eq!(device.borrow().values, [TWO, [0; 7]]);
            match edit {
                1 => device.borrow_mut().values[1] = external,
                2 => device.borrow_mut().plate = 1,
                3 => device.borrow_mut().slot = 2,
                _ => {}
            }
            let result = archived.resume(&routes, &slot);
            if edit == 0 {
                result?;
                assert_eq!(device.borrow().values, [FOUR; 2]);
                assert_eq!(device.borrow().writes.len(), 6);
            } else {
                assert!(result.is_err(), "edit {edit}");
                assert_eq!(device.borrow().writes.len(), 4);
                if edit == 1 {
                    assert_eq!(device.borrow().values, [TWO, external]);
                }
            }
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn cancelling_a_partial_game_return_releases_only_restored_buttons() -> Result<()> {
    use crate::simulation::with_control_links;
    let routes = radio::Routes::new();
    let slot = Slot::named(1, "Default");
    let (link, device) = mouse();
    let pid = link.pid;
    let mut active = BTreeMap::new();
    let req = request()?;
    let plan = req.plan.clone();
    req.apply_on(link, &mut active)?;
    let again = || Link {
        pid,
        io: Box::new(Mouse(device.clone(), [0; 90])),
    };
    let value = active.remove(&pid).unwrap();
    with_control_links(vec![again(), again(), again()], || -> Result<()> {
        let archived = value.suspend(plan, &routes, &slot)?;
        value.release(pid, &routes, slot.id)?;
        assert_eq!(device.borrow().values, [TWO, [0; 7]]);
        let result = archived.resume_while(&routes, &slot, || {
            ensure!(device.borrow().writes.len() == 4, "Cancelled");
            Ok(())
        });
        assert!(result.is_err());
        let state = device.borrow();
        assert_eq!(state.values, [TWO, [0; 7]]);
        assert_eq!(state.writes.len(), 6);
        assert_eq!(state.writes[4], state.writes[5]);
        Ok(())
    })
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
fn an_overlay_button_edit_stays_on_the_bank_that_was_activated() -> Result<()> {
    use crate::catalog::{Session, Value, buttons};
    // Activate on a user bank or the unnamed default. The old name in
    // the request is still valid after a local rename.
    type Mutation = fn(&mut State);
    let changes: [(u8, Option<Mutation>); 5] = [
        (2, None),
        (2, Some(|s| s.identity += 1)),
        (2, Some(|s| s.replace_after_header = true)),
        (1, None),
        (1, Some(|s| s.driver = 3)),
    ];
    for (slot, change) in changes {
        let (link, device) = mouse();
        let pid = link.pid;
        device.borrow_mut().slot = slot;
        let mut active = BTreeMap::new();
        let mut req = request()?;
        req.plan.manual = Some(("Game".into(), Some(slot)));
        req.apply_on(link, &mut active)?;
        device.borrow_mut().writes.clear();
        if let Some(change) = change {
            change(&mut device.borrow_mut());
        }
        let dpi = buttons::mouse_dpi(&PRODUCTS[&pid]).unwrap();
        let link = Link {
            pid,
            io: Box::new(Mouse(device.clone(), [0; 90])),
        };
        let mut editor =
            Session::from_controls(link, vec![(dpi, Value::Dpi(800, 800))], Some(slot));
        let edit = buttons::Edit {
            old: FOUR,
            profile: "Renamed".into(),
            overlay: Some("Game".into()),
            binding: Binding::from_report(&TWO).unwrap(),
            sequence: None,
            upload: None,
        };
        let target = Target {
            pid,
            id: 81,
            shift: false,
        };
        let result = active
            .get_mut(&pid)
            .unwrap()
            .edit(&mut editor, target, edit, None);
        let replaced = change.is_some();
        assert_eq!(result.is_err(), replaced, "slot {slot}");
        assert_eq!(device.borrow().writes.len(), usize::from(!replaced));
        assert_eq!(
            key_action(device.borrow().values[0]),
            key_action(if replaced { FOUR } else { TWO })
        );
    }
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
fn local_dpi_stays_with_the_bank_checked_by_profile_selection() -> Result<()> {
    for replaced in [true, false] {
        let (link, device) = mouse();
        device.borrow_mut().slot = 2;
        device.borrow_mut().replace_after_header = replaced;
        let mut plan = Plan::empty(link.pid);
        plan.manual = Some(("Game".into(), Some(2)));
        plan.expected_key = Some(Slot {
            id: 2,
            label: "Work".into(),
            identity: Some([2; 16]),
        });
        plan.dpi = Some([1200; 2]);
        let mut active = BTreeMap::new();
        let result = Request { plan, focus: None }.apply_on(link, &mut active);
        if replaced {
            assert!(result.is_err());
            assert!(active.is_empty());
            assert!(device.borrow().writes.is_empty());
        } else {
            result?;
            assert_eq!(device.borrow().writes, [0]);
            assert_eq!(device.borrow().dpi, [4, 176, 4, 176]);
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
fn fixed_layer_echo_can_confirm_a_noop_but_cannot_grant_a_write() -> Result<()> {
    for (pid, receiver) in [(0xa7, None), (0xa8, None), (0xa8, Some((0xa4, false)))] {
        for (shift, value) in [(false, FOUR), (true, FOUR), (false, TWO)] {
            let (mut link, device) = mouse();
            link.pid = pid;
            {
                let mut s = device.borrow_mut();
                s.receiver = receiver;
                s.switches = [(52, 0), (82, 0)];
                s.values = [value, TWO];
                s.fixed_siblings = Some(s.values);
            }
            let mut profile = request()?;
            profile.plan.pid = pid;
            profile.plan.plate = None;
            profile.plan.keys.truncate(1);
            profile.plan.keys[0].id = 52;
            profile.plan.keys[0].shift = shift;
            let mut profiles = BTreeMap::new();
            let result = profile.apply_on(link, &mut profiles);
            if !shift && value == FOUR {
                result?;
                assert_eq!(profiles[&pid].changed_buttons(), 0);
            } else {
                assert!(format!("{:#}", result.err().unwrap()).contains("fixed layer echo"));
                assert!(profiles.is_empty());
            }
            assert!(device.borrow().writes.is_empty());
        }
    }
    Ok(())
}

#[test]
fn unchanged_tilt_does_not_block_an_independently_verified_button() -> Result<()> {
    let (link, device) = mouse();
    {
        let mut state = device.borrow_mut();
        state.switches[0] = (52, 0);
        state.values = [FOUR, TWO];
        state.fixed_siblings = Some(state.values);
        state.echoes_both = Some(82);
    }
    let mut profile = request()?;
    profile.plan.keys[0].id = 52;
    let mut profiles = BTreeMap::new();
    profile.apply_on(link, &mut profiles)?;
    assert_eq!(profiles[&0xa7].changed_buttons(), 1);
    assert_eq!(device.borrow().writes, [82]);
    Ok(())
}

#[test]
fn v2_failed_layer_proof_cannot_claim_an_external_change_for_rollback() -> Result<()> {
    let (link, device) = mouse();
    {
        let mut state = device.borrow_mut();
        state.fixed_siblings = Some([FOUR, TWO]);
        state.during_witness = Some(|s| s.values[0] = FOUR);
    }
    let mut profile = request()?;
    profile.plan.keys.retain(|k| k.id == 81);
    assert!(profile.apply_on(link, &mut BTreeMap::new()).is_err());
    let state = device.borrow();
    assert!(state.during_witness.is_none());
    assert_eq!(state.values[0], FOUR);
    assert!(state.writes.is_empty());
    Ok(())
}

#[test]
fn v2_slow_layer_proof_rechecks_slot_plate_and_mode_before_applying_or_undoing() -> Result<()> {
    let cases: [fn(&mut State); 4] = [
        |s| s.plate = 3,
        |s| s.driver = 3,
        |s| s.slot = 1,
        |s| s.identity += 1,
    ];
    for change in cases {
        for undo in [false, true] {
            let (link, device) = mouse();
            {
                let mut state = device.borrow_mut();
                state.slot = 2;
                state.fixed_siblings = Some([FOUR, TWO]);
                state.during_witness = Some(change);
            }
            let mut active = Active::overlay(link, Some(2), Some(6), None)?;
            if undo {
                active.changed.push(Change {
                    target: Target {
                        pid: 0xa7,
                        id: 81,
                        shift: false,
                    },
                    old: FOUR,
                    new: TWO,
                    sibling: Some(FOUR),
                    original_macro: None,
                });
                assert!(active.restore().is_err());
            } else {
                let mut keys = request()?.plan.keys;
                keys.retain(|k| k.id == 81);
                assert!(active.write(keys, &[]).is_err());
                assert!(active.changed.is_empty());
            }
            let state = device.borrow();
            assert!(state.during_witness.is_none());
            assert!(state.writes.is_empty());
            assert_eq!(state.values[0], TWO);
        }
    }
    Ok(())
}

#[test]
fn v2_expired_game_lease_cannot_authorize_a_write_after_the_layer_check() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().fixed_siblings = Some([FOUR, TWO]);
    device.borrow_mut().during_witness = Some(|_| {});
    // Expired leases reject without asking the OS which window is focused.
    let game = crate::foreground::Target {
        app: "mock".into(),
        window: 0,
    };
    let source = radio::InputSource {
        arrival: crate::catalog::units::Unit::new(link.pid, b"mouse", 1),
        child: None,
    };
    let mut active = Active::overlay(
        link,
        Some(1),
        Some(6),
        Some((game, std::sync::Weak::new(), source)),
    )?;
    let mut keys = request()?.plan.keys;
    keys.retain(|k| k.id == 81);
    active.write(keys, &[])?;
    let state = device.borrow();
    assert!(state.during_witness.is_none());
    assert!(state.writes.is_empty() && active.changed.is_empty());
    Ok(())
}

#[test]
fn v2_editor_rechecks_the_actual_receiver_after_a_layer_proof() -> Result<()> {
    use crate::catalog::{Session, Value, buttons};
    let (mut link, device) = mouse();
    link.pid = 0xa8;
    {
        let mut state = device.borrow_mut();
        state.fixed_siblings = Some([FOUR, TWO]);
        state.receiver = Some((0xa4, false));
        state.during_witness = Some(|s| s.receiver = Some((0xf1, false)));
    }
    let dpi = buttons::mouse_dpi(&PRODUCTS[&link.pid]).unwrap();
    let mut session = Session(
        Some((link, vec![(dpi, Value::Dpi(800, 800))])),
        None,
        Some(1),
        None,
    );
    let target = Target {
        pid: 0xa8,
        id: 81,
        shift: false,
    };
    let edit = buttons::Edit {
        old: TWO,
        binding: Binding::from_report(&FOUR).unwrap(),
        profile: "Game".into(),
        overlay: None,
        sequence: None,
        upload: None,
    };
    let error = session.button(target, Some(edit)).unwrap_err();
    assert_eq!(error.to_string(), "Device route changed");
    assert!(device.borrow().during_witness.is_none());
    assert!(device.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn v2_held_handle_can_restore_outside_its_scope_but_not_for_a_different_arrival() -> Result<()> {
    use crate::catalog::units::{Scope, Unit};
    for (pid, receiver, changed) in [
        (0xa7, None, false),
        (0xa7, None, true),
        (0xa8, Some(0xf1), false),
        (0xa8, Some(0xf1), true),
    ] {
        let (mut link, device) = mouse();
        link.pid = pid;
        device.borrow_mut().receiver = receiver.map(|rx| (rx, false));
        let physical = receiver.unwrap_or(pid);
        let active = Scope::Device(Unit::new(physical, b"port", 1)).run(|| {
            let mut active = Active::overlay(link, Some(1), Some(6), None)?;
            let mut keys = request()?.plan.keys;
            keys.retain(|k| k.id == 81);
            active.write(keys, &[])?;
            Ok::<_, anyhow::Error>(active)
        })?;
        assert_eq!(device.borrow().writes, [81]);
        if changed {
            let replacement = Scope::Device(Unit::new(physical, b"port", 2));
            assert!(replacement.run(|| active.restore()).is_err());
            assert_eq!(device.borrow().writes, [81]);
        } else {
            // A keyboard joining the same dock does not change the mouse.
            device.borrow_mut().receiver = receiver.map(|rx| (rx, true));
            active.restore()?;
            assert_eq!(device.borrow().writes, [81, 81]);
            assert_eq!(device.borrow().values[0], TWO);
        }
    }
    Ok(())
}

#[test]
fn v2_ambiguous_set_after_layer_proof_restores_only_the_sent_button() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().fixed_siblings = Some([FOUR, FOUR]);
    device.borrow_mut().lose_ack = true;
    let mut profile = request()?;
    profile.plan.keys.retain(|k| k.id == 82);
    let result = profile.apply_on(link, &mut BTreeMap::new());
    assert!(result.is_err());
    let state = device.borrow();
    assert!(!state.lose_ack);
    assert_eq!(state.writes, [82, 82]);
    assert_eq!(state.values, [TWO, [0; 7]]);
    Ok(())
}

#[test]
fn refused_dispatch_does_not_restore_a_button_the_mouse_never_received() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().reject_before_send = true;
    let mut profile = request()?;
    profile.plan.keys.retain(|k| k.id == 81);
    assert!(profile.apply_on(link, &mut BTreeMap::new()).is_err());
    let state = device.borrow();
    assert!(!state.reject_before_send);
    assert_eq!(state.values[0], FOUR);
    assert!(state.writes.is_empty());
    Ok(())
}

#[test]
fn rejecting_the_first_button_preserves_the_status_without_claiming_a_restore() -> Result<()> {
    let (link, device) = mouse();
    let pid = link.pid;
    device.borrow_mut().reject_button = Some(81);
    device.borrow_mut().slot_on_refusal = Some(2);
    let mut profiles = BTreeMap::new();
    let error = request()?.apply_on(link, &mut profiles).err().unwrap();
    assert_eq!(error.downcast_ref::<Step>(), Some(&Step::Write));
    let status = error.downcast_ref::<crate::link::DeviceStatus>().unwrap();
    assert_eq!(status.code_for(pid), Some(5));
    assert!(!format!("{error:#}").contains("Could not verify restoration"));
    assert_eq!(device.borrow().writes, [81]);
    assert!(profiles.is_empty());
    Ok(())
}

#[test]
fn rejected_set_keeps_its_status_when_a_slot_change_also_blocks_recovery() -> Result<()> {
    let (link, device) = mouse();
    let pid = link.pid;
    device.borrow_mut().reject_button = Some(82);
    device.borrow_mut().slot_on_refusal = Some(2);
    let mut profiles = BTreeMap::new();
    let error = request()?.apply_on(link, &mut profiles).err().unwrap();
    assert!(format!("{error:#}").contains("Could not verify restoration"));
    assert_eq!(error.downcast_ref::<Step>(), Some(&Step::Write));
    let status = error.downcast_ref::<crate::link::DeviceStatus>().unwrap();
    assert_eq!(status.code_for(pid), Some(5));
    assert_eq!(device.borrow().writes, [81, 82]);
    assert!(profiles.is_empty());
    Ok(())
}
#[test]
fn rejecting_a_second_button_restores_only_the_first() -> Result<()> {
    let (link, device) = mouse();
    device.borrow_mut().reject_button = Some(82);
    let error = request()?
        .apply_on(link, &mut BTreeMap::new())
        .err()
        .unwrap();
    assert_eq!(error.downcast_ref::<Step>(), Some(&Step::Write));
    let state = device.borrow();
    assert_eq!(state.writes, [81, 82, 81]);
    assert_eq!(state.values, [TWO, FOUR]);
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
        route: LiveRoute::capture(&link),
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
        route: LiveRoute::capture(&link),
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

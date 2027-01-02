use super::*;
use crate::{bindings::Binding, link::Transport};
use std::{cell::RefCell, rc::Rc};

mod cycle;

const MOUSE_PID: u16 = 0xa7;
const KEYBOARD_PID: u16 = 0x257;
type AlterRead = fn(usize, &mut [u8; 90]);
type AlterMacro = fn(&mut State, &mut [u8; 90]);

#[derive(Default)]
struct State {
    flash: Option<Link>,
    macro_reads: usize,
    on_macro_read: Option<AlterMacro>,
    inventories: usize,
    actions: BTreeMap<[u8; 3], [u8; 7]>,
    writes: Vec<[u8; 10]>,
    reads: Vec<(u8, [u8; 3])>,
    alter_read: Option<AlterRead>,
    corrupt_at: Option<usize>,
    last_write_mode: bool,
    clobber_sibling: bool,
    bad_layer: bool,
    via: Option<u16>,
    allow_live: bool,
    lose_ack: bool,
    reads_after_loss: usize,
    extra_ids: Vec<u8>,
}

struct Device {
    pid: u16,
    state: Rc<RefCell<State>>,
    reply: [u8; 90],
}

impl Transport for Device {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.state.borrow().via.map(|id| (id, false))
    }
    fn send(&mut self, cmd: &[u8; 90]) -> Result<()> {
        let mut state = self.state.borrow_mut();
        if cmd[6] == 6 {
            assert_eq!(cmd[1], spec(self.pid).unwrap().tx);
            let flash = state.flash.as_mut().expect("Unexpected macro access");
            flash.io.send(cmd)?;
            self.reply = flash.io.recv()?;
            if cmd[7] == 0x89 {
                state.macro_reads += 1;
                if let Some(alter) = state.on_macro_read {
                    alter(&mut state, &mut self.reply);
                    self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
                }
            }
            return Ok(());
        }
        self.reply = *cmd;
        self.reply[0] = 2;
        if matches!(
            self.pid,
            0x60 | TRINITY | 0x8f | 0x90 | 0x96 | 0x99 | MOUSE_PID | 0xa8 | 0xe2 | 0xe3
        ) && cmd[6] != 2
        {
            match (cmd[1], cmd[5], cmd[6], cmd[7]) {
                (tx, 4, 0, 0x87) => {
                    assert_eq!(
                        tx,
                        match self.pid {
                            0x60 => 0x3f,
                            TRINITY => 0xff,
                            _ => 0x1f,
                        }
                    );
                    self.reply[8..12].copy_from_slice(&[1, 2, 3, 4]);
                }
                (tx, 2, 0, 0x84) => assert_eq!(tx, spec(self.pid).unwrap().tx),
                (tx, 1, 5, 0x84) => {
                    assert_eq!(tx, spec(self.pid).unwrap().tx);
                    self.reply[8] = 1;
                }
                _ => panic!("Unexpected diagnostic command"),
            }
        } else {
            assert_eq!(cmd[6], 2);
            if cmd[7] == 0x8c
                && (matches!(self.pid, TRINITY | 0x8f | 0x90 | MOUSE_PID | 0xa8)
                    || (matches!(
                        (self.pid, cmd[8]),
                        (0x60, 1..=5) | (0x96, 1) | (0x99, 0) | (0xe3, 0..=5)
                    ) && state.via.is_none()))
            {
                assert!(cmd[1] < 31);
            } else {
                assert_eq!(cmd[1], spec(self.pid).unwrap().tx);
            }
        }
        if cmd[6] == 2 && cmd[7] == 0x84 {
            state.inventories += 1;
            assert_eq!(cmd[5], 80);
            match self.pid {
                0x60 => {
                    self.reply[8..21].copy_from_slice(&[12, 1, 2, 3, 4, 5, 6, 7, 11, 12, 14, 9, 10])
                }
                TRINITY => self.reply[8..14].copy_from_slice(&[5, 1, 11, 12, 52, 53]),
                0xe2 | 0xe3 => {
                    let mut ids = vec![1, 3, 14];
                    ids.extend_from_slice(&state.extra_ids);
                    self.reply[8] = ids.len() as u8;
                    self.reply[9..9 + ids.len()].copy_from_slice(&ids);
                }
                0x8f | 0x90 | 0x99 => self.reply[8..13].copy_from_slice(&[4, 1, 3, 9, 10]),
                0x96 | MOUSE_PID | 0xa8 => {
                    let mut ids = if self.pid == 0x96 {
                        vec![1, 3, 64, 65]
                    } else {
                        vec![1, 64, 65]
                    };
                    ids.extend_from_slice(&state.extra_ids);
                    self.reply[8] = ids.len() as u8;
                    self.reply[9..9 + ids.len()].copy_from_slice(&ids);
                }
                _ => panic!("Unexpected button inventory"),
            }
        } else if cmd[6] == 2 {
            let expected = match self.pid {
                0x60 | TRINITY | 0x8f | 0x90 | 0x96 | 0x99 | MOUSE_PID | 0xa8 | 0xe2 | 0xe3
                | 0xa4c => 0x0c,
                0x266 => 0x12,
                _ => 0x0d,
            };
            assert_eq!((cmd[5], cmd[7] & 0x7f), (10, expected));
            let address: [u8; 3] = cmd[8..11].try_into()?;
            if self.pid == 0xa4c {
                assert_eq!(address[2], 0);
            }
            if cmd[7] & 0x80 == 0 {
                assert!(address[0] != 0 || state.allow_live);
                state.writes.push(cmd[8..18].try_into()?);
                state.actions.insert(address, cmd[11..18].try_into()?);
                if state.lose_ack {
                    self.reply[0] = 4;
                }
                if state.clobber_sibling {
                    let [slot, id, layer] = address;
                    state.actions.entry([slot, id, layer ^ 1]).or_default()[2] ^= 1;
                }
            } else {
                if state.lose_ack && !state.writes.is_empty() {
                    state.reads_after_loss += 1;
                }
                state.reads.push((cmd[1], address));
                let record = state.actions.get(&address).copied().unwrap_or_default();
                self.reply[11..18].copy_from_slice(&record);
                if let Some(alter) = state.alter_read {
                    alter(state.reads.len(), &mut self.reply);
                }
                if state.corrupt_at == Some(state.reads.len()) {
                    self.reply[13] ^= 1;
                }
                if state.last_write_mode
                    && let Some(last) = state.writes.iter().rev().find(|w| w[..2] == address[..2])
                {
                    self.reply[10] = last[2];
                }
                if state.bad_layer {
                    self.reply[10] ^= 1;
                }
            }
        }
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}

#[test]
fn trinity_discards_delayed_layers_then_requires_two_fresh_matching_reads() -> Result<()> {
    let (mut link, state) = device(TRINITY);
    let mut layers = edit("RepeatScrollLeft", ActionKind::Mouse, 104);
    layers[1] = edit("RepeatScrollRight", ActionKind::Mouse, 105)[0].clone();
    state.borrow_mut().alter_read = Some(|n, reply| {
        // The first shifted GET gets the previous Standard reply. The second
        // GET for the next switch also returns an old layer and stale action.
        if matches!(n, 3 | 7) {
            reply[10] ^= 1;
            reply[11..18].copy_from_slice(&[3, 3, 0, 32, 1, 0, 0]);
        }
    });
    let plan = review_stored(&mut link, 0, 1, &layers)?;
    assert_eq!(plan.len(), 2);
    {
        let state = state.borrow();
        assert!(state.writes.is_empty());
        let reads = &state.reads;
        assert_eq!(reads.len(), 11);
        assert!(reads.windows(2).all(|pair| pair[0].0 != pair[1].0));
        assert!(reads[2..5].iter().all(|r| r.1 == [1, 52, 1]));
        assert!(reads[5..9].iter().all(|r| r.1 == [1, 53, 0]));
    }
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(
        state.borrow().writes,
        [
            [1, 52, 0, 1, 1, 104, 0, 0, 0, 0],
            [1, 53, 1, 1, 1, 105, 0, 0, 0, 0],
        ]
    );
    Ok(())
}

#[test]
fn trinity_never_writes_on_ambiguous_or_malformed_tilt_reads() {
    let layers = edit("RepeatScrollLeft", ActionKind::Mouse, 104);
    let faults: [AlterRead; 9] = [
        |_, b| b[8] = 2,
        |_, b| b[9] = 53,
        |_, b| b[10] ^= 1,
        |_, b| b[10] |= 0x80,
        |_, b| b[5] = 2,
        |_, b| b[5] = 9,
        |_, b| b[12] = 6,
        |n, b| b[13] = n as u8,
        |n, b| match n {
            1 => b[13] = 100,
            2 => b[10] ^= 1,
            _ => (),
        },
    ];
    for alter in faults {
        let (mut link, state) = device(TRINITY);
        state.borrow_mut().alter_read = Some(alter);
        assert!(review_stored(&mut link, 0, 1, &layers).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    let (mut link, state) = device(TRINITY);
    let plan = review_stored(&mut link, 0, 1, &layers).unwrap();
    state.borrow_mut().alter_read = Some(|_, b| b[10] = 0);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(reserved(&mut link, 0, &[1]).is_err());
    assert!(state.borrow().writes.is_empty());
}

// Issue #17, firmware 1.2.0.0. The trace only reported selector bytes.
// Use synthetic actions so independent values can be checked on both layers.
fn fixed_mode(_: usize, reply: &mut [u8; 90]) {
    match reply[8] {
        1 => reply[10] = 1,
        2 => reply[10] = 0,
        _ => (),
    }
}

#[test]
fn basilisk_v4_receiver_checks_both_actions_before_writing_the_profile_button() -> Result<()> {
    // #17 reported [1, 14, 1] -> [1, 14, 0] on the 00E3 receiver.
    // The actions are simulated. Retain the requested layers, not the echo.
    let (mut link, state) = device(0xe3);
    let normal = [2, 2, 0, 4, 0, 0, 0];
    let shifted = [2, 2, 0, 5, 0, 0, 0];
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(|_, b| {
            if b[9] == 14 {
                b[10] = 0
            }
        });
        st.actions.insert([1, 14, 0], normal);
        st.actions.insert([1, 14, 1], shifted);
        st.last_write_mode = true;
    }
    let key = "DKM_SB_01";
    let mut layers = Layers::default();
    layers[1] = edit(key, ActionKind::Shortcut, 6)[0].clone();
    let plan = review_stored(&mut link, 0x1f, 1, &layers)?;
    assert!(state.borrow().writes.is_empty());
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    let buttons = snapshot_keys(&mut link, 1, &mut vec![])?;
    assert_eq!(buttons[0][key].binding.value, 4);
    assert_eq!(buttons[1][key].binding.value, 6);
    let st = state.borrow();
    assert_eq!(st.actions[&[1, 14, 0]], normal);
    assert_eq!(st.writes, [[1, 14, 1, 2, 2, 0, 6, 0, 0, 0]]);
    assert!(st.reads.iter().all(|(tx, a)| *tx < 31 && a[0] == 1));
    Ok(())
}

#[test]
fn basilisk_v4_receiver_rechecks_evidence_in_the_same_saved_bank() -> Result<()> {
    let (mut link, state) = device(0xe3);
    let edit = edit("DKM_SB_01", ActionKind::Shortcut, 6);
    let click = [1, 1, 3, 0, 0, 0, 0];
    let alternate = [2, 2, 0, 5, 0, 0, 0];
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(|_, b| b[10] = 0);
        st.actions.insert([1, 14, 0], click);
        st.actions.insert([1, 14, 1], click);
        st.actions.insert([1, 3, 0], click);
        st.actions.insert([1, 3, 1], click);
        st.actions.insert([2, 3, 0], click);
        st.actions.insert([2, 3, 1], alternate);
    }
    assert!(review_stored(&mut link, 0x1f, 1, &edit).is_err());
    state.borrow_mut().actions.insert([1, 3, 1], alternate);
    let plan = review_stored(&mut link, 0x1f, 1, &edit)?;
    state.borrow_mut().actions.insert([1, 3, 1], click);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
    assert!(state.borrow().reads.iter().all(|(_, a)| a[0] == 1));
    Ok(())
}

#[test]
fn basilisk_v4_live_hypershift_uses_only_the_live_bank() -> Result<()> {
    use crate::catalog::buttons::Target;
    let (mut link, state) = device(0xe3);
    let key = Target {
        pid: link.pid,
        id: 57,
        shift: false,
    };
    let old = [17, 1, 89, 0, 0, 0, 0];
    let other = [2, 2, 0, 127, 0, 0, 0];
    {
        let mut st = state.borrow_mut();
        st.extra_ids.push(57);
        st.alter_read = Some(zero_mode);
        st.actions.insert([0, 57, 0], old);
        st.actions.insert([0, 57, 1], old);
        st.actions.insert([1, 3, 1], other);
    }
    // #17 reported [0,57,1] -> [0,57,0]. Actions are synthetic.
    assert_eq!(key.inspect(&mut link)?, old);
    assert_eq!(key.unowned_change(&mut link, old)?, None);
    assert!(key.live_read(&mut link).is_err());
    assert!(key.unowned_change(&mut link, other).is_err());
    state.borrow_mut().actions.insert([0, 3, 1], other);
    assert_eq!(key.live_read(&mut link)?.action, old);
    state.borrow_mut().actions.remove(&[0, 3, 1]);
    assert!(key.live_read(&mut link).is_err());
    {
        let st = state.borrow();
        assert!(st.reads.iter().all(|(tx, a)| *tx < 31 && a[0] == 0));
        assert!(st.writes.is_empty());
    }
    state.borrow_mut().actions.insert([0, 57, 1], other);
    let reading = key.live_read(&mut link)?;
    assert_eq!(reading.action, old);
    assert_eq!(reading.other, Some(other));
    let report = crate::catalog::Session::from_controls(link, vec![], Some(1))
        .button_layer_diagnostic()
        .unwrap();
    assert!(report.contains("Input 57, slot 0: fixed mode 0, different actions"));
    assert!(report.contains("Input 57 layer 0: live format recognized"));
    assert!(report.contains("Input 14, slot 1: fixed mode 0"));
    assert!(!report.contains("127"));
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn factory_button_evidence_is_bound_to_model_and_input() {
    let profiles = edit("DKM_SB_01", ActionKind::Profile, 4);
    let (mut link, state) = device(0xe3);
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(zero_mode);
        st.extra_ids.extend([57, 96, 106, 128]);
    }
    for (pid, id, key) in [
        (0xe3, 14, 80),
        (0xe3, 57, 89),
        (0xe3, 96, 82),
        (0xe3, 106, 84),
        (0xe3, 128, 210),
        (0xa7, 14, 80),
        (0xa8, 109, 87),
        (0x99, 15, 81),
        (0x96, 96, 82),
        (0x60, 14, 80),
    ] {
        let raw = [17, 1, key, 0, 0, 0, 0];
        assert!(selectors::different(pid, id, raw, [0; 7]));
        assert!(!selectors::different(pid, 3, raw, [0; 7]));
        assert!(!selectors::different(
            pid,
            id,
            [17, 2, key, 0, 0, 0, 0],
            [0; 7]
        ));
        assert!(!selectors::different(
            pid,
            id,
            [17, 1, key, 0, 0, 1, 0],
            [0; 7]
        ));
        assert!(!selectors::different(pid, id, raw, raw));
    }
    assert!(!selectors::different(
        0x96,
        14,
        [17, 1, 80, 0, 0, 0, 0],
        [0; 7]
    ));
    // A factory action on a different button can verify the same bank.
    for (id, valid) in [(3, false), (57, true)] {
        state
            .borrow_mut()
            .actions
            .insert([2, id, 0], [17, 1, 89, 0, 0, 0, 0]);
        assert_eq!(review_stored(&mut link, 0x1f, 2, &profiles).is_ok(), valid);
        state.borrow_mut().actions.clear();
    }
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn basilisk_v4_button_check_reports_only_the_selectors() {
    let (link, state) = device(0xe3);
    let mut st = state.borrow_mut();
    st.alter_read = Some(|_, b| b[10] = 0);
    st.actions.insert([1, 14, 0], [2, 2, 0, 212, 0, 0, 0]);
    st.actions.insert([1, 14, 1], [1, 1, 3, 0, 0, 0, 0]);
    drop(st);
    let session = crate::catalog::Session::from_controls(link, vec![], Some(1));
    let text = session.button_layer_diagnostic().unwrap();
    assert!(
        text.contains("[1, 14, 1] verified pair (fixed mode)"),
        "{text}"
    );
    assert!(!text.contains("212"));
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn basilisk_v4_receiver_does_not_relax_wired_relayed_or_out_of_range_reads() -> Result<()> {
    for (pid, slot, via) in [
        (0xe2, 0, None),
        (0xe2, 1, None),
        (0xe3, 6, None),
        (0xe3, 0, Some(0xf1)),
        (0xe3, 1, Some(0xf1)),
    ] {
        let (mut link, state) = device(pid);
        let route = Route::new(&PRODUCTS[&pid], *spec(pid).unwrap())?;
        let mut st = state.borrow_mut();
        st.via = via;
        st.alter_read = Some(|_, b| b[10] = 0);
        st.actions.insert([slot, 14, 0], [2, 2, 0, 4, 0, 0, 0]);
        st.actions.insert([slot, 14, 1], [2, 2, 0, 5, 0, 0, 0]);
        drop(st);
        assert!(route.layers(&mut link, slot, 14).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn naga_x_exports_and_patches_slot_one_only_with_verified_layers() -> Result<()> {
    let (mut link, state) = device(0x96);
    let click = [1, 1, 3, 0, 0, 0, 0];
    let alternate = [2, 2, 0, 5, 0, 0, 0];
    let edit = edit("ScrollButton", ActionKind::Mouse, 104);
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(fixed_mode);
        for layer in 0..=1 {
            st.actions.insert([1, 3, layer], click);
        }
        st.actions.insert([1, 64, 0], [2, 2, 0, 4, 0, 0, 0]);
        st.actions.insert([1, 64, 1], alternate);
    }
    let saved = snapshot_keys(&mut link, 1, &mut vec![])?;
    for layer in &saved {
        assert_eq!(layer["ScrollButton"].binding.value, 3);
    }
    let plan = review_stored(&mut link, 0x1f, 1, &edit)?;
    // The only independently distinguishable key changed since review.
    state.borrow_mut().actions.insert([1, 64, 0], alternate);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(snapshot_keys(&mut link, 1, &mut vec![]).is_err());
    assert!(state.borrow().writes.is_empty());
    state
        .borrow_mut()
        .actions
        .insert([1, 64, 0], [2, 2, 0, 4, 0, 0, 0]);
    state.borrow_mut().last_write_mode = true;
    let plan = review_stored(&mut link, 0x1f, 1, &edit)?;
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    let st = state.borrow();
    assert_eq!(st.writes, [[1, 3, 0, 1, 1, 104, 0, 0, 0, 0]]);
    assert_eq!(st.actions[&[1, 3, 1]], click);
    assert!(
        st.reads
            .iter()
            .all(|(tx, address)| *tx < 31 && address[0] == 1)
    );
    Ok(())
}

#[test]
fn naga_x_exports_verified_side_buttons_without_guessing_the_scroll_layers() -> Result<()> {
    // #53, wired 1.0.3.0. The capture contains just modes, not actions.
    // Scroll click always reported 1. Side buttons always reported 0,
    // with independent actions on 64..=73 and equal actions on 74 and 75.
    let (mut link, state) = device(0x96);
    {
        let mut st = state.borrow_mut();
        st.extra_ids.extend(66..=75);
        st.alter_read = Some(|_, b| b[10] = u8::from(b[9] == 3));
        for layer in 0..=1 {
            st.actions.insert([1, 3, layer], [1, 1, 3, 0, 0, 0, 0]);
            for id in 64..=75 {
                let key = if layer == 1 && id < 74 { 5 } else { 4 };
                st.actions.insert([1, id, layer], [2, 2, 0, key, 0, 0, 0]);
            }
        }
    }
    let mut warnings = vec![];
    let saved = snapshot_keys(&mut link, 1, &mut warnings)?;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Scroll click") && warnings[0].contains("HyperShift"));
    for (layer, map) in saved.iter().enumerate() {
        assert!(!map.contains_key("ScrollButton"));
        assert_eq!(map.len(), 12);
        assert_eq!(map["KEY_1"].binding.value, 4 + layer as u16);
        assert_eq!(map["KEY_EQUAL"].binding.value, 4);
    }
    validate_stored(0x96, &saved)?;
    let unsafe_edit = edit("ScrollButton", ActionKind::Mouse, 104);
    assert!(review_stored(&mut link, 0x1f, 1, &unsafe_edit).is_err());
    assert!(state.borrow().writes.is_empty());
    let mut requested = edit("KEY_1", ActionKind::Mouse, 104);
    requested[0].extend(unsafe_edit[0].clone());
    requested[1].extend(unsafe_edit[0].clone());
    let mut excluded = vec![];
    let reviewed = review_profile(&mut link, 0x1f, 1, &requested, Some(&mut excluded))?;
    assert_eq!(excluded, warnings);
    assert_eq!(reviewed.len(), 1);
    for input in &PRODUCTS[&0x96].layout().buttons {
        assert_eq!(reviewed.includes(input, false), input.id == "KEY_1");
        assert!(!reviewed.includes(input, true));
    }
    assert!(state.borrow().writes.is_empty());
    reviewed.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    let st = state.borrow();
    assert_eq!(st.writes, [[1, 64, 0, 1, 1, 104, 0, 0, 0, 0]]);
    assert!(st.reads.iter().all(|(_, a)| a[0] == 1));
    Ok(())
}

#[test]
fn mixed_mode_export_and_review_abort_if_a_report_is_malformed_or_changes() {
    for corrupt in [false, true] {
        let (mut link, state) = device(0x96);
        {
            let mut st = state.borrow_mut();
            st.actions.insert([1, 64, 1], [2, 2, 0, 5, 0, 0, 0]);
            st.alter_read = Some(if corrupt {
                |_, b| {
                    b[10] = u8::from(b[9] == 3);
                    if b[9] == 65 {
                        b[9] = 64;
                    }
                }
            } else {
                |n, b| {
                    b[10] = u8::from(b[9] == 3);
                    // Scroll click changed during the search for another pair.
                    if b[9] == 3 && n > 7 {
                        b[11] = 1;
                    }
                }
            });
        }
        let mut warnings = vec![];
        let error = snapshot_keys(&mut link, 1, &mut warnings).unwrap_err();
        let reason = if corrupt {
            // The transport rejects a mismatched address before the layer check.
            "No matching reply"
        } else {
            "The mouse button changed"
        };
        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert!(warnings.is_empty());
        state.borrow_mut().reads.clear();
        let mut request = edit("ScrollButton", ActionKind::Mouse, 104);
        request[0].extend(edit("KEY_1", ActionKind::Mouse, 104)[0].clone());
        let result = review_profile(&mut link, 0x1f, 1, &request, Some(&mut warnings));
        let Err(error) = result else {
            panic!("a suspect reply must stop review");
        };
        assert!(format!("{error:#}").contains(reason), "{error:#}");
        assert!(warnings.is_empty());
        assert!(state.borrow().writes.is_empty());
    }
}

#[test]
fn naga_x_diagnostic_shows_slot_one_layer_evidence_without_actions() {
    let (link, state) = device(0x96);
    state.borrow_mut().alter_read = Some(fixed_mode);
    state
        .borrow_mut()
        .actions
        .insert([1, 64, 1], [2, 2, 0, 112, 0, 0, 0]);
    let summary = crate::catalog::Session::from_controls(link, vec![], None)
        .button_layer_diagnostic()
        .unwrap();
    assert!(summary.contains("[1, 3, 0] fixed mode, no independent difference"));
    assert!(summary.contains("[1, 64, 1] verified pair (fixed mode)"));
    assert!(!summary.contains("112"));
    assert!(state.borrow().reads.iter().all(|(_, a)| a[0] == 1));
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn naga_x_rejects_unstable_inverted_live_or_relayed_selectors() -> Result<()> {
    let (mut link, state) = device(0x96);
    let route = Route::new(&PRODUCTS[&link.pid], *spec(link.pid).unwrap())?;
    state
        .borrow_mut()
        .actions
        .insert([1, 3, 1], [1, 1, 3, 0, 0, 0, 0]);
    state.borrow_mut().alter_read = Some(fixed_mode);
    state.borrow_mut().corrupt_at = Some(7);
    assert!(route.layers(&mut link, 1, 3).is_err());
    state.borrow_mut().alter_read = Some(|_, b| b[10] ^= 1);
    assert!(route.layers(&mut link, 1, 3).is_err());
    state.borrow_mut().alter_read = Some(|_, b| b[10] = 1);
    assert!(route.layers(&mut link, 0, 3).is_err());
    state.borrow_mut().via = Some(0xa4);
    assert!(route.layers(&mut link, 1, 3).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn naga_pro_scroll_click_keeps_the_shifted_action_and_never_guesses_free_macro_ids() -> Result<()> {
    for pid in [0x8f, 0x90] {
        let (mut link, state) = device(pid);
        let shifted = [1, 1, 105, 0, 0, 0, 0];
        state.borrow_mut().actions.insert([1, 3, 1], shifted);
        state.borrow_mut().alter_read = Some(fixed_mode);
        let layers = edit("ScrollButton", ActionKind::Mouse, 104);
        let review = review_stored(&mut link, 0x1f, 1, &layers)?;
        assert!(state.borrow().writes.is_empty());
        assert!(state.borrow().reads.windows(2).all(|r| r[0].0 != r[1].0));
        review.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
        assert_eq!(state.borrow().writes, [[1, 3, 0, 1, 1, 104, 0, 0, 0, 0]]);
        assert_eq!(state.borrow().actions[&[1, 3, 1]], shifted);
        // Another input still has indistinguishable selector replies.
        assert!(snapshot_keys(&mut link, 1, &mut vec![]).is_err());
        for id in [1, 9, 10] {
            state.borrow_mut().actions.insert([1, id, 1], shifted);
        }
        // Independently verified actions can be exported. New macro
        // allocation must still require the exact layer selector.
        let saved = snapshot_keys(&mut link, 1, &mut vec![])?;
        assert_eq!(saved[0]["ScrollButton"].binding.value, 104);
        assert_eq!(saved[1]["ScrollButton"].binding.value, 105);
        assert!(reserved(&mut link, 0x1f, &[1]).is_err());
        assert_eq!(state.borrow().writes.len(), 1);
    }
    Ok(())
}

#[test]
fn naga_fixed_selector_refuses_equal_actions_and_unverifiable_edits() -> Result<()> {
    for pid in [0x8f, 0x90] {
        for slot in [1, 2] {
            let (mut link, state) = device(pid);
            state.borrow_mut().alter_read = Some(fixed_mode);
            let layers = edit("ScrollButton", ActionKind::Mouse, 104);
            assert!(review_stored(&mut link, 0x1f, slot, &layers).is_err());
            state
                .borrow_mut()
                .actions
                .insert([slot, 3, 0], [1, 1, 104, 0, 0, 0, 0]);
            state
                .borrow_mut()
                .actions
                .insert([slot, 3, 1], [1, 2, 104, 0, 0, 0, 0]);
            assert!(review_stored(&mut link, 0x1f, slot, &layers).is_err());
            state
                .borrow_mut()
                .actions
                .insert([slot, 3, 0], [1, 1, 105, 0, 0, 0, 0]);
            assert!(review_stored(&mut link, 0x1f, slot, &layers).is_err());
            state
                .borrow_mut()
                .actions
                .insert([slot, 3, 1], [1, 1, 9, 0, 0, 0, 0]);
            let mut both = layers.clone();
            both[1] = layers[0].clone();
            assert!(review_stored(&mut link, 0x1f, slot, &both).is_err());
            assert!(state.borrow().writes.is_empty());
            // Equal actions remain valid on strictly echoed selectors.
            state.borrow_mut().alter_read = None;
            review_stored(&mut link, 0x1f, slot, &both)?.commit(
                &mut link,
                &BTreeMap::new(),
                |_| Ok(()),
            )?;
            assert_eq!(state.borrow().writes.len(), 2);
        }
    }
    Ok(())
}

#[test]
fn button_diagnostic_compares_live_and_saved_wheels_without_disclosing_actions() {
    for pid in [0x8f, 0x90, 0x99] {
        let (link, state) = device(pid);
        state
            .borrow_mut()
            .actions
            .insert([0, 9, 0], [3, 3, 212, 213, 214, 0, 0]);
        let report = crate::catalog::Session::from_controls(link, vec![], Some(1))
            .button_layer_diagnostic()
            .unwrap();
        assert!(report.contains("Input 9 layer 0: live differs from slot 1"));
        assert!(report.contains("Input 9 layer 1: live matches slot 1"));
        assert!(!report.contains("212"));
        assert!(state.borrow().writes.is_empty());
    }
}

#[test]
fn trinity_stored_actions_follow_requested_layer_even_when_mode_is_fixed() -> Result<()> {
    for (slot, id, key, layer) in [
        (1, 52, "RepeatScrollLeft", 0),
        (2, 53, "RepeatScrollRight", 1),
        (2, 11, "DKM_M_01", 1),
    ] {
        let (mut link, state) = device(TRINITY);
        let other = [slot, id, 1 - layer];
        let sibling = [1, 1, 105, 0, 0, 0, 0];
        {
            let mut state = state.borrow_mut();
            state.alter_read = Some(fixed_mode);
            state.last_write_mode = true;
            state.actions.insert(other, sibling);
        }
        let mut layers = edit(key, ActionKind::Mouse, 104);
        layers.swap(0, layer as usize);
        let plan = review_stored(&mut link, 0, slot, &layers)?;
        {
            let state = state.borrow();
            assert!(state.writes.is_empty());
            assert_eq!(state.reads.len(), 7);
            assert!(state.reads.windows(2).all(|r| r[0].0 != r[1].0));
            assert_eq!(state.reads[5].1, [slot, id, 1]);
            assert_eq!(state.reads[6].1, [slot, id, 0]);
        }
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
        assert_eq!(
            state.borrow().writes,
            [[slot, id, layer, 1, 1, 104, 0, 0, 0, 0]]
        );
        assert_eq!(state.borrow().actions[&other], sibling);
        let saved = snapshot_keys(&mut link, slot, &mut vec![])?;
        assert_eq!(saved[layer as usize][key].binding.value, 104);
        assert_eq!(saved[(1 - layer) as usize][key].binding.value, 105);
        assert_eq!(state.borrow().writes.len(), 1);
    }
    Ok(())
}

#[test]
fn fixed_mode_requires_both_stable_actions_and_never_authorizes_a_live_read() {
    let layers = edit("DKM_M_01", ActionKind::Mouse, 104);
    for n in 1..=7 {
        let (mut link, state) = device(TRINITY);
        state.borrow_mut().alter_read = Some(fixed_mode);
        state.borrow_mut().corrupt_at = Some(n);
        assert!(review_stored(&mut link, 0, 2, &layers).is_err(), "GET {n}");
        assert!(state.borrow().writes.is_empty());
    }
    let (mut link, state) = device(TRINITY);
    state.borrow_mut().alter_read = Some(|_, reply| reply[10] = 0);
    assert!(reserved(&mut link, 0, &[1, 2]).is_err());
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn trinity_stops_after_one_write_if_the_other_action_changes() -> Result<()> {
    let (mut link, state) = device(TRINITY);
    state.borrow_mut().alter_read = Some(fixed_mode);
    state.borrow_mut().clobber_sibling = true;
    let mut layers = edit("DKM_M_01", ActionKind::Mouse, 104);
    layers[1] = edit("DKM_M_01", ActionKind::Mouse, 105)[0].clone();
    let plan = review_stored(&mut link, 0, 2, &layers)?;
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert_eq!(state.borrow().writes, [[2, 11, 0, 1, 1, 104, 0, 0, 0, 0]]);
    Ok(())
}

#[test]
fn trinity_reserves_all_ids_including_delayed_replies() -> Result<()> {
    let (mut link, state) = device(TRINITY);
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(|n, reply| {
            fixed_mode(n, reply);
            if n == 1 {
                reply[10] = 1;
                reply[11..18].copy_from_slice(&[3, 2, 0, 31, 0, 0, 0]);
            }
        });
        for (slot, layer, id) in [(1, 0, 41), (1, 1, 42), (2, 0, 43), (2, 1, 44)] {
            st.actions.insert([slot, 52, layer], [3, 2, 0, id, 0, 0, 0]);
        }
    }
    assert_eq!(
        reserved(&mut link, 0, &[1, 2])?,
        BTreeSet::from([31, 41, 42, 43, 44])
    );
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn trinity_diagnostic_checks_dpi_and_tilts_and_never_prints_actions() {
    use crate::catalog::Session;
    let (link, state) = device(TRINITY);
    state.borrow_mut().alter_read = Some(|_, b| {
        b[11..18].copy_from_slice(&[3, 3, 212, 213, 214, 0, 0]);
        if b[9] == 52 {
            b[10] = 0;
        }
    });
    let summary = Session::from_controls(link, vec![], Some(1))
        .button_layer_diagnostic()
        .unwrap();
    assert!(summary.contains("firmware 1.2.3.4, mode standalone"));
    assert!(summary.contains("[1, 52, 0] verified"));
    assert!(summary.contains("[1, 52, 1] verified pair (fixed mode)"));
    assert!(summary.contains("[1, 11, 1] verified"));
    assert!(summary.contains("[1, 12, 0] verified"));
    assert!(summary.contains("[1, 53, 0] verified"));
    assert!(summary.contains("[1, 53, 1] verified"));
    assert!(!summary.contains("212"));
    assert!(state.borrow().writes.is_empty());
    let (link, state) = device(0x00aa);
    assert!(
        Session::from_controls(link, vec![], Some(1))
            .button_layer_diagnostic()
            .is_none()
    );
    assert!(state.borrow().reads.is_empty());
}

fn device(pid: u16) -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State::default()));
    (
        Link {
            pid,
            io: Box::new(Device {
                pid,
                state: state.clone(),
                reply: [0; 90],
            }),
        },
        state,
    )
}

fn edit(key: &str, kind: ActionKind, value: u16) -> Layers {
    let mut binding = Binding::new(kind);
    binding.value = value;
    let mut layers = Layers::default();
    layers[0].insert(
        key.to_owned(),
        Assignment {
            binding,
            name: kind.is_macro().then(|| "Example".into()),
        },
    );
    layers
}

#[test]
fn controller_outputs_use_the_keypads_key_report_and_preserve_both_layers() -> Result<()> {
    let pid = crate::catalog::onboard::joystick::PID;
    let (mut link, state) = device(pid);
    let p = &PRODUCTS[&pid];
    let mut layers = edit("KEY_A", ActionKind::Controller, 32);
    layers[1] = edit("KEY_A", ActionKind::Controller, 134)[0].clone();
    let plan = review_stored(&mut link, 0, 3, &layers)?;
    assert!(state.borrow().writes.is_empty());
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(
        state.borrow().writes,
        [
            [3, 31, 0, 16, 1, 32, 0, 0, 0, 0],
            [3, 31, 1, 16, 1, 134, 0, 0, 0, 0],
        ]
    );
    let exported = snapshot_keys(&mut link, 3, &mut vec![])?;
    for i in 0..=1 {
        assert_eq!(exported[i]["KEY_A"], layers[i]["KEY_A"]);
    }
    let outputs: Vec<_> = crate::bindings::input::CONTROLLER
        .iter()
        .filter_map(|&(id, _)| crate::product::defaults::controller_name(p, id).map(|_| id))
        .collect();
    assert_eq!(outputs.len(), 24);
    for id in outputs {
        validate_stored(pid, &edit("KEY_A", ActionKind::Controller, id))?;
    }
    for (model, key, output) in [
        (pid, "KEY_A", 16),
        (pid, "KEY_A", 58),
        (pid, "KEY_A", 59),
        (pid, "KEY_ID_RIGHT_STICK_BTN", 32),
        (pid, "DKM_KEYPAD_103", 32),
        (0x02cf, "KEY_A", 32),
        (0x0244, "KEY_A", 32),
    ] {
        assert!(validate_stored(model, &edit(key, ActionKind::Controller, output)).is_err());
    }
    Ok(())
}

#[test]
fn a_desktop_macro_cannot_be_written_as_an_onboard_macro() {
    for pid in [0xc0, 0xc1] {
        let layers = edit("Button4", ActionKind::MacroRepeat, 0);
        let error = validate_stored(pid, &layers).unwrap_err().to_string();
        assert!(error.contains("save its shortcut"), "{error}");
    }
}

#[test]
fn stored_inputs_have_unique_addresses_and_enforce_model_navigation() {
    for p in PRODUCTS.values() {
        let Some(&s) = spec(p.pid) else { continue };
        let mut ids = BTreeSet::new();
        let mut first = None;
        for b in p.layout().buttons.iter().filter(|b| b.editable(p)) {
            let Some(id) = physical(p, s, b) else {
                assert!(
                    matches!(p.family, "Keyboard" | "Keypad"),
                    "Missing input {} on {}",
                    b.id,
                    p.name
                );
                continue;
            };
            assert!(ids.insert(id), "Aliased input {} on {}", b.id, p.name);
            first.get_or_insert(&b.id);
        }
        let key = first.unwrap_or_else(|| panic!("No stored inputs on {}", p.name));
        for &(value, _) in crate::bindings::SLOTS {
            let layers = edit(key, ActionKind::Profile, value);
            assert_eq!(
                validate_stored(p.pid, &layers).is_ok(),
                s.permits(value),
                "Profile action {value} on {}",
                p.name
            );
        }
    }
}

#[test]
fn cycle_writes_only_reviewed_slot_and_preserves_both_thresholds() {
    for pid in [KEYBOARD_PID, 0x266] {
        let (mut link, state) = device(pid);
        if pid == 0x266 {
            state
                .borrow_mut()
                .actions
                .insert([2, 31, 0], [86, 144, 0, 0, 0, 0, 0]);
        }
        let layers = edit("KEY_A", ActionKind::Profile, 4);
        let plan = review_stored(&mut link, 0, 2, &layers).unwrap();
        assert_eq!(plan.len(), 1);
        let resolved = BTreeMap::new();
        assert!(
            plan.commit(&mut link, &resolved, |_| bail!("Slot changed"))
                .is_err()
        );
        assert!(state.borrow().writes.is_empty());
        plan.commit(&mut link, &resolved, |_| Ok(())).unwrap();
        let action = if pid == 0x266 {
            [2, 31, 0, 86, 144, 7, 1, 4, 0, 0]
        } else {
            [2, 31, 0, 7, 1, 4, 0, 0, 0, 0]
        };
        assert_eq!(state.borrow().writes, [action]);
        review_stored(&mut link, 0, 2, &layers)
            .unwrap()
            .commit(&mut link, &resolved, |_| Ok(()))
            .unwrap();
        assert_eq!(state.borrow().writes.len(), 1);
    }
}

#[test]
fn slot_six_accepts_navigation_but_not_reserved_firmware_shortcuts() {
    let (mut link, state) = device(0x2a6);
    let mut layers = edit("KEY_HOME", ActionKind::Profile, 4);
    review_stored(&mut link, 0, 6, &layers)
        .unwrap()
        .commit(&mut link, &BTreeMap::new(), |_| Ok(()))
        .unwrap();
    assert_eq!(state.borrow().writes, [[6, 80, 0, 7, 1, 4, 0, 0, 0, 0]]);
    layers.swap(0, 1);
    assert!(validate_stored(link.pid, &layers).is_err());
    assert!(validate_stored(link.pid, &edit("KEY_A", ActionKind::ProfileSlot, 2)).is_err());
    assert!(validate_stored(0x2cc, &edit("KEY_A", ActionKind::ProfileSlot, 5)).is_ok());
}

#[test]
fn controllers_have_only_one_layer_and_little_endian_media() {
    let (mut link, state) = device(0xa4c);
    let mut layers = edit("BUTTON_M1", ActionKind::Media, 0xe2);
    review_stored(&mut link, 0, 3, &layers)
        .unwrap()
        .commit(&mut link, &BTreeMap::new(), |_| Ok(()))
        .unwrap();
    assert_eq!(state.borrow().writes, [[3, 16, 0, 10, 2, 0xe2, 0, 0, 0, 0]]);
    layers.swap(0, 1);
    assert!(validate_stored(link.pid, &layers).is_err());
}

#[test]
fn rejects_stale_sibling_wrong_echo_missing_controls_and_numeric_macros() {
    let (mut link, state) = device(MOUSE_PID);
    let tx = spec(link.pid).unwrap().tx;
    let layers = edit("side-3-KEY_2", ActionKind::Profile, 4);
    assert!(review_stored(&mut link, tx, 0, &layers).is_err());
    assert!(review_stored(&mut link, tx, 6, &layers).is_err());
    assert!(review_stored(&mut link, tx ^ 1, 2, &layers).is_err());
    assert!(
        review_stored(
            &mut link,
            tx,
            2,
            &edit("side-2-KEY_2", ActionKind::Disabled, 0)
        )
        .is_err()
    );
    assert!(validate_stored(link.pid, &edit("side-3-KEY_2", ActionKind::MacroHeld, 11)).is_err());
    assert!(validate_stored(link.pid, &edit("LeftClick", ActionKind::Disabled, 0)).is_err());
    assert!(validate_stored(KEYBOARD_PID, &edit("KEY_A", ActionKind::ProfileSlot, 1)).is_err());
    state.borrow_mut().bad_layer = true;
    assert!(review_stored(&mut link, tx, 2, &layers).is_err());
    state.borrow_mut().bad_layer = false;
    let plan = review_stored(&mut link, tx, 2, &layers).unwrap();
    state
        .borrow_mut()
        .actions
        .insert([2, 65, 1], [1, 1, 3, 0, 0, 0, 0]);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn reserves_live_and_stored_references_and_resolves_local_names() {
    let (mut link, state) = device(MOUSE_PID);
    let tx = spec(link.pid).unwrap().tx;
    state
        .borrow_mut()
        .actions
        .insert([0, 65, 1], [15, 2, 1, 7, 0, 0, 0]);
    state
        .borrow_mut()
        .actions
        .insert([2, 1, 0], [4, 2, 0, 9, 0, 0, 0]);
    assert_eq!(
        reserved(&mut link, tx, &[1, 2]).unwrap(),
        BTreeSet::from([263, 9])
    );
    let mut layers = edit("side-3-KEY_2", ActionKind::MacroRepeat, 0);
    layers[1] = layers[0].clone();
    let plan = review_stored(&mut link, tx, 2, &layers).unwrap();
    assert_eq!(plan.macro_names(), ["Example"]);
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
    let seq = crate::bindings::Sequence {
        name: "Example".into(),
        steps: vec![crate::bindings::Step::Down(4), crate::bindings::Step::Up(4)],
    };
    state.borrow_mut().flash = Some(crate::simulation::mock(false));
    let (bytes, count) = seq.encode_and_count().unwrap();
    let stamp = link.upload_into(0x102, &seq, &bytes, count).unwrap();
    let resolved = BTreeMap::from([(seq.name, ResolvedMacro { id: 0x102, stamp })]);
    plan.commit(&mut link, &resolved, |_| Ok(())).unwrap();
    assert_eq!(
        state.borrow().writes,
        [
            [2, 65, 0, 3, 3, 1, 2, 1, 0, 0],
            [2, 65, 1, 3, 3, 1, 2, 1, 0, 0]
        ]
    );
    state
        .borrow_mut()
        .actions
        .insert([1, 65, 0], [0xff, 0, 0, 0, 0, 0, 0]);
    assert!(reserved(&mut link, tx, &[1, 2]).is_err());
}

#[test]
fn analog_assignment_and_press_depth_share_a_profile_without_overwriting_each_other() -> Result<()>
{
    use crate::catalog::onboard::actuation::{Key, Plan, Tuning};
    let (mut link, state) = device(0x266);
    state
        .borrow_mut()
        .actions
        .insert([2, 31, 0], [105, 93, 1, 2, 0, 4, 0]);
    state
        .borrow_mut()
        .actions
        .insert([2, 31, 1], [105, 105, 1, 2, 0, 6, 0]);
    let mut keys = review_stored(&mut link, 0, 2, &edit("KEY_A", ActionKind::Profile, 4))?;
    let depth = Tuning {
        keys: BTreeMap::from([(
            "KEY_A".into(),
            Key {
                release: None,
                point: Some(36),
                rapid: None,
            },
        )]),
        ..Default::default()
    };
    let plan = Plan::review(&mut link, 2, &depth)?;
    let mut settings = crate::product::Profiles::default();
    depth.save(
        settings
            .preferences
            .entry(settings.selected.clone())
            .or_default(),
    );
    let options = crate::catalog::onboard::analog::project(&PRODUCTS[&link.pid], &settings);
    let review = options.review(&mut link, 2)?;
    review.expect_press(&mut keys)?;
    assert_eq!(plan.summary.len(), 1);
    assert!(state.borrow().writes.is_empty());
    review.commit(&mut link, |_| Ok(()))?;
    keys.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(
        state.borrow().writes,
        [
            [2, 31, 0, 255, 243, 1, 2, 0, 4, 0],
            [2, 31, 1, 255, 255, 1, 2, 0, 6, 0],
            [2, 31, 0, 255, 243, 7, 1, 4, 0, 0]
        ]
    );
    Ok(())
}

#[test]
fn swapped_function_keys_use_the_shifted_address_without_touching_media() {
    for pid in [0x2c4, 0x2cd] {
        let (mut link, state) = device(pid);
        let mut keys = edit("KEY_F2", ActionKind::Shortcut, 5);
        keys.swap(0, 1);
        let plan = review_stored(&mut link, 0, 1, &keys).unwrap();
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .unwrap();
        assert_eq!(state.borrow().writes.len(), 1);
        assert_eq!(&state.borrow().writes[0][..3], &[1, 113, 1]);
    }
}

#[test]
fn verifying_a_live_switch_decodes_the_assignment_after_both_depths() -> Result<()> {
    let (mut l, state) = device(0x266);
    let mut data = [0u8; 7];
    data[..2].copy_from_slice(&[160, 149]);
    let key = Binding {
        kind: ActionKind::Shortcut,
        value: 4,
        ..Default::default()
    }
    .encode()?;
    data[2..].copy_from_slice(&key[..5]);
    state.borrow_mut().actions.insert([1, 9, 0], data);
    verify_key(&mut l, 1, 9, 4)?;
    assert!(verify_key(&mut l, 1, 9, 5).is_err());
    state.borrow_mut().bad_layer = true;
    assert!(verify_key(&mut l, 1, 9, 4).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

fn zero_mode(_: usize, reply: &mut [u8; 90]) {
    reply[10] = 0;
}

#[test]
fn v2_fixed_mode_requires_a_different_switch_in_this_bank() -> Result<()> {
    use crate::catalog::buttons::Target;
    let normal = [2, 2, 0, 4, 0, 0, 0];
    let shift = [2, 2, 0, 5, 0, 0, 0];
    let next = [2, 2, 0, 6, 0, 0, 0];
    for (pid, via) in [
        (0xa7, None),
        (0xa8, None),
        (0xa8, Some(0x00a4)),
        (0xa8, Some(0x00cf)),
        (0xa8, Some(0x00f1)),
    ] {
        let (mut link, state) = device(pid);
        {
            let mut state = state.borrow_mut();
            state.via = via;
            state.alter_read = Some(zero_mode);
            state.allow_live = true;
            for layer in 0..=1 {
                state.actions.insert([0, 65, layer], normal);
                state.actions.insert([0, 64, layer], normal);
            }
            // A different slot with good data cannot validate this bank.
            state.actions.insert([1, 64, 1], shift);
        }
        let target = Target {
            pid,
            id: 65,
            shift: true,
        };
        assert!(target.live_read(&mut link).is_err());
        // Neither stale padding nor a changed length proves the selector.
        for insufficient in [[2, 1, 0, 4, 0, 0, 0], [2, 2, 0, 4, 0, 0, 1]] {
            state.borrow_mut().actions.insert([0, 64, 1], insufficient);
            assert!(target.live_read(&mut link).is_err());
        }
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().actions.insert([0, 64, 1], shift);
        let before = target.live_read(&mut link)?;
        assert_eq!(before.action, normal);
        assert_eq!(before.other, Some(normal));
        assert_eq!(
            target.prepare(&mut link, before, next)?.send(&mut link)?,
            next
        );
        assert_eq!(state.borrow().actions[&[0, 65, 0]], normal);
        // Restoring the same assignment on both layers is safe only if
        // another independent difference remains on this mouse.
        state.borrow_mut().actions.insert([0, 64, 1], normal);
        let before = target.live_read(&mut link)?;
        assert!(target.prepare(&mut link, before, normal).is_err());
        assert_eq!(state.borrow().writes.len(), 1);
        state.borrow_mut().actions.insert([0, 64, 1], shift);
        let before = target.live_read(&mut link)?;
        assert_eq!(
            target.prepare(&mut link, before, normal)?.send(&mut link)?,
            normal
        );
        let state = state.borrow();
        assert_eq!(state.writes.len(), 2);
        assert!(state.writes.iter().all(|row| row[..3] == [0, 65, 1]));
        assert!(state.reads.iter().all(|(tx, a)| *tx < 31 && a[0] == 0));
    }
    Ok(())
}

#[test]
fn a_stored_macro_must_survive_the_fixed_selector_proof() -> Result<()> {
    use crate::bindings::{Sequence, Step};
    let seq = Sequence {
        name: "Example".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    };
    let (bytes, count) = seq.encode_and_count()?;
    let layers = edit("side-3-KEY_2", ActionKind::MacroRepeat, 0);
    let action = [3, 3, 0, 1, 1, 0, 0];
    let shortcut = [2, 2, 0, 4, 0, 0, 0];
    for fixed in [false, true] {
        // The original or projected pair can need a witness, even on a no-op.
        for (current, other) in [(shortcut, shortcut), (shortcut, action), (action, action)] {
            for fault in ["none", "macro", "sibling"] {
                let (mut link, state) = device(MOUSE_PID);
                {
                    let mut s = state.borrow_mut();
                    s.flash = Some(crate::simulation::mock(false));
                    s.alter_read = fixed.then_some(zero_mode);
                    s.actions.insert([2, 64, 1], shortcut);
                    s.actions.insert([2, 65, 0], current);
                    s.actions.insert([2, 65, 1], other);
                }
                let stamp = link.upload_into(1, &seq, &bytes, count)?;
                let resolved = BTreeMap::from([(seq.name.clone(), ResolvedMacro { id: 1, stamp })]);
                let plan = review_stored(&mut link, 0x1f, 2, &layers)?;
                {
                    let mut s = state.borrow_mut();
                    s.reads.clear();
                    s.macro_reads = 0;
                    s.inventories = 0;
                    s.on_macro_read = match fault {
                        "macro" => Some(|s, reply| {
                            if s.reads.iter().any(|(_, address)| address[1] == 64) {
                                // Same ID, metadata and length. Only the events changed.
                                reply[15..19].copy_from_slice(&[1, 5, 2, 5]);
                            }
                        }),
                        "sibling" => Some(|s, _| {
                            s.actions.insert([2, 65, 1], [0; 7]);
                        }),
                        _ => None,
                    };
                }
                let result = plan.commit(&mut link, &resolved, |_| Ok(()));
                let s = state.borrow();
                let blocked = fault == "sibling" || (fixed && fault == "macro");
                assert_eq!(
                    result.is_err(),
                    blocked,
                    "{fixed} {current:?} {other:?} {fault}"
                );
                assert_eq!(s.macro_reads, 1);
                if blocked || current == action {
                    assert!(s.writes.is_empty());
                } else {
                    assert_eq!(s.writes, [[2, 65, 0, 3, 3, 0, 1, 1, 0, 0]]);
                }
                if fault == "none" {
                    let counts = match (fixed, current == action, other == action) {
                        (false, true, _) => (4, 1),
                        (false, false, _) => (8, 1),
                        (true, true, _) => (30, 4),
                        (true, false, false) => (37, 4),
                        (true, false, true) => (53, 6),
                    };
                    assert_eq!((s.reads.len(), s.inventories), counts);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn v2_fixed_mode_never_reuses_a_review_for_the_write_or_a_macro_upload() -> Result<()> {
    for slot in [1, 2] {
        let (mut link, state) = device(MOUSE_PID);
        let layers = edit("side-3-KEY_2", ActionKind::Shortcut, 6);
        let original = [2, 2, 0, 4, 0, 0, 0];
        let different = [1, 1, 8, 0, 0, 0, 0];
        {
            let mut st = state.borrow_mut();
            st.alter_read = Some(zero_mode);
            for layer in 0..=1 {
                st.actions.insert([slot, 65, layer], original);
                st.actions.insert([slot, 64, layer], original);
            }
        }
        assert!(review_stored(&mut link, 0x1f, slot, &layers).is_err());
        state.borrow_mut().actions.insert([slot, 64, 1], different);
        let plan = review_stored(&mut link, 0x1f, slot, &layers)?;
        state.borrow_mut().actions.insert([slot, 64, 1], original);
        assert!(
            plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
                .is_err()
        );
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().actions.insert([slot, 64, 1], different);
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
        assert_eq!(state.borrow().writes, [[slot, 65, 0, 2, 2, 0, 6, 0, 0, 0]]);
        assert_eq!(state.borrow().actions[&[slot, 65, 1]], original);
        let snapshot = snapshot_keys(&mut link, slot, &mut vec![])?;
        assert_eq!(snapshot[0]["side-3-KEY_2"].binding.value, 6);
        assert_eq!(snapshot[1]["side-3-KEY_2"].binding.value, 4);
        assert!(reserved(&mut link, 0x1f, &[slot]).is_err());
        assert_eq!(state.borrow().writes.len(), 1);
    }
    Ok(())
}

#[test]
fn v2_diagnostic_is_read_only_on_direct_and_receiver_routes() {
    for (pid, via) in [(0x00a7, None), (0x00a8, None), (0x00a8, Some(0x00a4))] {
        let (link, state) = device(pid);
        state.borrow_mut().via = via;
        state.borrow_mut().alter_read = Some(zero_mode);
        state
            .borrow_mut()
            .actions
            .insert([1, 65, 1], [3, 3, 212, 213, 214, 0, 0]);
        let report = crate::catalog::Session::from_controls(link, vec![], Some(1))
            .button_layer_diagnostic()
            .unwrap();
        assert!(report.contains("[1, 65, 1] verified pair (fixed mode)"));
        assert!(report.contains("[0, 65, 1] fixed mode, no independent difference"));
        assert!(!report.contains("212"));
        assert!(state.borrow().writes.is_empty());
    }
    for (pid, via) in [(0x00a7, 0x00a4), (0x00a8, 0xffff), (0x90, 0x00a4)] {
        let (link, state) = device(pid);
        state.borrow_mut().via = Some(via);
        assert!(
            crate::catalog::Session::from_controls(link, vec![], Some(1))
                .button_layer_diagnostic()
                .is_none()
        );
        assert!(state.borrow().reads.is_empty());
    }
}

#[test]
fn ordinary_v2_display_does_not_approve_a_write_on_flat_banks() -> Result<()> {
    use crate::catalog::buttons::Target;
    let (mut link, state) = device(MOUSE_PID);
    state.borrow_mut().alter_read = Some(zero_mode);
    let target = Target {
        pid: MOUSE_PID,
        id: 65,
        shift: false,
    };
    assert_eq!(target.inspect(&mut link)?, [0; 7]);
    assert_eq!(state.borrow().reads.len(), 2);
    assert!(target.live_read(&mut link).is_err());
    let shifted = Target {
        shift: true,
        ..target
    };
    assert!(shifted.inspect(&mut link).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn v2_review_rejects_two_changes_that_would_erase_all_layer_evidence() -> Result<()> {
    let (mut link, state) = device(MOUSE_PID);
    let mut changes = edit("side-3-KEY_1", ActionKind::Shortcut, 6);
    changes[0].append(&mut edit("side-3-KEY_2", ActionKind::Shortcut, 6)[0]);
    {
        let mut st = state.borrow_mut();
        st.alter_read = Some(zero_mode);
        for id in [64, 65] {
            st.actions.insert([1, id, 0], [2, 2, 0, 4, 0, 0, 0]);
            st.actions.insert([1, id, 1], [2, 2, 0, 6, 0, 0, 0]);
        }
    }
    let result = review_stored(&mut link, 0x1f, 1, &changes);
    assert!(matches!(result, Err(e) if e.to_string().contains("Cannot distinguish")));
    changes[0].remove("side-3-KEY_2");
    review_stored(&mut link, 0x1f, 1, &changes)?;
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn v2_rechecks_a_late_sibling_but_never_trusts_a_third_action_or_a_changing_echo() -> Result<()> {
    use crate::catalog::buttons::Target;
    const NORMAL: [u8; 7] = [1, 1, 4, 0, 0, 0, 0];
    const SHIFTED: [u8; 7] = [2, 2, 0, 5, 0, 0, 0];
    let next = [1, 1, 5, 0, 0, 0, 0];
    fn delayed(i: usize, reply: &mut [u8; 90]) {
        zero_mode(i, reply);
        if i == 7 {
            reply[11..18].copy_from_slice(&SHIFTED);
        }
    }
    // GET 7 is the Standard recheck after the three fixed-mode HyperShift
    // replies and one reverse confirmation. Only GETs 8–13 can repair it.
    let cases: [(AlterRead, bool); 6] = [
        (delayed, true),
        (
            |i, b| {
                zero_mode(i, b);
                if i == 7 {
                    b[12] = 2;
                }
            },
            true,
        ),
        (
            |i, b| {
                zero_mode(i, b);
                if i == 7 {
                    b[13] = 9;
                }
            },
            false,
        ),
        (
            |i, b| {
                zero_mode(i, b);
                if i == 7 {
                    b[10] = 1;
                }
            },
            false,
        ),
        (
            |i, b| {
                delayed(i, b);
                if i == 8 {
                    b[11..18].copy_from_slice(&SHIFTED);
                }
            },
            false,
        ),
        (
            |i, b| {
                delayed(i, b);
                if i == 10 {
                    b[13] ^= 1;
                }
            },
            false,
        ),
    ];
    for (pid, via) in [(0xa7, None), (0xa8, None), (0xa8, Some(0xa4))] {
        for (alter, safe) in cases {
            let (mut link, state) = device(pid);
            {
                let mut st = state.borrow_mut();
                st.via = via;
                st.extra_ids = vec![4];
                st.allow_live = true;
                st.alter_read = Some(alter);
                st.actions.insert([0, 4, 0], NORMAL);
                st.actions.insert([0, 4, 1], SHIFTED);
            }
            let target = Target {
                pid,
                id: 4,
                shift: false,
            };
            let before = target.live_read(&mut link);
            assert!(state.borrow().writes.is_empty());
            if safe {
                let before = before?;
                assert_eq!(state.borrow().reads.len(), 13);
                assert_eq!(before.other, Some(SHIFTED));
                assert_eq!(
                    target.prepare(&mut link, before, next)?.send(&mut link)?,
                    next
                );
                assert_eq!(state.borrow().actions[&[0, 4, 1]], SHIFTED);
                assert_eq!(state.borrow().writes.len(), 1);
            } else {
                assert!(before.is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn v2_reverse_length_recovery_already_finishes_the_reverse_pass() -> Result<()> {
    for (pid, via) in [
        (0xa7, None),
        (0xa8, None),
        (0xa8, Some(0xa4)),
        (0xa8, Some(0xcf)),
        (0xa8, Some(0xf1)),
    ] {
        let (mut link, state) = device(pid);
        let normal = [1, 1, 4, 0, 0, 0, 0];
        let shifted = [2, 2, 0, 5, 0, 0, 0];
        {
            let mut st = state.borrow_mut();
            st.via = via;
            st.actions.insert([0, 4, 0], normal);
            st.actions.insert([0, 4, 1], shifted);
            st.alter_read = Some(|i, b| {
                zero_mode(i, b);
                if i == 6 {
                    b[12] = 1;
                }
            });
        }
        let target = crate::catalog::buttons::Target {
            pid,
            id: 4,
            shift: true,
        };
        let pair = target.live_read(&mut link)?;
        assert_eq!((pair.action, pair.other), (shifted, Some(normal)));
        let layers = state
            .borrow()
            .reads
            .iter()
            .map(|(_, a)| a[2])
            .collect::<Vec<_>>();
        assert_eq!(layers, [0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 1, 0]);
        assert!(state.borrow().writes.is_empty());
        // A change on that final Standard GET must still reject the whole read.
        state.borrow_mut().reads.clear();
        state.borrow_mut().corrupt_at = Some(12);
        assert!(target.live_read(&mut link).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn v2_searches_past_other_echo_modes_without_using_them_as_evidence() -> Result<()> {
    use crate::catalog::buttons::Target;
    let (mut link, state) = device(0xa7);
    let normal = [1, 1, 4, 0, 0, 0, 0];
    let shifted = [1, 1, 5, 0, 0, 0, 0];
    {
        let mut st = state.borrow_mut();
        st.extra_ids = vec![4, 5];
        st.actions.insert([0, 4, 0], normal);
        st.actions.insert([0, 4, 1], shifted);
        st.actions.insert([0, 64, 0], normal);
        st.actions.insert([0, 64, 1], shifted);
        st.actions.insert([0, 5, 0], normal);
        st.actions.insert([0, 5, 1], normal);
        st.alter_read = Some(|_, reply| match reply[9] {
            4 => reply[10] = 1,
            64 => (),
            _ => reply[10] = 0,
        });
    }
    let target = Target {
        pid: 0xa7,
        id: 65,
        shift: true,
    };
    assert!(target.live_read(&mut link).is_err());
    state.borrow_mut().actions.insert([0, 5, 1], shifted);
    assert_eq!(target.live_read(&mut link)?.other, Some([0; 7]));
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn v2_diagnostic_identifies_the_replayed_layer_without_printing_keys() {
    let (link, state) = device(MOUSE_PID);
    {
        let mut st = state.borrow_mut();
        st.extra_ids = vec![4];
        st.alter_read = Some(|i, b| {
            zero_mode(i, b);
            if i == 7 {
                b[11..18].copy_from_slice(&[2, 2, 0, 117, 0, 0, 0]);
            }
        });
        st.actions.insert([0, 4, 0], [1, 1, 4, 0, 0, 0, 0]);
        st.actions.insert([0, 4, 1], [2, 2, 0, 117, 0, 0, 0]);
    }
    let summary = crate::catalog::Session(Some((link, vec![])), None, Some(1), None)
        .button_layer_diagnostic()
        .unwrap();
    let line = summary
        .lines()
        .find(|l| l.contains("02/8C [0, 4, 0]"))
        .unwrap();
    assert!(line.contains("verified pair (fixed mode)") && line.contains("other layer repeated"));
    assert!(!summary.contains("117"));
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn lancehead_diagnostic_uses_the_mouse_firmware_route_and_the_stored_profile_route() {
    let (link, state) = device(0x60);
    let dpi = PRODUCTS[&link.pid].controls.iter().find_map(|control| {
        if let crate::catalog::Control::Dpi { tx, .. } = control {
            Some(*tx)
        } else {
            None
        }
    });
    assert_eq!(dpi, Some(0x3f));
    state.borrow_mut().via = Some(crate::model::DOCK);
    assert!(!selectors::bank_proof(&link, 1));
    state.borrow_mut().via = None;
    assert!(selectors::bank_proof(&link, 1));
    assert!(selectors::bank_proof(&link, 5));
    assert!(!selectors::bank_proof(&link, 6));
    assert!(!selectors::bank_proof(&link, 0));
    assert_ne!(spec(link.pid).unwrap().tx, 0x3f);
    state.borrow_mut().alter_read = Some(fixed_mode);
    state
        .borrow_mut()
        .actions
        .insert([1, 14, 1], [2, 2, 0, 112, 0, 0, 0]);
    let summary = crate::catalog::Session::from_controls(link, vec![], Some(1))
        .button_layer_diagnostic()
        .unwrap();
    assert!(
        summary.contains("[1, 14, 1] verified pair (fixed mode)"),
        "{summary}"
    );
    assert!(!summary.contains("112"));
    assert!(state.borrow().reads.iter().all(|(_, a)| a[0] == 1));
    assert!(state.borrow().writes.is_empty());
}

#[test]
fn lancehead_te_accepts_per_switch_fixed_layer_echoes_and_commits_cleanly() -> Result<()> {
    let (mut link, state) = device(0x60);
    {
        let mut st = state.borrow_mut();
        st.last_write_mode = true;
        for id in [1u8, 2, 3, 4, 5, 6, 7, 9, 10, 11, 12] {
            let act = [1, 1, id, 0, 0, 0, 0];
            st.actions.insert([1, id, 0], act);
            st.actions.insert([1, id, 1], act);
        }
        st.actions.insert([1, 14, 0], [7, 1, 1, 0, 0, 0, 0]);
        st.actions.insert([1, 14, 1], [0; 7]);
        st.alter_read = Some(|_, reply| reply[10] = u8::from(reply[9] != 14));
    }
    let mut layers = Layers::default();
    layers[0].insert(
        "Button4".into(),
        Assignment {
            binding: Binding {
                kind: ActionKind::Media,
                value: 0xea,
                ..Default::default()
            },
            name: None,
        },
    );
    let mut skipped = vec![];
    let plan = review_profile(&mut link, 0, 1, &layers, Some(&mut skipped))?;
    assert!(skipped.is_empty() && plan.len() == 1);
    plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))?;
    assert_eq!(state.borrow().writes.len(), 1);
    assert_eq!(
        state.borrow().actions[&[1, 4, 0]],
        [10, 2, 0, 0xea, 0, 0, 0]
    );
    assert_eq!(state.borrow().actions[&[1, 4, 1]], [1, 1, 4, 0, 0, 0, 0]);

    // Without a distinct witness in the bank, review skips the unproven button with zero writes.
    let mut st = state.borrow_mut();
    st.writes.clear();
    st.actions.insert([1, 4, 0], [1, 1, 4, 0, 0, 0, 0]);
    st.actions.insert([1, 14, 1], [7, 1, 1, 0, 0, 0, 0]);
    drop(st);
    let empty = review_profile(&mut link, 0, 1, &layers, Some(&mut skipped))?;
    assert_eq!((empty.len(), skipped.len()), (0, 1));

    // Only slot 2 has distinct actions on the underside switch. Verify it
    // first so the second lookup exercises the read-only cache boundary.
    state
        .borrow_mut()
        .actions
        .insert([2, 14, 0], [7, 1, 1, 0, 0, 0, 0]);
    let mut bank = selectors::BankCheck::default();
    assert!(bank.verified(plan.route, &mut link, 2, 4)?.is_some());
    state.borrow_mut().reads.clear();
    assert!(bank.verified(plan.route, &mut link, 1, 4)?.is_none());
    assert!(
        plan.commit(&mut link, &BTreeMap::new(), |_| Ok(()))
            .is_err()
    );
    assert!(state.borrow().reads.iter().all(|(_, a)| a[0] == 1));
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

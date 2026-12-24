use super::*;

const BOARDS: [(u16, usize); 15] = [
    (614, 102),
    (642, 59),
    (678, 102),
    (679, 82),
    (688, 59),
    (719, 102),
    (720, 82),
    (721, 59),
    (728, 82),
    (740, 66),
    (741, 85),
    (742, 82),
    (746, 85),
    (747, 27),
    (756, 65),
];
#[test]
fn editable_analog_switches_are_unique_on_all_routes() -> Result<()> {
    let mut counts = BTreeMap::new();
    for p in PRODUCTS.values().filter(|p| supported(p.pid)) {
        let set = keyset(p)?;
        let keys = set
            .values()
            .map(|&id| {
                (
                    id.to_string(),
                    Key {
                        release: None,
                        point: Some(maximum(p.model)),
                        rapid: rapid(p.pid).then(Rapid::default),
                    },
                )
            })
            .collect();
        let values = Tuning {
            keys,
            continuous: rapid(p.pid).then_some(true),
            ..Default::default()
        };
        values.validate(p)?;
        let mut prefs = Preferences::new();
        values.clone().save(&mut prefs);
        let saved = serde_json::to_string(&prefs)?;
        assert_eq!(Tuning::get(&serde_json::from_str(&saved)?), Some(&values));
        if let Some(old) = counts.insert(p.model, set.len()) {
            assert_eq!(old, set.len(), "{}", p.name);
        }
    }
    assert_eq!(counts, BTreeMap::from(BOARDS));
    Ok(())
}

use crate::link::Transport;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
struct TestState {
    expected_tx: Cell<u8>,
    data: RefCell<BTreeMap<(u8, u8), Vec<u8>>>,
    slot: Cell<u8>,
    writes: RefCell<Vec<Vec<u8>>>,
    corrupt: Cell<bool>,
    lost: Cell<u8>,
}
struct Board {
    state: Rc<TestState>,
    reply: [u8; 90],
}
impl Transport for Board {
    fn send(&mut self, q: &[u8; 90]) -> Result<()> {
        self.reply = *q;
        self.reply[0] = 2;
        let n = q[5] as usize;
        let state = &self.state;
        let out = &mut self.reply[8..8 + n];
        let op = q[7] & 127;
        let get = q[7] & 128 != 0;
        assert_eq!(q[1], state.expected_tx.get());
        match (q[6], q[7]) {
            (0, 0x82) => out.copy_from_slice(&state.data.borrow()[&(op, 0)]),
            (0, 0x5a | 0xda | 0x5d | 0xdd) => {
                let mut data = state.data.borrow_mut();
                let current = data
                    .get_mut(&(op, 0))
                    .expect("unsupported game mode request");
                if get {
                    out.copy_from_slice(current);
                } else {
                    current[..n].copy_from_slice(out);
                }
            }
            (5, 0x84) => out[0] = state.slot.get(),
            (5, 0x88) | (0, 0x84) => {}
            (
                2,
                0x27 | 0xa7 | 0x2c | 0xac | 0x31 | 0xb1 | 0x28 | 0xa8 | 0x2d | 0xad | 0x2e | 0xae,
            ) => {
                let mut stored = state.data.borrow_mut();
                if get {
                    if let Some(data) = stored.get(&(op, 0)) {
                        out.copy_from_slice(data);
                    }
                } else {
                    stored.insert((op, 0), out.to_vec());
                }
            }
            (2, 0x1b | 0x9b) => {
                assert_eq!(n, 17);
                assert_eq!(out[0], state.slot.get());
                for row in out[1..].chunks_exact_mut(4) {
                    let id = row[0];
                    if get {
                        assert_eq!(&row[1..], &[0; 3]);
                        if let Some(v) = state.data.borrow().get(&(op, id)) {
                            row.copy_from_slice(v);
                        }
                    } else {
                        assert!(
                            state
                                .data
                                .borrow_mut()
                                .insert((op, id), row.to_vec())
                                .is_some()
                        );
                    }
                }
            }
            (2, 0x20 | 0xa0) => {
                assert_eq!(out[0], 1);
                if get {
                    out[1] = state.data.borrow()[&(op, 0)][1];
                } else {
                    state.data.borrow_mut().insert((op, 0), out.to_vec());
                }
            }
            (2, 0x19 | 0x99 | 0x1a | 0x9a) => {
                assert_eq!(&out[..2], &[0, 1]);
                let stride = if op == 0x19 { 5 } else { 6 };
                assert!(n <= 80 && n > 2 && (n - 2).is_multiple_of(stride));
                for row in out[2..].chunks_exact_mut(stride) {
                    let id = row[0];
                    assert!((1..=254).contains(&id));
                    if get {
                        assert!(row[1..].iter().all(|n| *n == 0));
                        row.copy_from_slice(&state.data.borrow()[&(op, id)]);
                    } else {
                        assert!(
                            state
                                .data
                                .borrow_mut()
                                .insert((op, id), row.to_vec())
                                .is_some()
                        );
                    }
                }
                if get && state.corrupt.get() {
                    out[2] = 0xff;
                }
            }
            _ => panic!("unexpected request {:?}", &q[1..11]),
        }
        if !get {
            state.writes.borrow_mut().push(q[7..8 + n].to_vec());
        }
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        if self.reply[7] == self.state.lost.get() {
            self.state.lost.set(0);
            bail!("Lost reply");
        }
        Ok(self.reply)
    }
}
fn device() -> (Link, Rc<TestState>) {
    board(719)
}
fn board(pid: u16) -> (Link, Rc<TestState>) {
    let state = Rc::new(TestState::default());
    state.slot.set(1);
    state.expected_tx.set(if fixed(pid) {
        0x1f
    } else {
        spec(pid).unwrap().tx
    });
    if gaming::available(pid) {
        state
            .data
            .borrow_mut()
            .insert((0x5a, 0), vec![1, 0xa3, 0xc0]);
    }
    if gaming::custom(pid) {
        state
            .data
            .borrow_mut()
            .insert((0x5d, 0), vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
    if fixed(pid) {
        state.data.borrow_mut().insert((2, 0), vec![b'A'; 22]);
    }
    for id in keyset(&PRODUCTS[&pid]).unwrap().keys().copied() {
        // 2.4 mm, 2.3 mm release and 0.4 mm trigger sensitivity.
        state
            .data
            .borrow_mut()
            .insert((POINT, id), vec![id, 0x93, 0x2a, 0x99, 0x90]);
        state
            .data
            .borrow_mut()
            .insert((RAPID, id), vec![id, 0, 0x19, 0x98, 0x19, 0x98]);
    }
    state.data.borrow_mut().insert((CONTINUOUS, 0), vec![1, 0]);
    state.data.borrow_mut().insert((0x28, 0), vec![1, 5]);
    let io = Box::new(Board {
        state: state.clone(),
        reply: [0; 90],
    });
    (Link { pid, io }, state)
}
fn delta() -> Tuning {
    let ids = keyset(&PRODUCTS[&719]).unwrap();
    Tuning {
        keys: ids
            .values()
            .take(16)
            .map(|&k| {
                (
                    k.into(),
                    Key {
                        release: None,
                        point: Some(1),
                        rapid: Some(Rapid {
                            enabled: true,
                            up: 3,
                            down: 8,
                        }),
                    },
                )
            })
            .collect(),
        continuous: Some(true),
        ..Default::default()
    }
}
#[test]
fn selected_keys_split_at_packet_limit_with_independent_up_and_down() -> Result<()> {
    let (mut link, s) = device();
    let start = Snapshot::load(&mut link)?;
    assert!(s.writes.borrow().is_empty());
    let updated = start.update(&mut link, delta())?;
    assert_eq!(updated.values, Snapshot::load(&mut link)?.values);
    let writes = s.writes.borrow();
    assert_eq!(
        writes.iter().map(Vec::len).collect::<Vec<_>>(),
        [78, 8, 81, 21, 3]
    );
    assert_eq!(&writes[0][4..8], &[1, 0, 6, 0x66]);
    assert_eq!(&writes[2][4..9], &[1, 0x13, 0x32, 0x33, 0x30]);
    assert_eq!(
        updated
            .values
            .keys
            .values()
            .filter(|v| v.point == Some(1))
            .count(),
        16
    );
    assert_eq!(
        updated
            .values
            .keys
            .values()
            .filter(|v| v.point == Some(24))
            .count(),
        86
    );
    assert_eq!(writes[4], [0x20, 1, 1]);
    Ok(())
}
#[test]
fn stale_identity_mismatch_and_unexpected_switch_are_read_only() -> Result<()> {
    let (mut link, s) = device();
    let start = Snapshot::load(&mut link)?;
    s.slot.set(2);
    assert!(start.update(&mut link, delta()).is_err());
    s.slot.set(1);
    s.corrupt.set(true);
    assert!(start.update(&mut link, delta()).is_err());
    s.corrupt.set(false);
    s.data.borrow_mut().insert((CONTINUOUS, 0), vec![1, 1]);
    assert!(start.update(&mut link, delta()).is_err());
    assert!(s.writes.borrow().is_empty());
    Ok(())
}
#[test]
fn lost_trigger_reply_restores_attempted_trigger_and_press_depth() -> Result<()> {
    let (mut link, s) = device();
    let original = s.data.borrow().clone();
    let start = Snapshot::load(&mut link)?;
    s.lost.set(RAPID);
    assert!(start.update(&mut link, delta()).is_err());
    assert_eq!(*s.data.borrow(), original);
    assert_eq!(
        s.writes.borrow().iter().map(|r| r[0]).collect::<Vec<_>>(),
        [25, 25, 26, 26, 25, 25]
    );
    Ok(())
}
#[test]
fn maximum_and_layers_are_validated_before_any_write() {
    let mut v = delta();
    let lp = &PRODUCTS[&742];
    let id = keyset(lp).unwrap().values().next().unwrap().to_string();
    v.keys = BTreeMap::from([(
        id.clone(),
        Key {
            release: None,
            point: Some(28),
            rapid: None,
        },
    )]);
    assert!(v.validate(lp).is_ok());
    v.keys.get_mut(&id).unwrap().point = Some(29);
    assert!(v.validate(lp).is_err());
    assert!(v.validate(&PRODUCTS[&614]).is_err());
    assert!(decode(POINT, &[0, 255, 255, 1, 0], 40).is_err());
    assert!(decode(RAPID, &[1, 1, 0, 1, 1, 1], 40).is_err());
}

#[test]
fn priorities_use_physical_pair_ids_but_hid_for_a_release() -> Result<()> {
    use priority::{Feature::*, Row, Rule};
    let (mut link, s) = device();
    let snapshot = Snapshot::load(&mut link)?;
    assert!(snapshot.unavailable.is_empty());
    let requested = Tuning {
        priority: BTreeMap::from([
            (
                Tap,
                Rule {
                    enabled: true,
                    rows: vec![
                        Row {
                            first: 31,
                            second: 33,
                            mode: 3,
                        },
                        Row {
                            first: 18,
                            second: 32,
                            mode: 4,
                        },
                    ],
                },
            ),
            (
                Flex,
                Rule {
                    enabled: true,
                    rows: vec![Row {
                        first: 19,
                        second: 8,
                        mode: 0,
                    }],
                },
            ),
            (
                Dual,
                Rule {
                    enabled: true,
                    rows: vec![
                        Row {
                            first: 21,
                            second: 0,
                            mode: 0,
                        },
                        Row {
                            first: 20,
                            second: 0,
                            mode: 0,
                        },
                    ],
                },
            ),
        ]),
        ..Default::default()
    };
    let after = snapshot.update(&mut link, requested)?;
    assert_eq!(Snapshot::load(&mut link)?.values, after.values);
    assert_eq!(
        *s.writes.borrow(),
        [
            vec![0x27, 1, 2, 1, 31, 33, 3, 18, 32, 4, 0, 0, 0, 0, 0, 0],
            vec![0x2c, 1, 1, 1, 19, 8, 0, 0, 0, 0, 0, 0],
            vec![0x31, 1, 2, 1, 21, 20, 0, 0]
        ]
    );
    Ok(())
}
#[test]
fn invalid_pairs_and_unknown_firmware_rows_do_not_disable_depth_reading() -> Result<()> {
    use priority::{Feature::*, Row, Rule};
    let (mut link, s) = device();
    s.data.borrow_mut().insert(
        (0x27, 0),
        vec![1, 1, 1, 31, 33, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    );
    let snapshot = Snapshot::load(&mut link)?;
    assert_eq!(snapshot.unavailable.len(), 1);
    assert!(snapshot.unavailable.contains_key(&Tap) && !snapshot.values.keys.is_empty());
    for (a, b, m) in [(31, 31, 0), (255, 33, 1), (31, 33, 0)] {
        let patch = Tuning {
            priority: BTreeMap::from([(
                Tap,
                Rule {
                    enabled: true,
                    rows: vec![Row {
                        first: a,
                        second: b,
                        mode: m,
                    }],
                },
            )]),
            ..Default::default()
        };
        assert!(snapshot.update(&mut link, patch).is_err());
    }
    assert!(s.writes.borrow().is_empty());
    Ok(())
}

fn dedicated() -> Tuning {
    Tuning {
        interruption: Some(behavior::Interrupt {
            enabled: true,
            dedicated: true,
            keys: vec![31, 33],
        }),
        ..Default::default()
    }
}
#[test]
fn the_two_interruption_tables_change_together_and_restore_independently() -> Result<()> {
    let (mut l, state) = device();
    for (op, flag) in [(0x2d, 1), (0x2e, 0)] {
        state
            .data
            .borrow_mut()
            .insert((op, 0), vec![1, flag, 0, 0, 0, 0, 0]);
    }
    let snapshot = Snapshot::load(&mut l)?;
    assert!(snapshot.mixed_interruption);
    assert!(snapshot.interruption_error.is_none());
    let before = state.data.borrow().clone();
    state.lost.set(0x2e);
    assert!(snapshot.update(&mut l, dedicated()).is_err());
    assert_eq!(*state.data.borrow(), before);
    let after = snapshot.update(&mut l, dedicated())?;
    assert!(!after.mixed_interruption);
    for op in [0x2d, 0x2e] {
        assert_eq!(state.data.borrow()[&(op, 0)], [1, 1, 1, 31, 33, 0, 0]);
    }
    assert_eq!(after.values.interruption, dedicated().interruption);
    Ok(())
}
#[test]
fn interruption_does_not_touch_stale_unread_or_duplicate_switches() -> Result<()> {
    let (mut l, state) = device();
    let s = Snapshot::load(&mut l)?;
    let mut invalid = dedicated();
    for keys in [vec![31, 31], vec![255], vec![], vec![31, 32, 33, 34, 35]] {
        invalid.interruption.as_mut().unwrap().keys = keys;
        assert!(s.update(&mut l, invalid.clone()).is_err());
    }
    state
        .data
        .borrow_mut()
        .insert((0x2e, 0), vec![1, 1, 0, 0, 0, 0, 0]);
    assert!(s.update(&mut l, dedicated()).is_err());
    state
        .data
        .borrow_mut()
        .insert((0x2e, 0), vec![2, 1, 0, 0, 0, 0, 0]);
    let s = Snapshot::load(&mut l)?;
    assert!(s.interruption_error.is_some());
    assert!(s.update(&mut l, dedicated()).is_err());
    assert!(state.writes.borrow().is_empty());
    Ok(())
}
#[test]
fn a_dead_zone_edit_is_one_report_and_preserves_the_interrupt_keys() -> Result<()> {
    use behavior::Zone;
    let (mut l, state) = device();
    let s = Snapshot::load(&mut l)?;
    assert_eq!(s.values.dead_zone, Some(Zone::Medium));
    let after = s.update(
        &mut l,
        Tuning {
            dead_zone: Some(Zone::Stable),
            ..Default::default()
        },
    )?;
    assert_eq!(after.values.dead_zone, Some(Zone::Stable));
    assert_eq!(state.data.borrow()[&(0x28, 0)], [1, 8]);
    assert_eq!(state.writes.borrow().len(), 1);
    let routes = |supported: fn(u16) -> bool| {
        PRODUCTS
            .values()
            .filter(|p| supported(p.pid))
            .map(|p| p.pid)
            .collect::<std::collections::BTreeSet<_>>()
    };
    let mut all =
        std::collections::BTreeSet::from([719, 720, 721, 728, 740, 741, 742, 746, 747, 756, 757]);
    assert_eq!(routes(behavior::zones), all);
    all.remove(&747);
    all.insert(739);
    assert_eq!(routes(behavior::interrupts), all);
    Ok(())
}

fn games() -> Tuning {
    Tuning {
        gaming: gaming::Filter {
            combos: Some([
                Some(gaming::Combo {
                    first: 31,
                    second: Some(33),
                }),
                None,
                Some(gaming::Combo {
                    first: 19,
                    second: None,
                }),
            ]),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn gaming_mode_legacy_partial_policy_clears_unselected_shortcut() {
    let p = &PRODUCTS[&721];
    let mut prefs = Preferences::new();
    assert!(gaming::Filter::local(p, &prefs).empty());
    for (label, expected) in [
        ("Disable Alt + Tab", (Some(true), Some(false))),
        ("Disable Alt + F4", (Some(false), Some(true))),
    ] {
        prefs.clear();
        prefs.insert(
            crate::product::preference_key("Customize", "Gaming Mode", label),
            Preference::Toggle(true),
        );
        let filter = gaming::Filter::local(p, &prefs);
        assert_eq!((filter.tab, filter.f4), expected);
    }
}

#[test]
fn gaming_mode_explicit_shortcuts_clear_previous_blocks() -> Result<()> {
    let (mut link, _) = board(721);
    let mut snapshot = Snapshot::load(&mut link)?;
    for (tab, f4) in [(true, true), (false, false), (true, false), (false, true)] {
        let mut edit = Tuning::default();
        edit.gaming.tab = Some(tab);
        edit.gaming.f4 = Some(f4);
        snapshot = snapshot.update(&mut link, edit)?;
        assert_eq!(snapshot.values.gaming.tab, Some(tab));
        assert_eq!(snapshot.values.gaming.f4, Some(f4));
    }
    Ok(())
}

#[test]
fn gaming_mode_windows_edits_preserve_mac_and_custom_bits() -> Result<()> {
    for pid in [721, 728, 739, 740, 741, 746, 756] {
        let (mut l, state) = board(pid);
        assert!(gaming::available(pid));
        let snapshot = Snapshot::load(&mut l)?;
        assert_eq!(snapshot.values.gaming.tab, Some(false));
        assert!(state.writes.borrow().is_empty());
        let mut edit = Tuning::default();
        edit.gaming.tab = Some(true);
        if pid == 756 {
            edit.gaming.space = Some(true);
        }
        let after = snapshot.update(&mut l, edit)?;
        let expected = if pid == 756 {
            vec![0x5a, 1, 0xa7, 0xc1]
        } else {
            vec![0x5a, 1, 0xa7]
        };
        assert_eq!(state.writes.borrow().as_slice(), [expected]);
        assert_eq!(
            state.data.borrow()[&(0x5a, 0)][2],
            0xc0 + u8::from(pid == 756)
        );
        assert_eq!(after.values.gaming.tab, Some(true));
        assert_eq!(after.values.gaming.f4, Some(false));
        state.writes.borrow_mut().clear();
        let result = after.update(&mut l, games());
        if matches!(pid, 728 | 741) {
            assert!(result.is_err());
            assert!(state.writes.borrow().is_empty());
        } else {
            result?;
            assert_eq!(
                state.writes.borrow().as_slice(),
                [
                    vec![0x5d, 1, 2, 31, 33, 0, 0, 0, 1, 19, 0],
                    vec![0x5a, 1, 0xa7, 0xca + u8::from(pid == 756)]
                ]
            );
            assert_eq!(
                Snapshot::load(&mut l)?.values.gaming.combos,
                games().gaming.combos
            );
        }
    }
    Ok(())
}

#[test]
fn gaming_mode_ambiguity_identity_and_failed_second_packet() -> Result<()> {
    let (mut l, state) = board(739);
    assert!(spec(739).is_none());
    let snapshot = Snapshot::load(&mut l)?;
    assert!(snapshot.values.keys.is_empty());
    assert!(snapshot.values.interruption.is_some());
    assert_eq!(snapshot.values.priority.len(), 3);
    state.data.borrow_mut().get_mut(&(2, 0)).unwrap()[0] = b'B';
    assert!(snapshot.update(&mut l, games()).is_err());
    assert!(state.writes.borrow().is_empty());
    let snapshot = Snapshot::load(&mut l)?;
    let start = state.data.borrow().clone();
    state.lost.set(0x5a);
    assert!(snapshot.update(&mut l, games()).is_err());
    assert_eq!(state.data.borrow().clone(), start);
    assert_eq!(
        state
            .writes
            .borrow()
            .iter()
            .map(|x| x[0])
            .collect::<Vec<_>>(),
        [0x5d, 0x5a, 0x5a, 0x5d]
    );
    state.writes.borrow_mut().clear();
    state.data.borrow_mut().get_mut(&(0x5d, 0)).unwrap()[0] = 2;
    let malformed = Snapshot::load(&mut l)?;
    assert!(malformed.combo_error.is_some());
    assert!(malformed.update(&mut l, games()).is_err());
    assert!(state.writes.borrow().is_empty());
    Ok(())
}

#[test]
fn mechanical_pairs_are_scoped_to_the_supported_keyboard_and_slot() -> Result<()> {
    use priority::{Feature, Row, Rule};
    for (pid, tx) in [
        (716, 0),
        (724, 0),
        (727, 0),
        (713, 0x80),
        (722, 0x80),
        (725, 0x80),
    ] {
        assert_eq!(spec(pid).unwrap().tx, tx);
        let (mut l, state) = board(pid);
        let first = Snapshot::load(&mut l)?;
        assert!(state.writes.borrow().is_empty());
        assert!(first.values.keys.is_empty());
        assert_eq!(first.values.priority.len(), 1);
        let edit = |mode| Tuning {
            priority: BTreeMap::from([(
                Feature::Tap,
                Rule {
                    enabled: true,
                    rows: vec![Row {
                        first: 31,
                        second: 33,
                        mode,
                    }],
                },
            )]),
            ..Default::default()
        };
        assert!(first.update(&mut l, edit(4)).is_err());
        assert!(first.update(&mut l, delta()).is_err());
        assert!(state.writes.borrow().is_empty());
        first.update(&mut l, edit(0))?;
        assert_eq!(
            state.writes.borrow().as_slice(),
            [vec![0x27, 1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]]
        );
    }
    for pid in [714, 723, 726] {
        assert!(!configurable(pid));
    }
    Ok(())
}

#[test]
fn arrow_layer_checks_slot_and_physical_down_key_then_changes_enabled_flags_only() -> Result<()> {
    let edit = Tuning {
        modtap: Some(false),
        ..Default::default()
    };
    assert!(edit.validate(&PRODUCTS[&719]).is_err());
    for pid in [688, 721] {
        for down in [129, 59] {
            let (mut l, s) = board(pid);
            for (id, key, delay) in [(62, 80, 250), (64, 79, 250), (down, 81, 240), (57, 82, 250)] {
                s.data
                    .borrow_mut()
                    .insert((0x1b, id), vec![id, 1, key, delay]);
            }
            let before = Snapshot::load(&mut l)?;
            assert_eq!(
                before.values.modtap,
                Some(true),
                "{pid} {down} {:?}",
                before.modtap_error
            );
            assert_eq!(before.japanese_modtap(), down == 59);
            s.slot.set(2);
            assert!(before.update(&mut l, edit.clone()).is_err());
            s.slot.set(1);
            assert!(s.writes.borrow().is_empty());
            let next = before.update(&mut l, edit.clone())?;
            assert_eq!(next.values.modtap, Some(false));
            assert_eq!(
                &s.writes.borrow()[..],
                &[vec![
                    27, 1, 62, 0, 80, 250, 64, 0, 79, 250, down, 0, 81, 240, 57, 0, 82, 250
                ]]
            );
            assert!(before.update(&mut l, edit.clone()).is_err());
            s.data.borrow_mut().get_mut(&(0x1b, down)).unwrap()[2] = 88;
            assert!(Snapshot::load(&mut l)?.modtap_error.is_some());
            assert!(Plan::review(&mut l, 1, &edit).is_err());
            assert_eq!(s.writes.borrow().len(), 1);
        }
    }
    Ok(())
}

#[test]
fn native_snap_tap_gaming_gate_preserves_rows_and_rejects_stale_slots() -> Result<()> {
    use priority::GamingGate;
    let (mut link, state) = board(724);
    let on = vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut off = on.clone();
    off[2] = 0;
    state.data.borrow_mut().insert((0x27, 0), on.clone());
    let before = Snapshot::load(&mut link)?;
    let mut gate = GamingGate::from_link(before, link)?;
    assert!(state.writes.borrow().is_empty());
    gate.step_to(false)?;
    assert_eq!(state.data.borrow()[&(0x27, 0)], off);
    assert!(gate.view().snap_tap_gated);
    assert!(gate.view().values.priority[&priority::Feature::Tap].enabled);
    gate.step_to(false)?;
    assert_eq!(state.writes.borrow().len(), 1);
    gate.step_to(true)?;
    assert_eq!(state.data.borrow()[&(0x27, 0)], on);
    let count = state.writes.borrow().len();
    state.slot.set(2);
    assert!(gate.step_to(false).is_err());
    assert_eq!(state.writes.borrow().len(), count);
    Ok(())
}

#[test]
fn native_snap_tap_gaming_gate_does_not_overwrite_external_edit() -> Result<()> {
    use priority::GamingGate;
    let (mut link, state) = board(724);
    let mut table = vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    state.data.borrow_mut().insert((0x27, 0), table.clone());
    let before = Snapshot::load(&mut link)?;
    let mut gate = GamingGate::from_link(before, link)?;
    gate.step_to(false)?;
    table[5] = 1; // external priority change
    table[2] = 0;
    state.data.borrow_mut().insert((0x27, 0), table.clone());
    let count = state.writes.borrow().len();
    assert!(gate.finish().is_err());
    assert_eq!(state.writes.borrow().len(), count);
    assert_eq!(state.data.borrow()[&(0x27, 0)], table);
    Ok(())
}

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
    queries: RefCell<Vec<u8>>,
    switch_during: Cell<u8>,
    switch_after_write: Cell<bool>,
    profile_marker: Cell<u8>,
    corrupt: Cell<bool>,
    lost: Cell<u8>,
    rejected: Cell<Option<u8>>,
    ignore_set_once: Cell<u8>,
    game_indicator: Cell<u8>,
    live_indicator: Cell<bool>,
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
        if !matches!((q[6], q[7]), (3, 0x80) | (2, 0xab)) {
            assert_eq!(q[1], state.expected_tx.get());
        }
        match (q[6], q[7]) {
            (2, 0xab) => assert_eq!(out, &[0]),
            (3, 0x80) => {
                let live = state.live_indicator.get();
                assert_eq!(q[1], if live { 0x1f } else { 0xff });
                assert_eq!(out, &[u8::from(!live), 8, 0]);
                out[2] = state.game_indicator.get();
            }
            (0, 0x82) => out.copy_from_slice(&state.data.borrow()[&(op, 0)]),
            (0, 0x86) => {
                assert_eq!(out, &[0; 3]);
                if let Some(data) = state.data.borrow().get(&(op, 0)) {
                    out.copy_from_slice(data);
                }
            }
            (0, 0x5a | 0xda | 0x5d | 0xdd) => {
                let mut data = state.data.borrow_mut();
                let current = data
                    .get_mut(&(op, 0))
                    .expect("unsupported game mode request");
                if get {
                    out[..current.len()].copy_from_slice(current);
                    self.reply[5] = current.len() as u8;
                } else {
                    current[..n].copy_from_slice(out);
                }
            }
            (5, 0x84) => out[0] = state.slot.get(),
            (5, 0x88) if out[1..3] == [0, 0] => out[5] = state.profile_marker.get(),
            (5, 0x88) | (0, 0x84) => {}
            (
                2,
                0x21 | 0xa1 | 0x27 | 0xa7 | 0x2c | 0xac | 0x31 | 0xb1 | 0x28 | 0xa8 | 0x2d | 0xad
                | 0x2e | 0xae,
            ) => {
                let mut stored = state.data.borrow_mut();
                if get {
                    if let Some(data) = stored.get(&(op, 0)) {
                        out.copy_from_slice(data);
                    }
                } else if state.ignore_set_once.replace(0) != q[7] {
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
        if get {
            state.queries.borrow_mut().push(q[7]);
            if state.switch_during.get() == q[7] {
                state.slot.set(2);
            }
        } else {
            state.writes.borrow_mut().push(q[7..8 + n].to_vec());
            if state.switch_after_write.replace(false) {
                state.slot.set(2);
            }
        }
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        if Some(self.reply[7]) == self.state.rejected.get() {
            self.state.rejected.set(None);
            self.reply[0] = 5;
        }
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
    if gaming::available(pid) || gaming::custom(pid) {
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
fn preset_defaults_cover_every_switch_without_copying_bindings() -> Result<()> {
    use presets::{Preset::*, Source, preview, sources};
    let mut routes = 0;
    for p in PRODUCTS.values() {
        let options = sources(p, None, None);
        if !rapid(p.pid) {
            assert!(options.is_empty());
            continue;
        }
        routes += 1;
        let keys = keyset(p)?.values().map(|k| k.to_string()).collect();
        let values = |preset| preview(p, &keys, Source::Preset(preset)).unwrap();
        for &source in &options {
            let patch = values(source);
            assert_eq!(patch.keys.len(), keys.len());
            assert_eq!(patch.continuous, Some(false));
            patch.validate(p)?;
        }
        if p.pid == 0x02eb {
            assert_eq!(options.len(), 8);
            assert_eq!(sources(p, None, Some(3)), [Keymap(3)]);
            assert!(sources(p, None, Some(9)).is_empty());
            for (n, (point, depth, count)) in [
                (20, 3, 0),
                (12, 3, 4),
                (8, 1, 27),
                (20, 3, 27),
                (20, 3, 0),
                (20, 3, 0),
                (20, 3, 0),
                (20, 3, 0),
            ]
            .into_iter()
            .enumerate()
            {
                let patch = values(options[n]);
                assert!(
                    patch
                        .keys
                        .values()
                        .all(|k| k.point == Some(point) && k.rapid.unwrap().up == depth)
                );
                assert_eq!(
                    patch
                        .keys
                        .values()
                        .filter(|k| k.rapid.unwrap().enabled)
                        .count(),
                    count
                );
            }
            continue;
        }
        assert_eq!(values(Analog), values(Racing));
        let fps = values(Fps);
        assert_eq!(fps.keys["KEY_W"].point, Some(12));
        assert_eq!(fps.keys["KEY_CAPS_LOCK"].point, Some(20));
        assert_eq!(
            fps.keys
                .values()
                .filter(|k| k.rapid.unwrap().enabled)
                .count(),
            4
        );
        assert!(!options.contains(&Niko) && !options.contains(&Sentinels));
        if p.pid == 0x02d8 {
            assert_eq!(options, [Fps, Analog, Racing, General]);
            assert!(
                values(General)
                    .keys
                    .values()
                    .all(|k| k.point == Some(20) && !k.rapid.unwrap().enabled)
            );
        } else {
            assert_eq!(options, [Factory, Fps, Analog, Racing, High]);
            assert_eq!(values(High).keys["KEY_A"].point, Some(8));
            assert!(
                values(Factory)
                    .keys
                    .values()
                    .all(|k| k.point == Some(20) && k.rapid.unwrap().enabled)
            );
        }
    }
    assert_eq!(routes, 14); // 13 models, including both Reclusa USB and receiver.
    assert_eq!(
        sources(&PRODUCTS[&0x02f5], None, None),
        sources(&PRODUCTS[&0x02f4], None, None)
    );
    Ok(())
}

#[test]
fn special_presets_follow_the_connected_edition_and_refuse_a_swap() -> Result<()> {
    use presets::{Preset::*, Source, preview, sources};
    let p = &PRODUCTS[&0x02d0];
    let (mut link, state) = board(p.pid);
    let keys = keyset(p)?.values().map(|k| k.to_string()).collect();
    let edition = |id| state.data.borrow_mut().insert((6, 0), vec![1, id, 0]);
    edition(130);
    let first = Snapshot::load(&mut link)?;
    let options = sources(p, Some(&first), None);
    assert!(options.contains(&Niko) && !options.contains(&Sentinels));
    let patch = preview(p, &keys, Source::Preset(Niko)).unwrap();
    assert_eq!(patch.keys["KEY_A"].point, Some(12));
    assert_eq!(patch.keys["KEY_B"].point, Some(15));
    assert_eq!(patch.keys["KEY_SPACEBAR"].point, Some(20));
    assert_eq!(patch.continuous, Some(true));
    edition(131);
    assert!(first.update(&mut link, patch).is_err());
    assert!(state.writes.borrow().is_empty());
    let second = Snapshot::load(&mut link)?;
    let options = sources(p, Some(&second), None);
    assert!(options.contains(&Sentinels) && !options.contains(&Niko));
    let patch = preview(p, &keys, Source::Preset(Sentinels)).unwrap();
    assert_eq!(patch.keys["KEY_W"].point, Some(4));
    assert_eq!(patch.keys["KEY_A"].point, Some(3));
    assert_eq!(patch.keys["KEY_Q"].point, Some(10));
    assert_eq!(patch.keys["KEY_X"].point, Some(25));
    assert_eq!(patch.keys["KEY_SPACEBAR"].point, Some(30));
    assert_eq!(patch.continuous, Some(false));
    assert!(!patch.keys["KEY_W"].rapid.unwrap().enabled);
    assert!(patch.keys["KEY_Q"].rapid.unwrap().enabled);
    Ok(())
}

#[test]
fn partial_presets_and_saved_thresholds_only_touch_the_selected_switches() -> Result<()> {
    use presets::{Preset, Source, preview};
    let p = &PRODUCTS[&719];
    let (mut link, state) = device();
    let live = Snapshot::load(&mut link)?;
    let keys = ["KEY_W".into(), "KEY_E".into()].into_iter().collect();
    let patch = preview(p, &keys, Source::Preset(Preset::Fps)).unwrap();
    assert_eq!(patch.continuous, None);
    let mut source = patch.clone();
    source.keys.remove("KEY_E");
    let key = source.keys.get_mut("KEY_W").unwrap();
    key.release = Some(13_579);
    key.rapid.as_mut().unwrap().up = 6;
    source.continuous = Some(true);
    source.modtap = Some(true);
    let delta = preview(p, &keys, Source::Saved(&source)).unwrap();
    assert_eq!(
        delta,
        Tuning {
            keys: source.keys.clone(),
            ..Default::default()
        }
    );
    let updated = live.update(&mut link, delta)?;
    assert_eq!(updated.values.keys["KEY_E"], live.values.keys["KEY_E"]);
    assert_eq!(updated.values.keys["KEY_W"], source.keys["KEY_W"]);
    assert_eq!(updated.values.continuous, live.values.continuous);
    assert_eq!(Snapshot::load(&mut link)?.values.keys, updated.values.keys);
    assert_eq!(state.writes.borrow().len(), 2);
    Ok(())
}
#[test]
fn wired_keyboard_diagnostics_check_all_switch_batches_and_only_publish_counts() {
    let mut checked = 0;
    for (pid, count) in BOARDS {
        let (link, s) = board(pid);
        let session = crate::catalog::Session::from_controls(link, vec![], Some(1));
        let summary = session.input_diagnostic();
        if !rapid(pid) || pid == 0x02eb {
            assert!(summary.is_none() && s.queries.borrow().is_empty());
            continue;
        }
        checked += 1;
        assert_eq!(
            summary.unwrap(),
            format!(
                "Actuation 02/99  {count} switches verified\nRapid Trigger 02/9A  {count} switches verified\nContinuous Rapid Trigger 02/A0  verified"
            )
        );
        let mut expected = vec![0x84];
        expected.extend(std::iter::repeat_n(0x99, count.div_ceil(15)));
        expected.push(0x84);
        expected.extend(std::iter::repeat_n(0x9a, count.div_ceil(13)));
        expected.extend([0x84, 0xa0, 0x84]);
        assert_eq!(*s.queries.borrow(), expected);
        assert!(s.writes.borrow().is_empty());
    }
    assert_eq!(checked, 12);
    let (receiver, s) = board(0x02f5);
    assert!(summary(receiver, Some(1)).is_none());
    assert!(s.queries.borrow().is_empty() && s.writes.borrow().is_empty());
}

#[test]
fn huntsman_tkl_diagnostic_rejects_stale_slots_and_invalid_switch_replies() {
    let (link, s) = board(0x02a7);
    s.switch_during.set(0x99);
    let info = summary(link, Some(1)).unwrap();
    assert!(info.contains("Active profile changed") && !info.contains("verified"));
    assert!(!s.queries.borrow().contains(&0x9a));
    assert!(s.writes.borrow().is_empty());
    let (link, s) = board(0x02a7);
    s.corrupt.set(true);
    s.lost.set(0xa0);
    assert_eq!(
        summary(link, Some(1)).unwrap(),
        "Actuation 02/99  unavailable\nRapid Trigger 02/9A  unavailable\nContinuous Rapid Trigger 02/A0  unavailable"
    );
    assert!(s.writes.borrow().is_empty());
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
fn rapid_trigger_refusal_is_preserved_when_the_profile_changes_before_restore() -> Result<()> {
    let (mut link, s) = device();
    s.rejected.set(Some(RAPID));
    let plan = Plan::review(&mut link, 1, &delta())?;
    let error = plan
        .commit(&mut link, |_| {
            ensure!(
                s.rejected.get().is_some(),
                "Device profiles changed. Review again"
            );
            Ok(())
        })
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<crate::link::DeviceStatus>()
            .and_then(|s| s.code_for(link.pid)),
        Some(5),
        "{error:#}"
    );
    assert!(
        format!("{error:#}").contains("Could not restore"),
        "{error:#}"
    );
    assert_eq!(
        s.writes.borrow().iter().map(|r| r[0]).collect::<Vec<_>>(),
        [POINT, POINT, RAPID]
    );
    Ok(())
}

#[test]
fn a_rejected_rapid_trigger_change_does_not_own_a_matching_external_edit() -> Result<()> {
    let (mut link, s) = device();
    let start = Snapshot::load(&mut link)?;
    s.rejected.set(Some(RAPID));
    assert!(start.update(&mut link, delta()).is_err());
    assert_eq!(
        s.writes.borrow().iter().map(|r| r[0]).collect::<Vec<_>>(),
        [POINT, POINT, RAPID, POINT, POINT]
    );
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
        if pid == 728 {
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
fn short_live_selection_preserves_the_existing_shortcut_editor() -> Result<()> {
    let (mut l, state) = board(0x02e5);
    state
        .data
        .borrow_mut()
        .get_mut(&(0x5a, 0))
        .unwrap()
        .truncate(2);
    let snap = Snapshot::load(&mut l)?;
    assert_eq!(snap.values.gaming.tab, Some(false));
    assert!(snap.combo_error.is_some());
    assert!(snap.update(&mut l, games()).is_err());
    assert!(!state.queries.borrow().contains(&0xdd));
    let mut delta = Tuning::default();
    delta.gaming.f4 = Some(true);
    snap.update(&mut l, delta)?;
    assert_eq!(state.writes.borrow().as_slice(), [vec![0x5a, 1, 0xab]]);
    Ok(())
}

#[test]
fn active_only_rules_roundtrip_without_leaking_into_slot_export() -> Result<()> {
    use priority::{Feature::Dual, Row, Rule};
    for pid in [0x02e5, 0x02e6] {
        let (mut l, state) = board(pid);
        let p = &PRODUCTS[&pid];
        let mut edit = games();
        edit.priority.insert(
            Dual,
            Rule {
                enabled: true,
                rows: vec![Row {
                    first: 31,
                    second: 0,
                    mode: 0,
                }],
            },
        );
        edit.validate(p)?;
        let mut profiles = crate::product::Profiles::default();
        let prefs = profiles
            .preferences
            .entry(profiles.selected.clone())
            .or_default();
        edit.clone().save(prefs);
        let options = crate::catalog::onboard::analog::project(p, &profiles);
        assert_eq!(
            options.skipped,
            [
                "Dual-Keypress Priority",
                "Gaming Mode · 2 custom combinations"
            ]
        );
        assert_eq!(
            Tuning::get(&profiles.preferences[&profiles.selected]),
            Some(&edit)
        );
        for slot in [1, 2] {
            assert!(options.review(&mut l, slot)?.included().next().is_none());
            assert!(Plan::review(&mut l, slot, &edit).is_err());
        }
        assert!(Plan::prepare(&mut l, 2, &edit).is_err());
        assert!(Plan::prepare(&mut l, 2, &games()).is_err());
        let snap = Snapshot::load(&mut l)?;
        assert_eq!(snap.values.gaming.tab, (pid == 0x02e5).then_some(false));
        assert_eq!(snap.values.gaming.combos, Some([None; 3]));
        state.slot.set(2);
        assert!(snap.update(&mut l, edit.clone()).is_err());
        state.slot.set(1);
        assert!(state.writes.borrow().is_empty());
        let after = snap.update(&mut l, edit.clone())?;
        assert_eq!(
            state.writes.borrow().as_slice(),
            [
                vec![0x31, 1, 1, 1, 31, 0, 0, 0],
                vec![0x5d, 1, 2, 31, 33, 0, 0, 0, 1, 19, 0],
                vec![0x5a, 1, 0xa3, 0xca],
            ]
        );
        let refreshed = Snapshot::load(&mut l)?.values;
        assert_eq!(after.values, refreshed);
        assert_eq!(refreshed.priority[&Dual], edit.priority[&Dual]);
        assert_eq!(refreshed.gaming.combos, edit.gaming.combos);
        edit.gaming.tab = Some(true);
        assert_eq!(edit.validate(p).is_ok(), pid == 0x02e5);
        state.writes.borrow_mut().clear();
        state.data.borrow_mut().get_mut(&(0x31, 0)).unwrap()[0] = 2;
        let stale = Snapshot::load(&mut l)?;
        assert!(stale.unavailable.contains_key(&Dual));
        assert!(stale.values.gaming.combos.is_some());
        assert!(state.writes.borrow().is_empty());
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
    use priority::{GamingGate, GateRequest, GateStatus};
    let (mut link, state) = board(724);
    state.profile_marker.set(1);
    let on = vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut off = on.clone();
    off[2] = 0;
    state.data.borrow_mut().insert((0x27, 0), on.clone());
    let before = Snapshot::load(&mut link)?;
    let unit = crate::catalog::units::Unit::new(724, b"first", 1);
    let (lease, mut gate) = GamingGate::simulated(unit, before.clone(), link)?;
    assert!(state.writes.borrow().is_empty());
    gate.step_to(false)?;
    assert_eq!(state.data.borrow()[&(0x27, 0)], off);
    assert!(gate.view()?.snap_tap_gated);
    assert!(gate.view()?.values.priority[&priority::Feature::Tap].enabled);
    gate.step_to(false)?;
    assert_eq!(state.writes.borrow().len(), 1);
    let count = state.writes.borrow().len();
    state.slot.set(2);
    assert!(gate.step_to(false).is_err());
    assert!(gate.finish().is_err());
    assert_eq!(lease.status(), GateStatus::Recovery);
    assert_eq!(state.writes.borrow().len(), count);
    state.slot.set(1);
    assert!(gate.tick().is_err());
    assert!(gate.finish().is_err());
    assert_eq!(state.writes.borrow().len(), count);
    let mut snapshot = before;
    snapshot.raw.insert((0x27, 0, 0), off);
    snapshot
        .values
        .priority
        .get_mut(&priority::Feature::Tap)
        .unwrap()
        .enabled = false;
    let GateRequest::Restore(request) = lease.restore(Some(unit), Box::new(snapshot))? else {
        unreachable!()
    };
    gate.recover(request, unit)?;
    assert_eq!(lease.status(), GateStatus::Done);
    assert_eq!(state.data.borrow()[&(0x27, 0)], on);
    assert_eq!(state.writes.borrow().len(), count + 1);
    Ok(())
}

#[test]
fn native_snap_tap_gaming_gate_does_not_overwrite_external_edit() -> Result<()> {
    use priority::GamingGate;
    let (mut link, state) = board(724);
    state.profile_marker.set(1);
    let mut table = vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    state.data.borrow_mut().insert((0x27, 0), table.clone());
    let before = Snapshot::load(&mut link)?;
    let unit = crate::catalog::units::Unit::new(724, b"first", 1);
    let (lease, mut gate) = GamingGate::simulated(unit, before, link)?;
    gate.step_to(false)?;
    table[5] = 1; // external priority change
    table[2] = 0;
    state.data.borrow_mut().insert((0x27, 0), table.clone());
    let count = state.writes.borrow().len();
    assert!(gate.finish().is_err());
    assert_eq!(lease.status(), priority::GateStatus::Recovery);
    assert_eq!(state.writes.borrow().len(), count);
    assert_eq!(state.data.borrow()[&(0x27, 0)], table);
    Ok(())
}

#[cfg(test)]
mod native_snap_tap_recovery {
    use super::*;
    use crate::catalog::units::Unit;
    use priority::{GamingGate, GateLease, GateRequest, GateStatus};

    const PID: u16 = 724;

    #[test]
    fn every_eligible_connection_changes_only_the_approved_enable_bit() -> Result<()> {
        use crate::catalog::Control;
        let mut tested = Vec::new();
        for p in PRODUCTS.values() {
            let pid = p.pid;
            if !GamingGate::supported(pid) {
                continue;
            }
            assert!(matches!(p.variant, "Main" | "USB") && !p.bluetooth);
            let Some(Control::GameMode { live }) = crate::catalog::gaming::control(p) else {
                panic!("No keyboard Gaming Mode on {pid:04x}")
            };
            let (mut link, state) = board(pid);
            state.profile_marker.set(1);
            state.live_indicator.set(live);
            let feature = priority::Feature::Tap;
            let on = if feature.single(pid) {
                vec![1, 1, 31, 33]
            } else {
                vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            };
            let mut off = on.clone();
            off[if feature.single(pid) { 1 } else { 2 }] = 0;
            let op = if feature.single(pid) { 0x21 } else { 0x27 };
            state.data.borrow_mut().insert((op, 0), on.clone());
            let before = Snapshot::load(&mut link).with_context(|| format!("Read {pid:04x}"))?;
            let unit = Unit::new(pid, b"keyboard", 1);
            assert!(GamingGate::available(Some(unit), &before), "{pid:04x}");
            let (lease, mut gate) = GamingGate::simulated(unit, before, link)?;
            for value in [1, 0, 0, 1, 1] {
                state.game_indicator.set(value);
                gate.tick()?;
                assert_eq!(
                    &state.data.borrow()[&(op, 0)],
                    if value == 1 { &on } else { &off }
                );
            }
            let writes = state.writes.borrow();
            assert_eq!(writes.len(), 2, "{pid:04x}");
            assert_eq!(writes[0][0], op);
            assert_eq!(writes[0][1..], off);
            assert_eq!(writes[1][0], op);
            assert_eq!(writes[1][1..], on);
            drop(writes);
            gate.finish()?;
            assert_eq!(lease.status(), GateStatus::Done);
            assert_eq!(state.writes.borrow().len(), 2);
            tested.push(pid);
        }
        for pid in [0x02a6, 0x02b0, 0x02d1, 0x02d4, 0x02e3, 0x02f4] {
            assert!(tested.contains(&pid), "{pid:04X}: {tested:x?}");
        }
        for pid in [0x02d2, 0x02d3, 0x02d5, 0x02d6, 0x02b3, 0x02b4] {
            assert!(!GamingGate::supported(pid), "{pid:04X}");
        }
        Ok(())
    }

    fn keyboard() -> Result<(Rc<TestState>, GateLease, GamingGate)> {
        let (mut link, state) = board(PID);
        state.profile_marker.set(1);
        let on = vec![1, 1, 1, 31, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        state.data.borrow_mut().insert((0x27, 0), on);
        let before = Snapshot::load(&mut link)?;
        let (lease, gate) = GamingGate::simulated(Unit::new(PID, b"original", 1), before, link)?;
        Ok((state, lease, gate))
    }
    fn read(state: &Rc<TestState>) -> Result<Box<Snapshot>> {
        let io = Box::new(Board {
            state: state.clone(),
            reply: [0; 90],
        });
        Ok(Box::new(Snapshot::load(&mut Link { pid: PID, io })?))
    }
    fn recover(
        gate: &mut GamingGate,
        lease: &GateLease,
        before: Box<Snapshot>,
        unit: Unit,
    ) -> Result<()> {
        let GateRequest::Restore(request) = lease.restore(Some(lease.unit()), before)? else {
            unreachable!()
        };
        assert_eq!(lease.status(), GateStatus::Restoring);
        gate.recover(request, unit)
    }

    #[test]
    fn no_automatic_write_from_a_stale_or_unverified_start() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        let current = read(&state)?;
        let unit = lease.unit();
        for invalid in [
            unit.persistent(),
            Unit::paired(PID, b"paired"),
            Unit::new(725, b"receiver", 1),
        ] {
            assert!(GateRequest::start(invalid, current.clone()).is_err());
        }
        for identity in [None, Some([0; 16]), Some([u8::MAX; 16])] {
            let mut invalid = current.clone();
            invalid.slot.identity = identity;
            assert!(!GamingGate::available(Some(unit), &invalid));
            assert!(GateRequest::start(unit, invalid).is_err());
        }
        let mut forged = current.clone();
        forged
            .values
            .priority
            .get_mut(&priority::Feature::Tap)
            .unwrap()
            .rows[0]
            .first = 32;
        assert!(GateRequest::start(unit, forged).is_err());
        let (pending, request) = GateRequest::start(unit, current)?;
        assert_eq!(pending.status(), GateStatus::Starting);
        pending.stop();
        assert_eq!(pending.status(), GateStatus::Stopping);
        drop(request);
        assert_eq!(pending.status(), GateStatus::Done);
        lease.stop();
        assert!(gate.tick().is_err());
        assert!(gate.step_to(false).is_err());
        gate.finish()?;
        assert_eq!(lease.status(), GateStatus::Done);
        assert!(state.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn physical_return_needs_the_original_unit_identity_and_table() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        let original = read(&state)?;
        gate.step_to(false)?;
        gate.pause();
        let before = read(&state)?;
        let unit = lease.unit();
        assert!(lease.can_restore(Some(unit), &before));
        assert!(!lease.can_restore(None, &before));
        for replacement in [Unit::new(PID, b"original", 2), Unit::new(PID, b"other", 1)] {
            assert!(!lease.can_restore(Some(replacement), &before));
            assert!(recover(&mut gate, &lease, before.clone(), replacement).is_err());
            assert_eq!(lease.status(), GateStatus::Recovery);
        }
        let mut other = before.clone();
        other.slot.id = 2;
        assert!(!lease.can_restore(Some(unit), &other));
        let mut other = before.clone();
        other.driver = !before.driver;
        assert!(!lease.can_restore(Some(unit), &other));
        let mut other = before.clone();
        other.slot.identity = Some([7; 16]);
        assert!(!lease.can_restore(Some(unit), &other));
        let mut other = before.clone();
        other.raw.get_mut(&(0x27, 0, 0)).unwrap()[5] = 1;
        assert!(!lease.can_restore(Some(unit), &other));
        // A change after the UI read must be rejected by the transport
        // too, even for the original numeric slot and same local name.
        state.profile_marker.set(9);
        assert!(recover(&mut gate, &lease, before.clone(), unit).is_err());
        state.profile_marker.set(1);
        state.data.borrow_mut().get_mut(&(0x27, 0)).unwrap()[5] = 1;
        assert!(recover(&mut gate, &lease, before.clone(), unit).is_err());
        state.data.borrow_mut().get_mut(&(0x27, 0)).unwrap()[5] = 0;
        assert!(recover(&mut gate, &lease, original, unit).is_err());
        assert_eq!(state.writes.borrow().len(), 1);
        let queued = lease.restore(Some(unit), before.clone())?;
        drop(queued);
        assert_eq!(lease.status(), GateStatus::Recovery);
        let GateRequest::Restore(queued) = lease.restore(Some(unit), before.clone())? else {
            unreachable!()
        };
        lease.stop();
        assert!(gate.recover(queued, unit).is_err());
        assert_eq!(lease.status(), GateStatus::Recovery);
        assert_eq!(state.writes.borrow().len(), 1);
        recover(&mut gate, &lease, before, unit)?;
        assert_eq!(lease.status(), GateStatus::Done);
        assert_eq!(state.writes.borrow().len(), 2);
        Ok(())
    }

    #[test]
    fn disconnect_keeps_a_warning_and_does_not_reopen_a_new_arrival() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        gate.step_to(false)?;
        let before = read(&state)?;
        drop(gate);
        assert_eq!(lease.status(), GateStatus::Detached);
        assert!(!lease.can_restore(Some(lease.unit()), &before));
        assert_eq!(state.writes.borrow().len(), 1);
        let (state, clean, gate) = keyboard()?;
        drop(gate);
        assert_eq!(clean.status(), GateStatus::Done);
        assert!(state.writes.borrow().is_empty());
        Ok(())
    }

    #[test]
    fn a_rejected_disable_does_not_acquire_a_snap_tap_session() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        state.rejected.set(Some(0x27));
        assert!(gate.step_to(false).is_err());
        gate.finish()?;
        assert_eq!(lease.status(), GateStatus::Done);
        assert_eq!(state.writes.borrow().len(), 1);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 0);
        Ok(())
    }

    #[test]
    fn a_refused_game_mode_restore_cannot_be_retried_by_cleanup() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        let Some(crate::catalog::Control::GameMode { live }) =
            crate::catalog::gaming::control(&PRODUCTS[&PID])
        else {
            panic!("Missing Gaming Mode")
        };
        state.live_indicator.set(live);
        gate.tick()?;
        state.game_indicator.set(1);
        state.ignore_set_once.set(0x27);
        state.rejected.set(Some(0x27));
        assert!(gate.tick().is_err());
        // The worker finishes the gate as soon as a tick fails.
        assert!(gate.finish().is_err());
        assert_eq!(lease.status(), GateStatus::Recovery);
        assert_eq!(state.writes.borrow().len(), 2);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 0);
        recover(&mut gate, &lease, read(&state)?, lease.unit())?;
        assert_eq!(state.writes.borrow().len(), 3);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 1);
        assert_eq!(lease.status(), GateStatus::Done);
        Ok(())
    }

    #[test]
    fn lost_restore_ack_confirms_original_bytes_without_disabling_again() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        gate.step_to(false)?;
        state.lost.set(0x27);
        gate.finish()?;
        assert_eq!(lease.status(), GateStatus::Done);
        assert_eq!(state.writes.borrow().len(), 2);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 1);
        Ok(())
    }

    #[test]
    fn an_unconfirmed_restore_waits_for_manual_confirmation_before_retry() -> Result<()> {
        let (state, lease, mut gate) = keyboard()?;
        gate.step_to(false)?;
        state.ignore_set_once.set(0x27);
        state.lost.set(0x27);
        assert!(gate.finish().is_err());
        assert_eq!(lease.status(), GateStatus::Recovery);
        assert_eq!(state.writes.borrow().len(), 2);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 0);
        assert!(gate.finish().is_err());
        assert!(gate.tick().is_err());
        assert_eq!(state.writes.borrow().len(), 2);
        recover(&mut gate, &lease, read(&state)?, lease.unit())?;
        assert_eq!(state.writes.borrow().len(), 3);
        assert_eq!(state.data.borrow()[&(0x27, 0)][2], 1);
        assert_eq!(lease.status(), GateStatus::Done);
        Ok(())
    }

    #[test]
    fn a_lost_ack_and_switch_are_not_permission_to_repeat_a_set() -> Result<()> {
        for restoring in [false, true] {
            let (state, lease, mut gate) = keyboard()?;
            if restoring {
                gate.step_to(false)?;
            }
            state.switch_after_write.set(true);
            state.lost.set(0x27);
            if !restoring {
                assert!(gate.step_to(false).is_err());
            }
            assert!(gate.finish().is_err());
            assert_eq!(lease.status(), GateStatus::Recovery);
            assert_eq!(state.slot.get(), 2);
            let count = if restoring { 2 } else { 1 };
            assert_eq!(state.writes.borrow().len(), count);
            state.slot.set(1);
            assert!(gate.finish().is_err());
            assert!(gate.tick().is_err());
            assert_eq!(state.writes.borrow().len(), count);
            recover(&mut gate, &lease, read(&state)?, lease.unit())?;
            assert_eq!(state.writes.borrow().len(), 2);
            assert_eq!(state.data.borrow()[&(0x27, 0)][2], 1);
            assert_eq!(lease.status(), GateStatus::Done);
        }
        Ok(())
    }
}

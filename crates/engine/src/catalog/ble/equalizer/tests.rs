use super::*;
use crate::catalog::{
    PRODUCTS, Readback,
    ble::{Family, is_headset_event, read_controls, tests::Script},
    restore,
};
use std::cell::Cell;

const MODELS: [u16; 3] = [0x0309, 0x0530, 0x0534];
const GAINS: [i8; 10] = [-5, -4, -3, -2, -1, 0, 1, 2, 3, 5];

fn report(io: &Script, command: u8, data: &[u8]) {
    let mut packet = vec![command, 1, data.len() as u8];
    packet.extend_from_slice(data);
    io.replies.borrow_mut().push_back(packet);
}

fn replies(io: &Script, pid: u16, curve: Curve) {
    report(io, 3, &pid.to_be_bytes());
    for (side, selector, bands) in [(Side::Playback, 19, 21), (Side::Mic, 22, 23)] {
        let c = curve.for_side(side);
        report(io, selector, &[c.active.preset]);
        report(io, bands, &c.levels().unwrap().map(|v| (v + 5) as u8));
        report(io, selector, &[c.active.preset]);
    }
}

fn rows(curve: Curve) -> Readings {
    Side::ALL
        .map(|s| (s.control(), Ok(Value::BluetoothEq(curve.for_side(s)))))
        .into()
}

fn change(pid: u16, before: Curve, target: Curve) -> Change {
    Change {
        pid,
        control: before.side.control(),
        previous: Value::BluetoothEq(before),
        next: Value::BluetoothEq(target),
    }
}

fn transfers(io: &Script) -> Vec<Vec<u8>> {
    io.sends
        .borrow()
        .iter()
        .filter(|p| p[0] >= 128)
        .cloned()
        .collect()
}

fn send(pid: u16, before: Curve, target: Curve, actual: Curve, packet: &[u8]) -> Change {
    let io = Script::default();
    replies(&io, pid, before);
    report(&io, 3, &pid.to_be_bytes());
    report(&io, packet[0], &[0]);
    replies(&io, pid, actual);
    let command = change(pid, before, target);
    let mut write = None;
    apply(&io, command, &mut write, || Ok(())).unwrap();
    assert_eq!(write, Some(WriteEvidence::Sent));
    assert_eq!(transfers(&io), [packet]);
    assert!(io.replies.borrow().is_empty());
    assert_eq!(command.readback(&rows(actual)), Readback::Confirmed);
    command
}

#[test]
fn only_three_paired_products_match_the_two_original_panels() {
    assert_eq!(
        Family::Kitty.ids(),
        [
            0x416d656c_2d52_617a_6572_424c4501f40a,
            0x416d0000_2d52_617a_6572_424c4501f40a,
            0x416d0001_2d52_617a_6572_424c4501f40a,
        ]
    );
    assert!(Family::Kitty.command(true, true).unwrap());
    for p in PRODUCTS.values() {
        let routed = MODELS.contains(&p.pid);
        for side in Side::ALL {
            let control = side.control();
            assert_eq!(p.controls.contains(&control), routed, "{:04X}", p.pid);
            if !routed {
                continue;
            }
            assert!(p.bluetooth && p.interface.is_none());
            assert_eq!(p.pid, p.model);
            assert!(control.live_only_for(p.pid));
            assert!(!restore::eligible(p.pid, control));
            let panel = crate::panels::for_tab(p.model, control.tab_for(p.pid))
                .iter()
                .find(|g| g.title == control.label())
                .unwrap();
            let mut eq = crate::equalizer::Editor::open(side.tab(), panel, |_| None).unwrap();
            assert_eq!(eq.bands.len(), 10);
            assert!(
                eq.bands
                    .iter()
                    .all(|f| (f.min, f.max, f.step, f.unit.as_str()) == (-5, 5, 1, "dB"))
            );
            let first = if side == Side::Playback {
                "31Hz"
            } else {
                "250Hz"
            };
            assert_eq!(eq.bands[0].label, first);
            assert_eq!(eq.group().curves.len(), side.names().len() + 1);
            for &name in side.names().iter().chain(&["Custom"]) {
                assert!(eq.select("", name));
                assert_eq!(eq.gains().len(), 10);
            }
        }
    }
    let io = Script::default();
    for pid in [0x562, 0x57e, 0x57f, 0x5aa, 0x572, 0x566, 0x0801] {
        assert!(read(&io, pid).is_err());
    }
    assert!(io.sends.borrow().is_empty());
}

#[test]
fn original_controls_read_both_sides_once_and_never_apply_a_profile() {
    for pid in MODELS {
        let io = Script::default();
        report(&io, 65, &[129]);
        report(&io, 39, &[4]);
        let state = Curve::simulated(Side::Playback, [(4, [0; 10]), (255, GAINS)]);
        replies(&io, pid, state);
        let (_, _, values) = read_controls(&PRODUCTS[&pid], &io);
        assert_eq!(
            &values[..2],
            &[
                (Control::BluetoothLight, Ok(Value::Brightness(129))),
                (Control::BluetoothSleep, Ok(Value::PowerMinutes(45))),
            ]
        );
        assert_eq!(values[2..], rows(state));
        assert_eq!(
            *io.sends.borrow(),
            [65, 39, 3, 19, 21, 19, 22, 23, 22].map(|op| vec![op, 0, 0])
        );
        assert_eq!(state.name(), "Enhanced Clarity");
        assert_eq!(state.other().levels(), Some(GAINS));
        assert!(serde_json::to_string(&Value::BluetoothEq(state)).is_err());
    }
}

#[test]
fn every_named_preset_selects_without_overwriting_the_custom_bank() {
    for pid in MODELS {
        for (side, op) in [(Side::Playback, 0x93), (Side::Mic, 0x96)] {
            let before = Curve::simulated(side, [(255, GAINS), (255, [2; 10])]);
            for (selector, name) in side.names().iter().enumerate() {
                let target = before.target(name, false, &[1; 10]).unwrap();
                assert_eq!(target.levels(), None);
                assert_eq!(target.name(), *name);
                let mut actual = target;
                actual.active.levels = Some([3; 10]);
                let command = send(pid, before, target, actual, &[op, 0, 1, selector as u8]);
                assert!(actual.target(name, false, &[1; 10]).is_none());
                let mut history = History::default();
                history.record(command, &rows(actual));
                let restore = history.restore(actual).unwrap();
                assert_eq!(restore, before);
                send(pid, actual, restore, before, &[op, 0, 1, 255]);
            }
        }
    }
}

#[test]
fn custom_requires_recall_then_review_then_one_bounded_band_write_per_side() {
    for pid in MODELS {
        for (side, preset, set) in [(Side::Playback, 0x93, 0x95), (Side::Mic, 0x96, 0x97)] {
            let before = Curve::simulated(side, [(0, [0; 10]), (0, [0; 10])]);
            let recall = before
                .target("Default", true, &GAINS.map(i32::from))
                .unwrap();
            assert_eq!(
                recall,
                before
                    .target("Custom", true, &GAINS.map(i32::from))
                    .unwrap()
            );
            assert_eq!(recall.name(), "Custom");
            assert_eq!(recall.levels(), None);
            let mut active = recall;
            active.active.levels = Some([1; 10]);
            let mut history = History::default();
            history.record(
                send(pid, before, recall, active, &[preset, 0, 1, 255]),
                &rows(active),
            );
            let custom = active
                .target("Custom", true, &GAINS.map(i32::from))
                .unwrap();
            let write = [set, 0, 10, 0, 1, 2, 3, 4, 5, 6, 7, 8, 10];
            history.record(send(pid, active, custom, custom, &write), &rows(custom));
            assert!(history.restore(active).is_none());
            assert_eq!(history.restore(custom), Some(active));
            let undo = [set, 0, 10, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6];
            history.record(send(pid, custom, active, active, &undo), &rows(active));
            assert_eq!(history.restore(active), Some(before));
            history.record(
                send(pid, active, before, before, &[preset, 0, 1, 0]),
                &rows(before),
            );
            assert!(history.restore(before).is_none());
        }
    }
}

#[test]
fn neither_wrong_family_nor_missing_or_malformed_replies_authorize_a_write() {
    let pid = 0x530;
    let state = Curve::simulated(Side::Mic, [(0, [0; 10]), (255, GAINS)]);
    let target = state.target("Default", false, &[0; 10]).unwrap();
    for (i, corrupt) in [
        (0, vec![3, 1, 2, 8, 1]), // legacy advertising prefix, no PID proof
        (0, vec![3, 1, 2, 5, 0x34]),
        (1, vec![19, 1, 1, 5]),
        (1, vec![19, 1, 1, 254]),
        (2, vec![21, 1, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 11]),
        (3, vec![19, 1, 1, 2]),
        (4, vec![22, 1, 1, 4]),
        (5, vec![23, 0, 10, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4]),
        (5, vec![21, 1, 10, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4]),
        (5, vec![23, 2, 10, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4]),
        (5, vec![23, 1, 9, 4, 4, 4, 4, 4, 4, 4, 4, 4]),
        (5, vec![23, 1, 10, 4, 4, 4, 4, 4, 4, 4, 4, 4]),
        (6, vec![22, 1, 1, 0]),
        (7, vec![3, 1, 2, 5, 0x62]),
    ] {
        let io = Script::default();
        replies(&io, pid, state);
        report(&io, 3, &pid.to_be_bytes());
        io.replies.borrow_mut()[i] = corrupt;
        let mut write = None;
        assert!(apply(&io, change(pid, state, target), &mut write, || Ok(())).is_err());
        assert_eq!(write, Some(WriteEvidence::NotSent));
        assert!(transfers(&io).is_empty());
    }
    assert!(is_headset_event(Family::Kitty, &[23, 2, 1, 0]));
    assert!(!is_headset_event(Family::Kitty, &[23, 0, 1, 0]));
}

#[test]
fn changed_unit_or_companion_and_cross_channel_changes_fail_before_dispatch() {
    let pid = 0x309;
    let before = Curve::simulated(Side::Playback, [(255, GAINS), (255, [0; 10])]);
    let target = before.target("Amplified", false, &[0; 10]).unwrap();
    let command = change(pid, before, target);
    let mut wrong = target;
    wrong.companion.levels = Some([2; 10]);
    let mut invalid = before;
    invalid.active.levels = Some([6; 10]);
    assert!(before.target("Custom", true, &[0; 9]).is_none());
    assert!(before.target("Custom", true, &[6; 10]).is_none());
    assert!(before.target("Custom", true, &[-6; 10]).is_none());
    assert!(before.target("Mic Boost", true, &[0; 10]).is_none());
    for stale in [
        Change {
            pid: 0x562,
            ..command
        },
        Change {
            control: Side::Mic.control(),
            ..command
        },
        change(pid, before, invalid),
        change(pid, before, wrong),
        change(pid, before, target.other()),
        change(pid, before, before),
    ] {
        let io = Script::default();
        assert!(apply(&io, stale, &mut None, || Ok(())).is_err());
        assert!(io.sends.borrow().is_empty());
    }
    for mode in 0..3 {
        let io = Script::default();
        let mut current = before;
        match mode {
            0 => current.companion.levels = Some([1; 10]),
            1 => current.active.levels = Some([1; 10]),
            _ => {}
        }
        replies(&io, pid, current);
        let first = Cell::new(true);
        let check = || {
            ensure!(first.replace(false) || mode != 2, "Lost connection");
            Ok(())
        };
        let mut write = None;
        assert!(apply(&io, command, &mut write, check).is_err());
        assert_eq!(write, Some(WriteEvidence::NotSent));
        assert!(transfers(&io).is_empty());
    }
}

#[test]
fn ack_loss_rejection_and_readback_failures_never_resend_or_restore_blindly() {
    let pid = 0x534;
    let before = Curve::simulated(Side::Mic, [(1, [1; 10]), (255, [2; 10])]);
    let target = before
        .target("Custom", true, &GAINS.map(i32::from))
        .unwrap();
    let command = change(pid, before, target);
    for ack in [
        vec![],
        vec![151, 1, 1, 1],
        vec![151, 1, 1, 255],
        vec![149, 1, 1, 0],
    ] {
        let io = Script::default();
        replies(&io, pid, before);
        report(&io, 3, &pid.to_be_bytes());
        if !ack.is_empty() {
            io.replies.borrow_mut().push_back(ack)
        }
        let mut write = None;
        assert!(apply(&io, command, &mut write, || Ok(())).is_err());
        assert_eq!(write, None);
        assert_eq!(transfers(&io).len(), 1);
    }
    let mut other = target;
    other.companion.levels = Some([5; 10]);
    for state in [other, before] {
        let io = Script::default();
        replies(&io, pid, before);
        report(&io, 3, &pid.to_be_bytes());
        report(&io, 151, &[0]);
        replies(&io, pid, state);
        let mut write = None;
        assert!(apply(&io, command, &mut write, || Ok(())).is_err());
        assert_eq!(transfers(&io).len(), 1);
        if state == other {
            assert_eq!(write, Some(WriteEvidence::Sent));
            assert_eq!(command.readback(&rows(state)), Readback::Unavailable);
        } else {
            assert_eq!(
                write,
                Some(WriteEvidence::Different(Value::BluetoothEq(state)))
            );
            assert!(matches!(
                command.readback(&rows(state)),
                Readback::Different { .. }
            ));
        }
    }
    let mut incomplete = rows(target);
    let _ = incomplete.remove(0);
    assert_eq!(command.readback(&incomplete), Readback::Unavailable);
    let mut stale = rows(target);
    stale[0] = rows(other)[0].clone();
    assert_eq!(command.readback(&stale), Readback::Unavailable);
    let mut duplicate = rows(target);
    duplicate.push(duplicate[0].clone());
    assert_eq!(command.readback(&duplicate), Readback::Unavailable);
}

#[test]
fn manual_restore_preserves_the_other_verified_edit_and_refuses_a_newer_curve() {
    let pid = 0x530;
    let start = Curve::simulated(Side::Playback, [(255, GAINS), (255, [0; 10])]);
    let output = start.target("Custom", true, &[3; 10]).unwrap();
    let mic = output.other().target("Custom", true, &[1; 10]).unwrap();
    let mut history = History::default();
    history.record(change(pid, start, output), &rows(output));
    history.record(change(pid, output.other(), mic), &rows(mic));
    let undo = history.restore(mic.other()).unwrap();
    assert_eq!(undo.active, start.active);
    assert_eq!(undo.companion, mic.active);
    assert_eq!(history.restore(mic), Some(output.other()));
    let external = mic.target("Custom", true, &[2; 10]).unwrap();
    assert!(history.restore(external).is_none());
}

#[test]
fn restoring_a_changed_custom_slot_never_writes_unseen_gains() {
    let pid = 0x309;
    let old = Curve::simulated(Side::Mic, [(0, [0; 10]), (255, GAINS)]);
    let now = Curve::simulated(Side::Mic, [(0, [0; 10]), (1, [1; 10])]);
    let changed = Curve::simulated(Side::Mic, [(0, [0; 10]), (255, [0; 10])]);
    let io = Script::default();
    replies(&io, pid, now);
    report(&io, 3, &pid.to_be_bytes());
    report(&io, 150, &[0]);
    replies(&io, pid, changed);
    let restore = change(pid, now, old);
    let mut evidence = None;
    assert!(apply(&io, restore, &mut evidence, || Ok(())).is_err());
    assert_eq!(
        evidence,
        Some(WriteEvidence::Different(Value::BluetoothEq(changed)))
    );
    assert_eq!(transfers(&io), [vec![150, 0, 1, 255]]);
    let mut history = History::default();
    history.record(restore, &rows(changed));
    assert!(history.restore(changed).is_none());
}

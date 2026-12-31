//! Numbered USB reports for the Leviathan V2 family. Exercise the same
//! transaction matching as the real feature-report transport.
use super::*;
use crate::{
    catalog::{
        Control, Value, effect_control,
        listening::{Field, Mode},
        regions,
        speakers::{
            leviathan::{Equalizer, X},
            presets::Bank,
        },
    },
    link::Link,
};
use std::{cell::RefCell, rc::Rc};

#[test]
fn noa_wraps_before_31_and_keeps_the_counter_local_to_each_connection() -> Result<()> {
    let mut probe = [0; 90];
    probe[..8].copy_from_slice(&[0, 31, 0, 0, 0, 80, 15, 0x80]);
    for (pid, report, size) in [
        (0x532, 8, 65),
        (0x548, 8, 65),
        (0x54a, 7, 91),
        (0x5a3, 8, 64),
    ] {
        let layout = layout(pid).unwrap();
        let mut sequence = None;
        for tx in (0..=30).chain(0..=1) {
            let wire = layout.request(&probe, &mut sequence)?;
            assert_eq!(layout.size, size);
            assert_eq!(&wire[..9], &[report, 0, tx, 0, 0, 0, 80, 15, 0x80]);
            assert_eq!(wire[size - 2], 80 ^ 15 ^ 0x80);
            assert_eq!(sequence, Some([tx, 15, 0x80]));
        }
        assert_eq!(layout.request(&probe, &mut None)?[2], 0);
        let mut invalid = probe;
        invalid[1] = 0;
        assert!(layout.request(&invalid, &mut sequence).is_err());
        assert_eq!(sequence, Some([1, 15, 0x80]));
    }
    // A different family can use the same report ID and size.
    let mut sequence = None;
    let mut eq = probe;
    eq[5..8].copy_from_slice(&[2, 8, 0x82]);
    assert_eq!(layout(v2::PRO).unwrap().request(&eq, &mut sequence)?[2], 31);
    assert_eq!(sequence, Some([31, 8, 0x82]));
    Ok(())
}

#[test]
fn noa_never_promotes_a_stale_transaction_or_corrupt_reply() -> Result<()> {
    let layout = layout(0x548).unwrap();
    let mut wire = [0; 65];
    wire[..11].copy_from_slice(&[8, 2, 5, 0, 0, 0, 2, 8, 0x87, 1, 4]);
    wire[63] = 2 ^ 8 ^ 0x87 ^ 1 ^ 4;
    for (start, end) in [(0, 65), (1, 65), (0, 64)] {
        let mut calls = 0;
        let reply = layout.receive(Some([5, 8, 0x87]), |bytes| {
            let n = end - start;
            bytes[..n].copy_from_slice(&wire[start..end]);
            if calls == 0 {
                bytes[2 - start] = 4;
                bytes[10 - start] = 3;
                bytes[63 - start] ^= 4 ^ 3;
            }
            calls += 1;
            Ok(n)
        })?;
        assert_eq!(calls, 2);
        assert_eq!(&reply[..10], &[2, 31, 0, 0, 0, 2, 8, 0x87, 1, 4]);
    }
    for (index, bad, attempts) in [(2, 4, 10), (2, 31, 10), (63, 0, 1), (6, 80, 1)] {
        let mut calls = 0;
        let reply = layout.receive(Some([5, 8, 0x87]), |bytes| {
            calls += 1;
            bytes.copy_from_slice(&wire);
            bytes[index] = bad;
            Ok(bytes.len())
        });
        let error = reply.unwrap_err().to_string();
        assert_eq!(
            error,
            match index {
                2 => "No matching reply to 05 08/87. Wake the device and close other controllers",
                63 => "Invalid checksum for audio reply 08/87 (transaction 05, status 02)",
                6 => "Audio reply 08/87 declares 80 data bytes, but only 54 fit",
                _ => unreachable!(),
            }
        );
        assert_eq!(calls, attempts);
    }
    Ok(())
}

const PRO: u16 = 0x548;
const EQ: Control = Control::PlaybackEq;
const OUTPUT: Control = Control::Listening(Field::Output);
const ZONE: Control = Control::Zone { tx: 31, zone: 10 };
const RED: Value = Value::Effect(1, [255, 0, 0]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    IgnoreSelect,
    IgnoreBands,
    ForeignEdit,
    SwitchSource,
    WrongBank,
    ShortRead,
    TogglePreset,
    EditOnSelect,
}
#[derive(Default)]
struct State {
    preset: u8,
    bands: [u8; 10],
    bluetooth: bool,
    fault: Option<Fault>,
    writes: Vec<Vec<u8>>,
    reject: Option<[u8; 2]>,
    red: bool,
    headset: bool,
    bass: u8,
}
struct Noa {
    pid: u16,
    sequence: Option<[u8; 3]>,
    wire: [u8; 91],
    state: Rc<RefCell<State>>,
}
impl Transport for Noa {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        let (size, id, bank) = if self.pid == PRO {
            (65, 8, 0)
        } else {
            (91, 7, 1)
        };
        let end = size - 2;
        self.wire = layout(self.pid)
            .unwrap()
            .request(packet, &mut self.sequence)?;
        let wire = &mut self.wire;
        let mut s = self.state.borrow_mut();
        assert_eq!(wire[0], id);
        assert!(wire[2] < 31);
        assert_eq!(wire[end], xor(&wire[3..end]));
        if wire[8] < 128 {
            s.writes.push(wire[6..9 + usize::from(wire[6])].to_vec());
        }
        let data = match wire[6..11] {
            [80, 15, 0x80, 0, 0] => vec![10, 0, 0, 0, 0],
            [80, 15, 0x81, 10, 0] => vec![10, 0, 1, 3],
            [80, 15, 0x82, 0, 10] if s.red => vec![0, 10, 1, 0, 0, 1, 255, 0, 0],
            [80, 15, 0x82, 0, 10] => vec![0, 10, 3, 0, 0, 0],
            [3, 15, 0x84, 0, 10] => vec![0, 10, 100],
            [2, 8, 0x87, 1, 0] => vec![1, s.bass],
            [2, 8, 0x91, 1, 0] if self.pid == PRO => vec![1, u8::from(s.headset)],
            [2, 8, 0x8a, 0, 0] => vec![0, if s.bluetooth { 3 } else { 4 }],
            [2, 8, 0x82, 0, 0] => vec![0, s.preset],
            [11, 8, 0x84, b, 0] if b == bank => {
                let mut data = vec![bank];
                data.extend_from_slice(&s.bands);
                match s.fault {
                    Some(Fault::WrongBank) => data[0] ^= 1,
                    Some(Fault::ShortRead) => data.truncate(9),
                    Some(Fault::TogglePreset) => s.preset = 3,
                    _ => (),
                }
                data
            }
            [2, 8, 2, 0, n @ (0..=3 | 16)] => {
                if s.fault != Some(Fault::IgnoreSelect) {
                    s.preset = n;
                }
                if s.fault == Some(Fault::SwitchSource) {
                    s.bluetooth = true;
                }
                if s.fault == Some(Fault::EditOnSelect) {
                    s.bands[0] += 1;
                }
                vec![]
            }
            [11, 8, 4, b, _] if b == bank => {
                assert_eq!(s.preset, 16);
                match s.fault {
                    Some(Fault::IgnoreBands) => (),
                    Some(Fault::ForeignEdit) => s.bands[1] = 1,
                    _ => s.bands.copy_from_slice(&wire[10..20]),
                }
                vec![]
            }
            [9, 15, 2, 0, 10] => {
                assert_eq!(&wire[11..18], &[1, 0, 0, 1, 255, 0, 0]);
                s.red = true;
                vec![]
            }
            [2, 8, 7, 1, n @ 1..=7] => {
                s.bass = n;
                vec![]
            }
            [2, 8, 17, 1, 1] => {
                s.headset = true;
                vec![]
            }
            _ => panic!("unexpected Noa report {:?}", &wire[..11]),
        };
        wire[1] = 2;
        wire[6] = data.len() as u8;
        wire[9..end].fill(0);
        wire[9..9 + data.len()].copy_from_slice(&data);
        wire[end] = xor(&wire[3..end]);
        if s.reject == Some([wire[7], wire[8]]) {
            wire[end] ^= 1;
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut calls = 0;
        layout(self.pid).unwrap().receive(self.sequence, |bytes| {
            bytes.copy_from_slice(&self.wire[..bytes.len()]);
            // Unfinished frames can still advertise an 80-byte request
            // length on this 65-byte report. Never read their data.
            if calls < 2 {
                bytes[1] = calls;
                bytes[6] = 80;
                bytes[bytes.len() - 2] ^= 1;
            }
            calls += 1;
            Ok(bytes.len())
        })
    }
}

#[test]
fn leviathan_v2_pro_discovers_static_and_confirms_each_edit_once() -> Result<()> {
    let state = Rc::new(RefCell::new(State {
        bass: 4,
        ..State::default()
    }));
    let mut link = Link {
        pid: PRO,
        io: Box::new(Noa {
            pid: PRO,
            sequence: None,
            wire: [0; 91],
            state: state.clone(),
        }),
    };
    state.borrow_mut().reject = Some([15, 0x80]);
    assert!(regions(&mut link, 31).is_err());
    state.borrow_mut().reject = None;
    assert_eq!(regions(&mut link, 31)?, [ZONE]);
    assert_eq!(ZONE.read(&mut link)?, Value::Brightness(100));
    let effect = effect_control(&mut link, 31, 10)?;
    for (control, op, old, new) in [
        (effect, [15, 0x82], Value::Effect(3, [0; 3]), RED),
        (
            Control::Subwoofer,
            [8, 0x87],
            Value::Subwoofer(4),
            Value::Subwoofer(7),
        ),
        (
            OUTPUT,
            [8, 0x91],
            Value::AudioMode(Mode::Soundbar),
            Value::AudioMode(Mode::Headset),
        ),
    ] {
        assert_eq!(control.read(&mut link)?, old);
        let count = state.borrow().writes.len();
        state.borrow_mut().reject = Some(op);
        assert!(control.change(&mut link, old, new).is_err());
        assert_eq!(state.borrow().writes.len(), count);
        state.borrow_mut().reject = None;
        control.change(&mut link, old, new)?;
        assert_eq!(control.read(&mut link)?, new);
    }
    assert_eq!(
        state.borrow().writes,
        [
            vec![9, 15, 2, 0, 10, 1, 0, 0, 1, 255, 0, 0],
            vec![2, 8, 7, 1, 7],
            vec![2, 8, 17, 1, 1],
        ]
    );
    Ok(())
}

fn soundbar(pid: u16) -> (Link, Rc<RefCell<State>>, Equalizer) {
    let flat = if pid == PRO { 50 } else { 5 };
    let state = Rc::new(RefCell::new(State {
        preset: 1,
        bands: [flat; 10],
        ..State::default()
    }));
    let link = Link {
        pid,
        io: Box::new(Noa {
            pid,
            sequence: None,
            wire: [0; 91],
            state: state.clone(),
        }),
    };
    (
        link,
        state,
        Equalizer::from_registers(pid, Bank::Game, [flat; 10]).unwrap(),
    )
}

#[test]
fn soundbar_reconnect_uses_one_selector_and_never_replays_observed_gains() -> Result<()> {
    use crate::catalog::restore::Request;
    for pid in [PRO, X] {
        let (mut link, state, original) = soundbar(pid);
        let mut selected = original;
        selected.preset = Bank::Custom;
        let recall = |link: &mut Link| {
            Request::exercise_speaker_restore(
                link,
                Value::SoundbarEq(original),
                Value::SoundbarEq(selected),
            )
        };
        // Include the Pro's 49 and 50 registers, both displayed as zero.
        let fresh = if pid == PRO { [49; 10] } else { [7; 10] };
        state.borrow_mut().bands = fresh;
        assert_eq!(recall(&mut link)?, 1);
        assert_eq!(recall(&mut link)?, 0);
        assert_eq!(state.borrow().writes, [vec![2, 8, 2, 0, 16]]);
        assert_eq!(state.borrow().bands, fresh);
        state.borrow_mut().preset = 1;
        state.borrow_mut().fault = Some(Fault::EditOnSelect);
        assert!(recall(&mut link).is_err());
        let s = state.borrow();
        assert_eq!(s.writes.len(), 2);
        assert_eq!(s.writes[1], [2, 8, 2, 0, 16]);
        assert_eq!(s.bands[0], fresh[0] + 1);
    }
    Ok(())
}

#[test]
fn soundbar_reports_match_each_selector_scale_and_preset() -> Result<()> {
    for (pid, bank, limit, scale) in [(PRO, 0, 12, 100), (X, 1, 10, 10)] {
        let (mut link, state, mut old) = soundbar(pid);
        assert_eq!(EQ.read(&mut link)?, Value::SoundbarEq(old));
        for (title, code) in [("Movie", 3), ("Default", 0), ("Music", 2), ("Game", 1)] {
            let target = old.target(pid, title, false, &[0; 10]).unwrap();
            EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(target))?;
            assert_eq!(state.borrow().writes.last().unwrap(), &[2, 8, 2, 0, code]);
            assert_eq!(EQ.read(&mut link)?, Value::SoundbarEq(target));
            old = target;
        }
        state.borrow_mut().writes.clear();
        for (gain, level) in [(-limit, 0), (0, scale / 2), (limit, scale)] {
            let target = old.target(pid, "Game", true, &[gain; 10]).unwrap();
            assert_eq!(target.gains(), [gain; 10]);
            EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(target))?;
            assert_eq!(EQ.read(&mut link)?, Value::SoundbarEq(target));
            let writes = &state.borrow().writes;
            assert_eq!(writes[0], [2, 8, 2, 0, 16]);
            assert_eq!(
                writes.last().unwrap(),
                &[&[11, 8, 4, bank][..], &[level; 10]].concat()
            );
            old = target;
        }
        assert_eq!(state.borrow().writes.len(), 4);
        for gain in -limit..=limit {
            let target = old.target(pid, "Custom", true, &[gain; 10]).unwrap();
            assert_eq!(
                target.gains(),
                [if pid == X { gain & !1 } else { gain }; 10]
            );
        }
        assert!(old.target(pid, "Custom", true, &[limit + 1; 10]).is_none());
        assert!(old.target(pid, "Custom", true, &[-limit - 1; 10]).is_none());
        assert!(old.target(pid, "Custom", true, &[0; 9]).is_none());
        assert!(
            old.target(if pid == X { PRO } else { X }, "Game", false, &[0; 10])
                .is_none()
        );
        state.borrow_mut().bands[0] = scale + 1;
        assert!(EQ.read(&mut link).is_err());
    }
    Ok(())
}

#[test]
fn soundbar_recovery_is_conditional_and_never_replays_bands() -> Result<()> {
    use Fault::*;
    for pid in [PRO, X] {
        for (fault, count) in [
            (WrongBank, 0),
            (ShortRead, 0),
            (TogglePreset, 0),
            (IgnoreSelect, 1),
            (SwitchSource, 1),
            (EditOnSelect, 1),
            (IgnoreBands, 3),
            (ForeignEdit, 2),
        ] {
            let (mut link, state, old) = soundbar(pid);
            let next = old.target(pid, "Custom", true, &[-6; 10]).unwrap();
            state.borrow_mut().fault = Some(fault);
            let error = EQ
                .change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(next))
                .unwrap_err();
            let s = state.borrow();
            assert_eq!(s.writes.len(), count, "{pid:04X} {fault:?}: {error}");
            if fault == IgnoreBands {
                assert_eq!(s.writes[2], [2, 8, 2, 0, 1]);
                assert_eq!(s.preset, 1);
                assert!(error.to_string().contains("restored"));
            }
            if fault == ForeignEdit {
                assert_eq!(s.preset, 16);
                assert_eq!(s.bands[1], 1);
            }
        }
        for op in [2, 4] {
            let (mut link, state, old) = soundbar(pid);
            let next = old.target(pid, "Custom", true, &[6; 10]).unwrap();
            state.borrow_mut().reject = Some([8, op]);
            EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(next))?;
            assert_eq!(state.borrow().writes.len(), 2);
            assert_eq!(EQ.read(&mut link)?, Value::SoundbarEq(next));
        }
        let (mut link, state, old) = soundbar(pid);
        let next = old.target(pid, "Music", false, &[0; 10]).unwrap();
        state.borrow_mut().bands[3] -= 1;
        assert!(
            EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(next))
                .is_err()
        );
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn soundbar_pro_preserves_unedited_registers_and_rejects_headset_routing() -> Result<()> {
    let (mut link, state, _) = soundbar(PRO);
    state.borrow_mut().bands = [49; 10];
    let Value::SoundbarEq(old) = EQ.read(&mut link)? else {
        panic!()
    };
    assert_eq!(old.gains(), [0; 10]);
    let mut gains = old.gains();
    gains[3] = 6;
    let target = old.target(PRO, "Custom", true, &gains).unwrap();
    state.borrow_mut().headset = true;
    assert!(
        EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(target))
            .is_err()
    );
    assert!(state.borrow().writes.is_empty());
    state.borrow_mut().headset = false;
    EQ.change(&mut link, Value::SoundbarEq(old), Value::SoundbarEq(target))?;
    assert_eq!(
        state.borrow().bands,
        [49, 49, 49, 75, 49, 49, 49, 49, 49, 49]
    );
    Ok(())
}

#[test]
fn soundbar_wire_allowlist_excludes_other_models_banks_gains_and_trailing_data() {
    for (pid, bank, max) in [(PRO, 0, 100), (X, 1, 10)] {
        let mut write = [0; 90];
        write[1] = 31;
        write[5..9].copy_from_slice(&[11, 8, 4, bank]);
        write[9..19].fill(max);
        assert!(layout(pid).unwrap().encode(&write).is_ok());
        for base in [0x532, 0x5a3] {
            assert!(layout(base).unwrap().encode(&write).is_err());
        }
        for (index, value) in [
            (1, 63),
            (5, 9),
            (8, 1 - bank),
            (9, max + 1),
            (18, max + 1),
            (19, 1),
            (59, 1),
        ] {
            let mut bad = write;
            bad[index] = value;
            assert!(layout(pid).unwrap().encode(&bad).is_err());
        }
    }
}

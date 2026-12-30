//! Simulate the complete numbered-report transport. Keep status, size,
//! transaction IDs and XOR validation in the path used by actual devices.
use super::*;
use crate::{
    catalog::{
        Change, Control, Session, Value,
        speakers::{
            presets::{Action, Bank, Choice, Speaker},
            v2::{Equalizer, PRO, V2, X},
        },
    },
    link::Link,
};
use anyhow::bail;
use std::{cell::RefCell, rc::Rc};

const EQ: Control = Control::PlaybackEq;

#[test]
fn nommo_pro_discards_unfinished_frames_but_checks_every_finished_reply() -> Result<()> {
    let layout = layout(PRO).unwrap();
    let mut wire = [0; 91];
    wire[..11].copy_from_slice(&[7, 2, 31, 0, 0, 0, 2, 8, 0x82, 0, 3]);
    wire[89] = 2 ^ 8 ^ 0x82 ^ 3;
    for (start, end) in [(0, 91), (1, 91), (0, 90)] {
        let mut calls = 0;
        let reply = layout.receive(None, |bytes| {
            let n = end - start;
            bytes[..n].copy_from_slice(&wire[start..end]);
            if calls < 2 {
                bytes[1 - start] = calls;
                bytes[89 - start] ^= 0xff;
            }
            calls += 1;
            Ok(n)
        })?;
        assert_eq!(calls, 3);
        assert_eq!(reply[8..10], [0, 3]);
    }
    for status in [0, 1, 2, 3, 4, 5] {
        let mut calls = 0;
        let reply = layout.receive(None, |bytes| {
            calls += 1;
            bytes.copy_from_slice(&wire);
            bytes[1] = status;
            bytes[89] ^= 1;
            Ok(bytes.len())
        });
        assert!(reply.is_err());
        assert_eq!(calls, if status < 2 { 10 } else { 1 });
    }
    Ok(())
}

#[derive(Default)]
pub(in crate::catalog) struct Sim {
    pub mode: u8,
    pub brightness: u8,
    pub log: Vec<[u8; 90]>,
    pub ignore: Option<[u8; 2]>,
    pub lose_ack: Option<[u8; 2]>,
    pub fail_row: bool,
    preset: u8,
    delay: u16,
    eco: u8,
    bands: [u8; 10],
    empty_get: Option<u8>,
    malformed: bool,
    change_on_read: bool,
    drift: bool,
}
impl Sim {
    pub fn writes(&self) -> Vec<Vec<u8>> {
        self.log
            .iter()
            .filter(|p| p[7] < 128)
            .map(|p| p[5..8 + usize::from(p[5])].to_vec())
            .collect()
    }
    pub fn link(s: &Rc<RefCell<Self>>, pid: u16) -> Link {
        Link {
            pid,
            io: Box::new(Fake {
                pid,
                state: s.clone(),
            }),
        }
    }
}
pub(in crate::catalog) fn fake(pid: u16) -> (Link, Rc<RefCell<Sim>>) {
    let state = Rc::new(RefCell::new(Sim {
        brightness: 177,
        preset: 1,
        delay: 900,
        bands: [12; 10],
        ..Default::default()
    }));
    (Sim::link(&state, pid), state)
}
struct Fake {
    pid: u16,
    state: Rc<RefCell<Sim>>,
}
impl Transport for Fake {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        let wire = layout(self.pid).unwrap().encode(data)?;
        assert_eq!(wire[0], 7);
        assert_eq!(wire[1..], data[..]);
        let mut s = self.state.borrow_mut();
        s.log.push(*data);
        if s.ignore.as_ref().is_some_and(|x| *x == data[6..8]) {
            return Ok(());
        }
        match data[6..8] {
            [0, 4] => s.mode = data[8],
            [7, 3] => {
                s.delay = u16::from_be_bytes([data[8], data[9]]);
                s.eco = 1;
            }
            [7, 8] => s.eco = data[9],
            [8, 2] => {
                s.preset = data[9];
                if self.pid == X {
                    s.bands.fill(12);
                }
            }
            [8, 4] => {
                if s.drift {
                    s.bands[0] = 13;
                } else {
                    s.bands.copy_from_slice(&data[9..19]);
                    s.preset = 16;
                }
            }
            [15, 3] if s.fail_row => bail!("Interrupted row"),
            [15, 2 | 3] | [_, 128..=255] => (),
            _ => panic!("Unexpected write"),
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut s = self.state.borrow_mut();
        let mut b = *s.log.last().unwrap();
        if s.lose_ack.as_ref().is_some_and(|x| *x == b[6..8]) {
            bail!("Acknowledgement lost");
        }
        match b[6..8] {
            [0, 0x84] => b[8] = s.mode,
            [7, 0x83] => b[8..10].copy_from_slice(&s.delay.to_be_bytes()),
            [7, 0x88] => b[9] = s.eco,
            // On 055A the returned length mirrors the GET. A zero-length
            // request gets a successful reply with no usable data (#38).
            [8, op @ (0x82 | 0x84)] if b[5] == 0 || s.empty_get == Some(op) => b[5] = 0,
            [8, 0x82] => b[9] = s.preset,
            [8, 0x84] => {
                if s.malformed {
                    b[5] = 9;
                }
                b[9..19].copy_from_slice(&s.bands);
                if s.change_on_read {
                    s.preset = 2;
                }
            }
            [15, 0x84] => b[10] = s.brightness,
            [15, 3] => panic!("No row acknowledgements"),
            [_, 0..=127] => (),
            _ => panic!("Unexpected getter"),
        }
        let mut wire = [0; 91];
        wire[0] = 7;
        wire[1] = 2;
        wire[2..89].copy_from_slice(&b[1..88]);
        wire[89] = xor(&b[if self.pid == PRO { 1 } else { 2 }..88]);
        layout(self.pid).unwrap().decode(&wire)
    }
}
fn value(preset: Bank, bands: [i8; 10]) -> Value {
    Value::NommoEq(Equalizer { preset, bands })
}

#[test]
fn x_timeout_preserves_eco_only_after_verified_change() -> Result<()> {
    let delay = Control::SilenceTimeout;
    let change = |l: &mut Link| delay.change(l, Value::Sleep(900), Value::Sleep(1800));
    for enabled in [0, 1] {
        let (mut l, s) = fake(X);
        s.borrow_mut().eco = enabled;
        s.borrow_mut().lose_ack = Some([7, 3]);
        change(&mut l)?;
        assert_eq!(s.borrow().eco, enabled);
        assert_eq!(s.borrow().delay, 1800);
        let mut writes = vec![vec![2, 7, 3, 7, 8]];
        if enabled == 0 {
            writes.push(vec![2, 7, 8, 0, 0]);
        }
        assert_eq!(s.borrow().writes(), writes);
    }
    let (mut l, s) = fake(X);
    s.borrow_mut().ignore = Some([7, 3]);
    assert!(change(&mut l).is_err());
    assert_eq!(s.borrow().writes().len(), 1);
    s.borrow_mut().ignore = Some([7, 8]);
    assert!(change(&mut l).is_err());
    assert_eq!(s.borrow().writes().len(), 3);
    Ok(())
}

#[test]
fn numbered_speaker_reports_are_exact_and_never_probe_effects() {
    for pid in [PRO, V2, X] {
        let l = layout(pid).unwrap();
        let encode = |tx: u8, payload: &[u8]| {
            let mut b = [0; 90];
            b[1] = tx;
            b[5..5 + payload.len()].copy_from_slice(payload);
            l.encode(&b).is_ok()
        };
        let eq = if pid == X { 63 } else { 31 };
        for (body, yes) in [
            (&[0, 8, 0x82][..], false),
            (&[0, 8, 0x84][..], false),
            (&[2, 8, 0x82][..], true),
            (&[11, 8, 0x84][..], true),
            (&[2, 8, 0x82, 1][..], false),
            (&[11, 8, 0x84, 1][..], false),
            (&[2, 8, 2, 1, 4][..], false),
            (&[2, 8, 2, 1, 1][..], pid == V2),
            (&[2, 8, 2, 0, 0][..], pid != V2),
            (&[2, 8, 2, 0, 4][..], false),
            (&[2, 8, 2, 0, 16][..], pid == PRO),
            (&[2, 8, 2, 1, 0][..], false),
            (&[11, 8, 4, 1, 12][..], false),
            (&[11, 8, 4, 0, 25][..], false),
            (&[9, 8, 4, 0, 12][..], false),
            (&[11, 8, 4, 0, 12][..], true),
        ] {
            assert_eq!(encode(eq, body), yes, "{pid:04X}: {body:?}");
            assert!(!encode(if pid == X { 31 } else { 63 }, body));
        }
        for (body, yes) in [
            (&[2, 0, 0x84][..], pid == PRO),
            (&[2, 0, 4, 3][..], pid == PRO),
            (&[2, 0, 4, 0][..], pid == PRO),
            (&[2, 0, 4, 1][..], false),
            (&[80, 15, 0x80][..], false),
            (&[80, 15, 0x81, 16][..], false),
            (&[80, 15, 0x82][..], false),
            (&[3, 15, 0x84, 1, 0][..], pid != X),
            (&[3, 15, 4, 0, 0, 77][..], false),
            (&[6, 15, 2, 0, 0, 8, 0, 0][..], pid == PRO),
            (&[6, 15, 2, 0, 0, 8, 0, 1][..], pid == V2),
            (&[6, 15, 2, 0, 0, 0][..], pid == V2),
            (&[6, 15, 2, 1, 0, 8][..], false),
            (&[6, 15, 2, 0, 0, 3][..], false),
            (&[41, 15, 3, 0, 0, 0, 0, 11][..], pid != X),
            (&[41, 15, 3, 1, 0, 0, 0, 11][..], false),
            (&[41, 15, 3, 0, 0, 1, 0, 11][..], false),
            (&[41, 15, 3, 0, 0, 0, 0, 12][..], false),
            (&[38, 15, 3, 0, 0, 0, 0, 10][..], false),
        ] {
            assert_eq!(encode(31, body), yes, "{pid:04X}: {body:?}");
            assert!(!encode(63, body));
        }
    }
}
const FLAT: [i8; 10] = [0; 10];
const CURVE: [i8; 10] = [-12, 12, -1, 1, 0, 2, 3, -4, -5, 6];

#[test]
fn nommo_reconnect_preserves_new_custom_registers_on_each_transport() -> Result<()> {
    use crate::catalog::restore::Request;
    for pid in [PRO, V2, X] {
        let (mut link, state) = fake(pid);
        let selected = if pid == PRO {
            Bank::Custom
        } else {
            Bank::Music
        };
        let resume = |link: &mut Link| {
            Request::exercise_speaker_restore(link, value(Bank::Game, FLAT), value(selected, FLAT))
        };
        let fresh = CURVE.map(|n| (12 + n) as u8);
        state.borrow_mut().bands = fresh;
        assert_eq!(resume(&mut link)?, usize::from(pid != X));
        assert_eq!(resume(&mut link)?, 0);
        let writes = state.borrow().writes();
        match pid {
            PRO => assert_eq!(writes, [vec![2, 8, 2, 0, 16]]),
            V2 => assert_eq!(writes, [vec![2, 8, 2, 1, 2]]),
            X => assert!(writes.is_empty()),
            _ => unreachable!(),
        }
        assert_eq!(state.borrow().bands, fresh);
    }
    Ok(())
}

#[test]
fn selector_and_ten_bands_round_trip_with_model_specific_reports() -> Result<()> {
    for (pid, tx, profile, music, movie) in
        [(PRO, 31, 0, 2, 3), (V2, 31, 1, 2, 3), (X, 63, 0, 3, 2)]
    {
        let (mut l, s) = fake(pid);
        let old = EQ.read(&mut l)?;
        assert_eq!(old, value(Bank::Game, FLAT));
        assert_eq!(s.borrow().log.len(), 3);
        for ((b, size), op) in s
            .borrow()
            .log
            .iter()
            .zip([2, 11, 2])
            .zip([0x82, 0x84, 0x82])
        {
            assert_eq!((b[1], b[5], b[6], b[7]), (tx, size, 8, op));
            assert_eq!(b[8..88], [0; 80]);
        }
        let custom = value(Bank::Custom, CURVE);
        s.borrow_mut().lose_ack = Some([8, 4]);
        EQ.change(&mut l, old, custom)?;
        assert_eq!(EQ.read(&mut l)?, custom);
        let mut writes = s.borrow().writes();
        if pid == PRO {
            assert_eq!(writes.remove(0), [2, 8, 2, 0, 16]);
        }
        assert_eq!(writes, [[11, 8, 4, 0, 0, 24, 11, 13, 12, 14, 15, 8, 7, 18]]);
        let mut before = custom;
        for (bank, code) in [(Bank::Music, music), (Bank::Movie, movie), (Bank::Game, 1)] {
            let after = value(bank, if pid == X { FLAT } else { CURVE });
            s.borrow_mut().log.clear();
            EQ.change(&mut l, before, after)?;
            assert_eq!(EQ.read(&mut l)?, after);
            assert_eq!(s.borrow().writes(), [[2, 8, 2, profile, code]]);
            before = after;
        }
    }
    Ok(())
}

#[test]
fn pro_rejects_empty_successes_and_unverified_input_source_commands() {
    use crate::catalog::{
        PRODUCTS,
        listening::{Field, Mode},
    };
    let (mut link, sim) = fake(PRO);
    for op in [0x82, 0x84] {
        sim.borrow_mut().empty_get = Some(op);
        assert!(
            EQ.change(&mut link, value(Bank::Game, FLAT), value(Bank::Music, FLAT))
                .is_err()
        );
    }
    assert!(sim.borrow().writes().is_empty());
    sim.borrow_mut().log.clear();
    let source = Field::BluetoothSwitch;
    assert!(
        !PRODUCTS[&PRO]
            .controls
            .contains(&Control::Listening(source))
    );
    assert!(source.read(&mut link).is_err());
    assert!(
        source
            .write(&mut link, Value::AudioMode(Mode::Bluetooth))
            .is_err()
    );
    assert!(sim.borrow().log.is_empty());
    for selector in [0, 1] {
        for (op, value) in [(0x8a, 0), (0x0a, 3)] {
            let mut b = [0; 90];
            b[1] = 31;
            b[5..10].copy_from_slice(&[2, 8, op, selector, value]);
            assert!(layout(PRO).unwrap().encode(&b).is_err());
        }
    }
}

#[test]
fn pro_default_readback_preserves_custom_gains_even_after_a_lost_reply() -> Result<()> {
    let (mut link, sim) = fake(PRO);
    sim.borrow_mut().preset = 3;
    sim.borrow_mut().bands = CURVE.map(|n| (n + 12) as u8);
    sim.borrow_mut().lose_ack = Some([8, 2]);
    let old = EQ.read(&mut link)?;
    assert_eq!(old, value(Bank::Movie, CURVE));
    let default = value(Bank::Default, CURVE);
    EQ.change(&mut link, old, default)?;
    assert_eq!(EQ.read(&mut link)?, default);
    assert_eq!(sim.borrow().writes(), [[2, 8, 2, 0, 0]]);
    sim.borrow_mut().ignore = Some([8, 4]);
    sim.borrow_mut().log.clear();
    assert!(
        EQ.change(&mut link, default, value(Bank::Custom, FLAT))
            .is_err()
    );
    assert_eq!(EQ.read(&mut link)?, default);
    let writes = sim.borrow().writes();
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0], [2, 8, 2, 0, 16]);
    assert_eq!(writes[2], [2, 8, 2, 0, 0]);
    Ok(())
}

#[test]
fn nommo_rejects_stale_malformed_and_echo_only_equalizers() -> Result<()> {
    let old = value(Bank::Game, FLAT);
    let next = value(Bank::Custom, CURVE);
    for pid in [PRO, V2, X] {
        let (mut l, s) = fake(pid);
        s.borrow_mut().bands[9] = 25;
        assert!(EQ.read(&mut l).is_err());
        s.borrow_mut().bands[9] = 13;
        assert!(EQ.change(&mut l, old, next).is_err());
        s.borrow_mut().bands[9] = 12;
        s.borrow_mut().malformed = true;
        assert!(EQ.read(&mut l).is_err());
        s.borrow_mut().malformed = false;
        s.borrow_mut().change_on_read = true;
        assert!(EQ.read(&mut l).is_err());
        s.borrow_mut().change_on_read = false;
        s.borrow_mut().preset = 255;
        assert!(EQ.read(&mut l).is_err());
        s.borrow_mut().preset = 1;
        assert!(
            EQ.change(&mut l, old, value(Bank::Custom, [13; 10]))
                .is_err()
        );
        assert!(EQ.change(&mut l, old, value(Bank::Movie, CURVE)).is_err());
        assert!(s.borrow().writes().is_empty());
        s.borrow_mut().ignore = Some([8, 2]);
        assert!(EQ.change(&mut l, old, value(Bank::Music, FLAT)).is_err());
        assert_eq!(s.borrow().writes().len(), 1);
        s.borrow_mut().log.clear();
        s.borrow_mut().ignore = Some([8, 4]);
        assert!(EQ.change(&mut l, old, next).is_err());
        assert_eq!(EQ.read(&mut l)?, old);
        let writes = s.borrow().writes();
        if pid == PRO {
            assert_eq!(writes.len(), 3);
            assert_eq!(writes[2], [2, 8, 2, 0, 1]);
        } else {
            assert_eq!(writes.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn pro_pod_recall_from_default_allows_the_next_editor_change() -> Result<()> {
    let (mut link, s) = fake(PRO);
    s.borrow_mut().preset = 0;
    s.borrow_mut().bands = CURVE.map(|n| (n + 12) as u8);
    let before = EQ.read(&mut link)?;
    assert_eq!(before, value(Bank::Default, CURVE));
    let mut editor = Session::from_controls(link, vec![(EQ, before)], None);
    let action = Action {
        target: Speaker {
            pid: PRO,
            key: [1; 32],
        },
        choice: Choice::Specific(Bank::Music),
    };
    let recalled = action.switch(&mut Sim::link(&s, PRO))?;
    let previous = action.finish(&mut editor, Ok(recalled)).unwrap();
    assert_eq!(previous, value(Bank::Music, CURVE));
    editor.apply(Change {
        pid: PRO,
        control: EQ,
        previous,
        next: value(Bank::Custom, CURVE),
    })?;
    assert_eq!(s.borrow().writes(), [[2, 8, 2, 0, 2], [2, 8, 2, 0, 16]]);
    Ok(())
}

#[test]
fn failed_pod_recall_invalidates_only_the_matching_eq() -> Result<()> {
    let action = Action {
        target: Speaker {
            pid: PRO,
            key: [1; 32],
        },
        choice: Choice::Down,
    };
    for pid in [PRO, V2] {
        let (mut link, s) = fake(pid);
        let eq = (EQ, EQ.read(&mut link)?);
        let timeout = (Control::SilenceTimeout, Value::Sleep(900));
        let mut editor = Session::from_controls(link, vec![eq, timeout], None);
        let error = Err("Speaker disconnected.".to_string());
        assert_eq!(action.finish(&mut editor, error.clone()), error);
        let (_, allowed) = editor.0.unwrap();
        if pid == PRO {
            assert_eq!(allowed, [timeout]);
        } else {
            assert_eq!(allowed, [eq, timeout]);
        }
        assert!(s.borrow().writes().is_empty());
    }
    Ok(())
}

#[test]
fn pro_pod_recall_preserves_dormant_bands_and_external_edits_prevent_rollback() -> Result<()> {
    let (mut l, s) = fake(PRO);
    s.borrow_mut().bands = CURVE.map(|n| (n + 12) as u8);
    let action = Action {
        target: Speaker {
            pid: PRO,
            key: [1; 32],
        },
        choice: Choice::Specific(Bank::Custom),
    };
    assert_eq!(action.switch(&mut l)?, value(Bank::Custom, CURVE));
    assert_eq!(s.borrow().writes(), [[2, 8, 2, 0, 16]]);
    s.borrow_mut().preset = 1;
    s.borrow_mut().log.clear();
    s.borrow_mut().drift = true;
    assert!(
        EQ.change(&mut l, value(Bank::Game, CURVE), value(Bank::Custom, FLAT))
            .is_err()
    );
    assert_eq!(s.borrow().writes().len(), 2);
    assert_eq!(s.borrow().bands[0], 13);
    Ok(())
}

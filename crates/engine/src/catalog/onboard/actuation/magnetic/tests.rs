use super::*;
use crate::{catalog::Session, link::Transport};
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct Board {
    mode: u8,
    tested: BTreeSet<u8>,
    types: BTreeMap<u8, [u8; 2]>,
    writes: Vec<Vec<u8>>,
    reply_lost: bool,
    lose_stop: bool,
    bottom_fails: bool,
    bad_ids: bool,
    changed: bool,
}
struct Unit {
    tx: u8,
    data: Rc<RefCell<Board>>,
    last: [u8; 90],
}
impl Transport for Unit {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        assert_eq!(p[1], self.tx);
        self.last = *p;
        let mut d = self.data.borrow_mut();
        if p[7] >= 0x80 {
            return Ok(());
        }
        let end = 8 + usize::from(p[5]);
        d.writes.push(p[6..end].to_vec());
        match &p[6..end] {
            [0, 4, m, 0] => d.mode = *m,
            [254, 45 | 46, 31] => assert_eq!(d.mode, 2),
            [2, 0x40, 0] => {
                d.tested.insert(31);
            }
            [2, 0x40, 1 | 2] => {}
            [2, 0x43, rows @ ..] => {
                assert!(rows.len().is_multiple_of(3) && rows.len() <= 78);
                for r in rows.chunks_exact(3) {
                    assert!((1..=254).contains(&r[0]));
                    d.types.insert(r[0], [r[1], r[2]]);
                }
            }
            [2, 0x41, 0] => d.tested.clear(),
            _ => panic!("Unexpected calibration command"),
        }
        if std::mem::take(&mut d.reply_lost) || (d.lose_stop && p[6..end] == [2, 0x40, 0]) {
            bail!("Lost acknowledgement")
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut r = self.last;
        let n = r[5] as usize;
        let d = self.data.borrow();
        r[0] = 2;
        match (r[6], r[7]) {
            (0, 0x82) => r[8] = if d.changed { b'B' } else { b'A' },
            (0, 0x84) => r[8] = d.mode,
            (254, 0xae) => r[9] = u8::from(d.bottom_fails),
            (254, 0xad) => r[9] = 0,
            (2, 0xc1) => r[8] = 2,
            (2, 0xc2) => {
                for pair in r[8..8 + n].chunks_exact_mut(2) {
                    pair[1] = u8::from(d.tested.contains(&pair[0]));
                }
                if d.bad_ids {
                    r[8] ^= 1;
                }
            }
            (2, 0xc3) => {
                for row in r[8..8 + n].chunks_exact_mut(3) {
                    let v = d.types.get(&row[0]).copied().unwrap_or([1, 40]);
                    row[1..].copy_from_slice(&v);
                }
            }
            (_, 0..=127) => {}
            _ => panic!("Unexpected calibration read"),
        }
        r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(r)
    }
}
fn fixture(pid: u16) -> (Session, Rc<RefCell<Board>>) {
    let data = Rc::new(RefCell::new(Board::default()));
    let link = Link {
        pid,
        io: Box::new(Unit {
            tx: if pid == 757 { 0x80 } else { 0 },
            last: [0; 90],
            data: data.clone(),
        }),
    };
    (Session::from_controls(link, vec![], None), data)
}
#[test]
fn switch_ids_include_locked_modifiers_and_exclude_volume_controls() -> Result<()> {
    for (pid, total) in [(740, 68), (746, 87), (756, 67), (757, 67)] {
        let p = &PRODUCTS[&pid];
        let ids = key_ids(p)?;
        assert!(p.tabs().contains(&"Calibration"));
        assert_eq!(ids.len(), total);
        for (name, id) in [
            ("KEY_WINDOWS", 127),
            ("KEY_FN", 59),
            ("KEY_A", 31),
            ("KEY_SPACEBAR", 61),
        ] {
            assert_eq!(
                address(
                    p,
                    p.layout().buttons.iter().find(|b| b.input == name).unwrap()
                ),
                Some(id)
            );
        }
        let (mut session, data) = fixture(pid);
        let t = Request::inspect(pid).run(&mut session)?.table;
        assert!(data.borrow().writes.is_empty());
        assert_eq!(t.types.len(), if pid >= 756 { total } else { 0 });
    }
    Ok(())
}
#[test]
fn held_and_released_readings_restore_initial_input_mode_on_every_exit() -> Result<()> {
    for (pid, mode) in [(740, 3), (746, 0)] {
        for case in 0..4 {
            let (mut session, d) = fixture(pid);
            d.borrow_mut().mode = mode;
            d.borrow_mut().bottom_fails = case == 1;
            d.borrow_mut().reply_lost = case == 2;
            let t = Request::inspect(pid).run(&mut session)?.table;
            let (r, h) = Request::start(pid, t, [31].into(), None);
            if case == 3 {
                h.send(Step::Cancel)
            } else {
                h.send(Step::Next);
                h.send(Step::Save);
            }
            let result = r.run(&mut session);
            let state = d.borrow();
            assert_eq!(state.mode, mode);
            if case == 0 {
                assert_eq!(result?.outcome, Outcome::Saved);
                assert_eq!(
                    state.writes,
                    vec![
                        vec![0, 4, 2, 0],
                        vec![254, 46, 31],
                        vec![254, 45, 31],
                        vec![0, 4, mode, 0]
                    ]
                );
            } else {
                if case == 3 {
                    assert_eq!(result?.outcome, Outcome::Stopped);
                } else {
                    assert!(result.is_err());
                }
                assert!(!state.writes.contains(&vec![254, 45, 31]));
            }
        }
    }
    Ok(())
}
#[test]
fn invalid_ids_stale_identity_and_bad_travel_cannot_write() -> Result<()> {
    let (mut session, d) = fixture(757);
    let t = Request::inspect(757).run(&mut session)?.table;
    for (id, v) in [(31, 41), (31, 19), (255, 32), (0, 20)] {
        assert!(
            Request::switches(757, t.clone(), [id].into(), Switch::Generic(v))
                .run(&mut session)
                .is_err()
        );
    }
    d.borrow_mut().bad_ids = true;
    assert!(Request::inspect(757).run(&mut session).is_err());
    d.borrow_mut().bad_ids = false;
    d.borrow_mut().changed = true;
    assert!(Request::reset(757, t).run(&mut session).is_err());
    assert!(d.borrow().writes.is_empty());
    Ok(())
}
#[test]
fn replacement_staging_rolls_back_on_cancel_or_unselected_key() -> Result<()> {
    for case in 0..3 {
        let (mut session, d) = fixture(756);
        let mut b = Records::new(
            &mut session.0.as_mut().unwrap().0,
            Kind::Group,
            [31, 50].into(),
        )?;
        let old = b.snapshot()?;
        let (r, h) = Request::start(756, old.clone(), [31].into(), Some(Switch::Generic(27)));
        let Operation::Session(_, keys, sw, ch) = r.operation else {
            unreachable!()
        };
        h.send(if case == 1 { Step::Alive } else { Step::Save });
        let mut events = [(if case == 0 { 50 } else { 31 }, Mark::Good)].into_iter();
        let result = b.group(&old, &keys, sw, &ch, || {
            if case == 1 {
                h.send(Step::Cancel);
            }
            Ok(events.next())
        });
        if case == 2 {
            let next = result?;
            assert!(next.table.calibrated.contains(&31));
            assert_eq!(next.table.types[&31], Switch::Generic(27));
            assert_eq!(b.reset(&next.table)?.outcome, Outcome::Reset);
            assert!(d.borrow().tested.is_empty());
        } else {
            if case == 0 {
                assert!(result.is_err());
            } else {
                assert_eq!(result?.outcome, Outcome::Stopped);
            }
            assert_eq!(b.snapshot()?, old);
            assert!(d.borrow().writes.contains(&vec![2, 0x40, 2]));
            assert!(!d.borrow().writes.contains(&vec![2, 0x40, 0]));
        }
    }
    Ok(())
}

#[test]
fn closed_wizard_cannot_start_even_when_an_old_save_is_queued() -> Result<()> {
    for pid in [740, 756] {
        let (mut session, d) = fixture(pid);
        let mut b = Records::new(
            &mut session.0.as_mut().unwrap().0,
            kind(pid).unwrap(),
            [31].into(),
        )?;
        let old = b.snapshot()?;
        let (r, h) = Request::start(pid, old.clone(), [31].into(), None);
        h.send(Step::Save);
        drop(h);
        let Operation::Session(_, keys, _, ch) = r.operation else {
            unreachable!()
        };
        let outcome = if pid == 740 {
            b.single(31, &ch)?
        } else {
            b.group(
                &old,
                &keys,
                Some(Switch::Generic(35)),
                &ch,
                || unreachable!(),
            )?
            .outcome
        };
        assert_eq!(outcome, Outcome::Stopped);
        assert!(d.borrow().writes.is_empty());
    }
    Ok(())
}
#[test]
fn lost_switch_command_restores_only_uncommitted_changes() -> Result<()> {
    for save in [true, false] {
        let (mut session, d) = fixture(756);
        let mut b = Records::new(&mut session.0.as_mut().unwrap().0, Kind::Group, [31].into())?;
        let old = b.snapshot()?;
        let (r, h) = Request::start(756, old.clone(), [31].into(), Some(Switch::Generic(35)));
        h.send(Step::Save);
        let Operation::Session(_, keys, sw, ch) = r.operation else {
            unreachable!()
        };
        d.borrow_mut().lose_stop = save;
        d.borrow_mut().reply_lost = !save;
        let mut events = Some((31, Mark::Good));
        assert!(b.group(&old, &keys, sw, &ch, || Ok(events.take())).is_err());
        let state = d.borrow();
        if save {
            assert_eq!(state.types[&31], [2, 35]);
            assert!(
                state
                    .writes
                    .ends_with(&[vec![2, 0x40, 0], vec![2, 0x40, 2]])
            );
            assert_eq!(
                state.writes.iter().filter(|w| **w == [2, 0x40, 0]).count(),
                1
            );
        } else {
            assert_eq!(state.types[&31], [1, 40]);
            assert!(state.writes.iter().all(|w| w[1] == 0x43));
        }
    }
    Ok(())
}

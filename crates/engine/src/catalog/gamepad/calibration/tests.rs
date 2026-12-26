use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

struct Data {
    raw: [u16; 6],
    values: [u8; 33],
    writes: Vec<Vec<u8>>,
    lost: bool,
    ignored: bool,
}
struct Mock(Rc<RefCell<Data>>, [u8; 90], u16);
impl Transport for Mock {
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        self.1 = *p;
        if p[6] == 12 {
            assert!(allowed(layout(self.2).unwrap(), p));
        }
        if p[7] == 0x19 {
            let mut d = self.0.borrow_mut();
            d.writes.push(p[8..59].to_vec());
            if !d.ignored {
                d.values.copy_from_slice(&p[8..41]);
            }
            if d.lost {
                anyhow::bail!("USB timeout");
            }
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut p = self.1;
        p[0] = 2;
        let d = self.0.borrow();
        match p[7] {
            0x93 => p[0] = 5,
            0x99 => {
                p[5] = 33;
                p[9..41].copy_from_slice(&d.values[1..]);
            }
            0x98 => {
                assert_eq!(p[8..11], [80, 12, 0x98]);
                p[5] = 12;
                for (dst, v) in p[8..20].chunks_exact_mut(2).zip(d.raw) {
                    dst.copy_from_slice(&v.to_be_bytes());
                }
            }
            0x19 => {}
            _ => unreachable!(),
        }
        p[88] = p[2..88].iter().fold(0, |acc, b| acc ^ b);
        Ok(p)
    }
}
fn fixture(pid: u16) -> (Session, Rc<RefCell<Data>>) {
    let m = spec(pid).unwrap().full / 2;
    let d = Rc::new(RefCell::new(Data {
        raw: [m, m, m, m, 1900, 1800],
        values: [0; 33],
        writes: vec![],
        lost: false,
        ignored: false,
    }));
    (
        Session::from_controls(
            Link {
                pid,
                io: Box::new(Mock(d.clone(), [0; 90], pid)),
            },
            vec![],
            None,
        ),
        d,
    )
}
fn circle(pid: u16, part: Part) -> Result<(Session, Rc<RefCell<Data>>, u64)> {
    let (mut s, d) = fixture(pid);
    let run = |s: &mut Session, a| s.calibrate_controller(pid, a);
    let full = spec(pid).unwrap().full;
    assert!(run(&mut s, Action::Test)?.part.is_none());
    let id = run(&mut s, Action::Begin(part))?.token;
    let i = part.axis();
    let mid = full / 2;
    for (step, (j, val)) in [(i, full), (i + 1, 0), (i, 0), (i + 1, full)]
        .into_iter()
        .enumerate()
    {
        d.borrow_mut().raw[j] = val;
        assert_eq!(run(&mut s, Action::Next(id))?.step, step);
        d.borrow_mut().raw[j] = mid;
        assert_eq!(run(&mut s, Action::Next(id))?.step, step + 1);
    }
    for (j, val) in [(i, full), (i + 1, 0), (i, 0), (i + 1, full)] {
        d.borrow_mut().raw[j] = val;
        run(&mut s, Action::Read(id))?;
        d.borrow_mut().raw[j] = mid;
    }
    assert!(run(&mut s, Action::Read(id))?.ready);
    assert!(d.borrow().writes.is_empty());
    Ok((s, d, id))
}
#[test]
fn all_stick_scales_write_only_the_selected_segment() -> Result<()> {
    for pid in [
        0xa45, 0xa4c, 0xa57, 0xa5a, 0xa74, 0xa75, 0xa7c, 0xa7d, 0x1025, 0x1030,
    ] {
        assert!(
            crate::catalog::PRODUCTS[&pid]
                .tabs()
                .contains(&"Calibration")
        );
        for part in Part::STICKS {
            let (mut s, d, id) = circle(pid, part)?;
            d.borrow_mut().lost = true;
            assert!(s.calibrate_controller(pid, Action::Save(id))?.saved);
            assert!(s.calibrate_controller(pid, Action::Save(id)).is_err());
            let writes = &d.borrow().writes;
            assert_eq!(writes.len(), 1);
            let mut expected = [0u8; 51];
            expected[0] = part as u8;
            let m = spec(pid).unwrap().full / 2;
            let start = if part == Part::Left { 1 } else { 13 };
            for (out, v) in expected[start..start + 12].chunks_exact_mut(2).zip(
                [m, m * 12 / 100, (u32::from(m) * 188 / 100) as u16]
                    .into_iter()
                    .cycle(),
            ) {
                out.copy_from_slice(&v.to_be_bytes());
            }
            assert_eq!(writes[0], expected);
        }
    }
    Ok(())
}
#[test]
fn stale_link_incomplete_capture_or_changed_table_cannot_write() -> Result<()> {
    for pid in [0xa59, 0xa78, 0x1013, 0x1027, 0x1032] {
        assert!(spec(pid).is_none());
    }
    let pid = 0xa57;
    let (mut s, d, id) = circle(pid, Part::Right)?;
    d.borrow_mut().values[13] = 123;
    assert!(s.calibrate_controller(pid, Action::Save(id)).is_err());
    let id = s
        .calibrate_controller(pid, Action::Begin(Part::Left))?
        .token;
    assert!(s.calibrate_controller(pid, Action::Save(id)).is_err());
    s.forget_removed(&[]);
    assert!(s.calibrate_controller(pid, Action::Read(id)).is_err());
    assert!(d.borrow().writes.is_empty());
    let (mut s, d, id) = circle(pid, Part::Right)?;
    d.borrow_mut().ignored = true;
    assert!(s.calibrate_controller(pid, Action::Save(id)).is_err());
    assert_eq!(d.borrow().writes.len(), 1);
    Ok(())
}
#[test]
fn trigger_holds_reset_with_motion_and_require_stable_averages() -> Result<()> {
    for part in Part::TRIGGERS {
        let spec = spec(0xa74).unwrap();
        let mut raw = Raw([4096, 4096, 4096, 4096, 1900, 1900]);
        let mut progress = measure::Progress::begin(spec, part, raw)?;
        let mut state = State::live(spec, raw);
        let mut clock = Instant::now();
        for (val, count) in [(200, 16), (1500, 11), (200, 26), (1900, 36)] {
            raw.0[part.axis()] = val;
            let mut ready = false;
            for _ in 0..count {
                assert!(!ready);
                clock += Duration::from_millis(100);
                ready = progress.observe(spec, part, raw, clock, false, &mut state)?;
            }
            assert_eq!(ready, count > 20);
            if ready {
                progress.trigger_mean(spec, part, [val, val - 1, val + 1, val, val], &mut state)?;
            }
        }
        assert_eq!(
            progress.result(),
            Some(protocol::Values([98, 1941, 0, 0, 0, 0]))
        );
        let (mut s, d) = fixture(0xa74);
        let link = &mut s.0.as_mut().unwrap().0;
        let old = protocol::read(link, spec, part)?;
        protocol::commit(link, spec, part, old, progress.result().unwrap())?;
        let mut expected = [0u8; 51];
        let n = if part == Part::LeftTrigger { 25 } else { 29 };
        expected[0] = part as u8;
        expected[n..n + 4].copy_from_slice(&[0, 98, 7, 149]);
        assert_eq!(d.borrow().writes[0], expected);
    }
    Ok(())
}
#[test]
fn trigger_thresholds_and_report_scope_are_model_specific() {
    let mut packet = [0_u8; 90];
    packet[5..13].copy_from_slice(&[51, 12, 0x19, 4, 0, 0, 0, 0]);
    packet[33..37].copy_from_slice(&[0x01, 0xc2, 0x07, 0x08]);
    let route = layout(0xa74).unwrap();
    assert!(allowed(route, &packet));
    assert!(!allowed(layout(0xa7c).unwrap(), &packet));
    assert!(!allowed(layout(0xa45).unwrap(), &packet));
    packet[52] = 1;
    assert!(!allowed(route, &packet));
}

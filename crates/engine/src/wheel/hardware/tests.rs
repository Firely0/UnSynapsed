use super::*;
use crate::link::{DeviceStatus, Transport};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

#[test]
fn active_stage_is_index_within_enabled_stages() {
    let wheel = Wheel {
        enabled: [true, false, false, false, false, true],
        active: CUSTOM,
        ..Default::default()
    };
    assert_eq!(stages(&wheel), [1, 2, 2, 0x81, 0x86, 0, 0, 0, 0]);
    let loaded = decode_stages(&stages(&wheel)).unwrap();
    assert_eq!(loaded.active, CUSTOM);
    assert_eq!(loaded.enabled, wheel.enabled);
    assert!(decode_stages(&[1, 1, 2, 129, 129]).is_err());
    assert!(decode_stages(&[1, 2, 1, 130]).is_err());
    assert!(decode_stages(&[1, 2, 2, 129, 134]).is_ok());
    assert!(decode_stages(&[1, 2, 2, 129, 135]).is_err());
}
#[test]
fn generator_matches_both_reference_directions() {
    // Reference values calculated from the captured middleware with the
    // factory control points, then an asymmetric synthetic pair.
    let mut w = Wheel::default();
    let g = Generator::new(&w);
    assert_eq!(&g.settings[20..], &[0, 48, 0, 48, 0, 3]);
    assert_eq!(g.settings[8..12], 11.0592f32.to_le_bytes());
    assert_eq!(g.chunks[0][15..19], 0.0048f32.to_le_bytes());
    assert_eq!(g.chunks[0][19..23], 0.0008712f32.to_le_bytes());
    assert_eq!(g.chunks.len(), 13);
    assert_eq!(g.chunks[1][..7], [1, 6, 1, 0, 8, 0, 8]);
    assert_eq!(g.chunks[12][7..11], (-720.0f32).to_le_bytes());
    let up = Curve {
        steps: 41,
        tension: 35,
        points: [(0., 0.), (8., 58.), (31., 77.), (55., 5.), (100., 0.)]
            .map(|(x, y)| Point::new(x * 5.2, (100. - y) * 3.3)),
    };
    w.curves = [up, up.reflected()];
    let g = Generator::new(&w);
    assert_eq!(&g.settings[20..], &[0, 24, 0, 24, 0, 3]);
    assert_eq!(
        g.settings[8..12],
        (2.7219512195121953_f64 as f32).to_le_bytes()
    );
    assert_eq!(
        g.settings[16..20],
        (6.058536585365854_f64 as f32).to_le_bytes()
    );
    assert_eq!(g.chunks[0][19..23], 0.00477372f32.to_le_bytes());
    assert_eq!(g.chunks[3][19..23], 0.001169f32.to_le_bytes());
    let data = metadata(&w);
    assert_eq!(data[..9], [1, 40, 6, 1, 1, 41, 35, 41, 35]);
    assert_eq!(data[9..21], [0, 0, 8, 58, 31, 77, 55, 5, 100, 0, 255, 255]);
    let mut after = Wheel::default();
    decode_metadata(&data, &mut after).unwrap();
    assert_eq!(after, w);
}

#[derive(Clone, Copy, Debug)]
enum BrowserFailure {
    NotSent,
    Status(u8),
    Lost { committed: bool, delayed: bool },
}

type WriteLog = Rc<RefCell<Vec<(u8, u8)>>>;

struct Mouse {
    records: BTreeMap<(u8, u8, Vec<u8>), Vec<u8>>,
    next: [u8; 90],
    writes: bool,
    receiver: Option<(u16, bool)>,
    log: WriteLog,
    slot_reads: Rc<Cell<usize>>,
    header_reads: Rc<Cell<usize>>,
    switch_after: Option<(u8, u8)>,
    header_id: u8,
    replace_after: Option<(u8, u8)>,
    browser_failure: Option<BrowserFailure>,
    queued_browser: Option<Vec<u8>>,
}
fn mouse(plate: u8, writes: bool) -> Link {
    mock(plate, writes, |_| {})
}
fn mock(plate: u8, writes: bool, mut edit: impl FnMut(&mut Mouse)) -> Link {
    let w = Wheel::default();
    let g = Generator::new(&w);
    let mut m = Mouse {
        records: BTreeMap::from([
            ((5, 4, vec![]), vec![1]),
            ((CLASS, 3, vec![]), g.settings.to_vec()),
            ((CLASS, 7, vec![]), stages(&w).to_vec()),
            ((CLASS, 8, vec![]), vec![0]),
            ((CLASS, 9, vec![]), metadata(&w).to_vec()),
            ((CLASS, 6, vec![]), vec![0, 80, 0, 80, 0, 8]),
            ((2, 0x16, vec![]), vec![1, 0]),
            ((0, 0x39, vec![]), vec![plate]),
        ]),
        next: [0; 90],
        writes,
        receiver: None,
        log: Rc::default(),
        slot_reads: Rc::default(),
        header_reads: Rc::default(),
        switch_after: None,
        header_id: 1,
        replace_after: None,
        browser_failure: None,
        queued_browser: None,
    };
    for chunk in g.chunks {
        m.records.insert((CLASS, 4, chunk[..7].to_vec()), chunk);
    }
    edit(&mut m);
    Link {
        pid: 0xa8,
        io: Box::new(m),
    }
}
impl Transport for Mouse {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.receiver
    }
    fn send_observed(&mut self, d: &[u8; 90], written: &Cell<bool>) -> Result<()> {
        if d[6..8] == [CLASS, 8] && matches!(self.browser_failure, Some(BrowserFailure::NotSent)) {
            self.browser_failure = None;
            // A different controller enabled the mode while our receiver refused the request.
            self.records.insert((CLASS, 8, vec![]), vec![1]);
            bail!("Receiver refused browser mode before sending")
        }
        written.set(d[7] < 128);
        self.send(d)
    }
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        assert_eq!(d[1], 0x1f);
        let class = d[6];
        let op = d[7] & 0x7f;
        if (class, d[7]) == (5, 0x84) {
            self.slot_reads.set(self.slot_reads.get() + 1);
        }
        if (class, d[7]) == (5, 0x88) {
            self.header_reads.set(self.header_reads.get() + 1);
            let mut page = d[8..8 + d[5] as usize].to_vec();
            assert_eq!(page[..2], [2, 0]);
            let offset = page[2] as usize;
            assert!(matches!(offset, 0 | 64));
            assert_eq!(page.len(), 69);
            page[3..5].copy_from_slice(&250u16.to_be_bytes());
            if offset == 0 {
                page[5] = self.header_id;
                page[21..25].copy_from_slice(b"Work");
            }
            self.records.insert((5, 8, vec![]), page);
        }
        let expected = match (class, op) {
            (0, 0x39) | (5, 4) | (CLASS, 8) => 1,
            (5, 8) => d[5],
            (CLASS, 7) => 9,
            (CLASS, 6) => 6,
            (CLASS, 3 | 4 | 9) => 80,
            (CLASS, 0) | (2, 0x16) => 2,
            _ => panic!("Unexpected operation"),
        };
        assert_eq!(d[5], expected);
        let payload = &d[8..8 + d[5] as usize];
        let table = if (class, op) == (CLASS, 4) {
            payload[..7].to_vec()
        } else {
            vec![]
        };
        let id = (class, op, table);
        let mut status = 2;
        if d[7] < 128 {
            assert!(self.writes, "Stale edit attempted to write");
            assert!(matches!(
                (class, op),
                (CLASS, 0 | 3 | 4 | 7..=9) | (2, 0x16)
            ));
            if (class, op) == (CLASS, 0) {
                assert_eq!(payload, [1, 2]);
                self.records.get_mut(&(CLASS, 7, vec![])).unwrap()[1] = payload[1];
            }
            self.log.borrow_mut().push((class, op));
            if (class, op) == (CLASS, 8)
                && let Some(failure) = self.browser_failure.take()
            {
                match failure {
                    BrowserFailure::NotSent => panic!("receiver refusal bypassed"),
                    BrowserFailure::Status(code) => {
                        // A timeout after enabling the mode, or a competing writer on rejection.
                        status = code;
                        self.records.insert(id.clone(), vec![1]);
                    }
                    BrowserFailure::Lost { committed, delayed } => {
                        if delayed {
                            self.queued_browser = Some(payload.to_vec());
                        } else if committed {
                            self.records.insert(id, payload.to_vec());
                        }
                        bail!("Lost browser mode acknowledgement");
                    }
                }
            } else {
                self.records.insert(id.clone(), payload.to_vec());
            }
        }
        if self.switch_after == Some((class, d[7])) {
            self.records.insert((5, 4, vec![]), vec![2]);
        }
        if self.replace_after == Some((class, d[7])) {
            self.header_id += 1;
        }
        let reply = &self.records[&id];
        self.next = [0; 90];
        self.next[0] = status;
        self.next[1] = d[1];
        self.next[5] = reply.len() as u8;
        self.next[6] = class;
        self.next[7] = d[7];
        self.next[8..8 + reply.len()].copy_from_slice(reply);
        if (class, d[7]) == (CLASS, 0x88)
            && let Some(pending) = self.queued_browser.take()
        {
            self.records.insert(id, pending);
        }
        self.next[88] = self.next[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.next)
    }
}
#[test]
fn v2_wheel_rejects_stale_edit_and_verifies_custom_tables() {
    let mut link = mouse(4, false);
    let mut before = read(&mut link).unwrap();
    let mut wanted = before.wheel.clone();
    wanted.enabled[5] = true;
    wanted.active = 5;
    wanted.curves[0].steps = 39;
    wanted.linked = false;
    before.wheel.active = 1;
    let mut change = Change {
        before,
        wanted,
        accel: true,
        browser: false,
        high_resolution: false,
    };
    assert!(apply(&mut link, &change).is_err());
    change.before.wheel.active = 0;
    for (pid, receiver) in [(0xa7, None), (0xa8, None), (0xa8, Some((0xa4, false)))] {
        let slots = Rc::<Cell<usize>>::default();
        let log = Rc::<RefCell<Vec<_>>>::default();
        let mut l = mock(4, true, |m| {
            m.slot_reads = slots.clone();
            m.log = log.clone();
            m.receiver = receiver;
        });
        l.pid = pid;
        let result = apply(&mut l, &change).unwrap();
        assert_eq!(result.wheel, change.wanted);
        assert_eq!(result.accel, Some(true));
        // Two bounded snapshots, one generator check and one GET per SET.
        assert_eq!(slots.get(), 5 + log.borrow().len());
        assert_eq!(log.borrow().len(), 17);
    }
}
#[test]
fn a_wheel_snapshot_requires_one_stable_slot() {
    for pid in [0xa7, 0xa8] {
        let mut malformed = mock(4, false, |m| {
            m.records.insert((5, 4, vec![]), vec![1, 2]);
        });
        malformed.pid = pid;
        assert!(read(&mut malformed).is_err());
        let mut changed = mock(4, false, |m| m.switch_after = Some((CLASS, 0x87)));
        changed.pid = pid;
        assert!(read(&mut changed).is_err());
    }
}

#[test]
fn a_profile_switch_stops_the_next_motor_or_acceleration_write() -> Result<()> {
    for (pid, receiver) in [(0xa7, None), (0xa8, None), (0xa8, Some((0xa4, false)))] {
        for stop in [(CLASS, 9), (CLASS, 3), (CLASS, 4), (CLASS, 7)] {
            let log = Rc::<RefCell<Vec<_>>>::default();
            let mut link = mock(4, true, |m| {
                m.log = log.clone();
                m.switch_after = Some(stop);
                m.receiver = receiver;
            });
            link.pid = pid;
            let before = read(&mut link)?;
            let mut wanted = before.wheel.clone();
            wanted.enabled[5] = true;
            wanted.active = 5;
            wanted.curves[0].steps = 39;
            wanted.linked = false;
            let edit = Change {
                before,
                wanted,
                accel: true,
                browser: false,
                high_resolution: false,
            };
            assert!(apply(&mut link, &edit).is_err());
            let log = log.borrow();
            assert_eq!(log.last(), Some(&stop), "{pid:04X} {receiver:?} {log:?}");
            assert_eq!(log.iter().filter(|&&op| op == stop).count(), 1);
        }
    }
    Ok(())
}

#[test]
fn a_named_wheel_edit_keeps_the_original_bank_through_every_fragment() -> Result<()> {
    for (pid, receiver) in [(0xa7, None), (0xa8, None), (0xa8, Some((0xa4, false)))] {
        let log = Rc::<RefCell<Vec<_>>>::default();
        let slots = Rc::<Cell<usize>>::default();
        let headers = Rc::<Cell<usize>>::default();
        let named = |header_id, replace_after| {
            let mut link = mock(4, true, |m| {
                m.records.insert((5, 4, vec![]), vec![2]);
                m.header_id = header_id;
                m.replace_after = replace_after;
                m.receiver = receiver;
                m.log = Rc::clone(&log);
                m.slot_reads = Rc::clone(&slots);
                m.header_reads = Rc::clone(&headers);
            });
            link.pid = pid;
            link
        };
        let mut original = named(1, None);
        let before = read(&mut original)?;
        let mut wanted = before.wheel.clone();
        wanted.enabled[5] = true;
        wanted.active = 5;
        wanted.curves[0].steps = 39;
        wanted.linked = false;
        let edit = Change {
            before,
            wanted,
            accel: true,
            browser: false,
            high_resolution: false,
        };
        let mut swapped = named(2, None);
        assert!(apply(&mut swapped, &edit).is_err());
        assert!(log.borrow().is_empty());
        let mut reading = named(1, Some((CLASS, 0x87)));
        assert!(read(&mut reading).is_err());
        let mut writing = named(1, Some((CLASS, 9)));
        assert!(apply(&mut writing, &edit).is_err());
        assert_eq!(*log.borrow(), [(CLASS, 9)]);
        log.borrow_mut().clear();
        slots.set(0);
        headers.set(0);
        assert_eq!(apply(&mut original, &edit)?.wheel, edit.wanted);
        assert_eq!(log.borrow().len(), 17);
        assert_eq!(slots.get(), 2 * (5 + log.borrow().len()));
        assert_eq!(headers.get(), 2 * (5 + log.borrow().len()));
    }
    Ok(())
}

#[test]
fn a_blank_profile_id_and_missing_custom_metadata_allow_a_verified_stage_change() -> Result<()> {
    for pid in [0xa7, 0xa8] {
        let log = Rc::<RefCell<Vec<_>>>::default();
        let mut link = mock(4, true, |m| {
            m.records.insert((5, 4, vec![]), vec![2]);
            m.header_id = 0;
            m.records.get_mut(&(CLASS, 9, vec![])).unwrap().truncate(15);
            m.log = log.clone();
        });
        link.pid = pid;
        let before = read(&mut link)?;
        assert!(!before.custom);
        assert_eq!(before.slot.identity, Some([0; 16]));
        let mut wanted = before.wheel.clone();
        wanted.active = 1;
        let edit = Change {
            before,
            wanted,
            accel: false,
            browser: false,
            high_resolution: false,
        };
        assert_eq!(apply(&mut link, &edit)?.wheel.active, 1);
        assert_eq!(*log.borrow(), [(CLASS, 0)]);
    }
    Ok(())
}

fn browser_monitor(leaving: bool, failure: BrowserFailure, log: WriteLog) -> Browser {
    let link = mock(4, true, |m| {
        m.log = log.clone();
        m.browser_failure = Some(failure);
        m.records
            .insert((CLASS, 8, vec![]), vec![u8::from(leaving)]);
    });
    Browser {
        link,
        apps: vec![],
        initial: false,
        last: leaving,
        pending: None,
        #[cfg(target_os = "windows")]
        lines: None,
    }
}

#[test]
fn a_refused_browser_change_neither_claims_an_external_write_nor_retries_a_restore() {
    for failure in [
        BrowserFailure::Status(3),
        BrowserFailure::Status(5),
        BrowserFailure::NotSent,
    ] {
        for leaving in [false, true] {
            let log = WriteLog::default();
            let monitor = browser_monitor(leaving, failure, log.clone());
            let Err(error) = monitor.update(Some(!leaving)) else {
                panic!("Monitor survived a failed update");
            };
            let message = format!("{error:#}");
            assert_eq!(
                message.contains("Browser mode readback differs"),
                leaving,
                "{message}"
            );
            if let BrowserFailure::Status(code) = failure {
                assert_eq!(
                    error.downcast_ref::<DeviceStatus>().unwrap().code_for(0xa8),
                    Some(code)
                );
            } else {
                assert!(message.contains("Receiver refused"), "{message}");
            }
            let expected = usize::from(!matches!(failure, BrowserFailure::NotSent));
            assert_eq!(*log.borrow(), vec![(CLASS, 8); expected], "{failure:?}");
        }
    }
}

#[test]
fn a_failed_monitor_reports_both_the_foreground_and_recovery_errors() {
    let log = WriteLog::default();
    let monitor = browser_monitor(true, BrowserFailure::Status(5), log.clone());
    let Err(error) = monitor.update(None) else {
        panic!("Monitor survived a failed foreground check");
    };
    let message = format!("{error:#}");
    assert!(
        message.contains("Cannot detect foreground application"),
        "{message}"
    );
    assert!(
        message.contains("Could not restore settings. 15/08 unsupported"),
        "{message}"
    );
    assert_eq!(*log.borrow(), [(CLASS, 8)]);
}

#[test]
fn stopping_after_a_lost_browser_ack_recovers_once() {
    let log = WriteLog::default();
    let mut monitor = browser_monitor(false, BrowserFailure::Status(4), log.clone());
    assert!(monitor.set(true).is_err());
    monitor.stop().unwrap();
    assert_eq!(*log.borrow(), [(CLASS, 8), (CLASS, 8)]);
    for leaving in [false, true] {
        for (committed, delayed) in [(false, false), (true, false), (true, true)] {
            let log = WriteLog::default();
            let failure = BrowserFailure::Lost { committed, delayed };
            let mut monitor = browser_monitor(leaving, failure, log.clone());
            assert!(monitor.set(!leaving).is_err());
            assert_eq!(monitor.stop().is_ok(), !leaving || committed);
            assert_eq!(log.borrow().len(), 1 + usize::from(!leaving && committed));
        }
    }
}

#[test]
fn direct_browser_stop_checks_a_lost_restore_reply_without_resending() {
    for (committed, delayed) in [(false, false), (true, false), (true, true)] {
        let log = WriteLog::default();
        let failure = BrowserFailure::Lost { committed, delayed };
        let monitor = browser_monitor(true, failure, log.clone());
        assert_eq!(monitor.stop().is_ok(), committed);
        assert_eq!(*log.borrow(), [(CLASS, 8)]);
    }
}

#[test]
fn side_pad_status_codes_are_not_thumbnail_indices() {
    for (raw, expected) in [(0, 0), (1, 2), (4, 6), (3, 12)] {
        let mut l = mouse(raw, false);
        assert_eq!(plate(&mut l).unwrap(), expected);
        l.pid = DOCK;
        assert_eq!(plate(&mut l).unwrap(), expected);
    }
    assert!(plate(&mut mouse(2, false)).is_err());
    let mut trinity = mouse(2, false);
    trinity.pid = 0x67;
    assert_eq!(plate(&mut trinity).unwrap(), 7);
}
#[test]
fn refuses_truncated_metadata_and_unrecognized_motor_program() {
    for register in [9, 3] {
        let mut link = mock(1, false, |m| {
            m.records
                .get_mut(&(CLASS, register, vec![]))
                .unwrap()
                .truncate(15)
        });
        let before = read(&mut link).unwrap();
        let mut wanted = before.wheel.clone();
        wanted.enabled[5] = true;
        wanted.curves[0].steps = 42;
        let edit = Change {
            before,
            wanted,
            accel: true,
            browser: false,
            high_resolution: false,
        };
        assert!(apply(&mut link, &edit).is_err());
    }
}

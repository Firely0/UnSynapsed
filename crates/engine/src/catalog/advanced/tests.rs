use super::*;
use crate::link::Transport;
use std::{cell::RefCell, rc::Rc};

#[test]
fn sample_tables_match_reference_speed_bins() {
    let cases = [
        (
            Points::preset(0),
            "a1b615b32289337ec84ffb17147c67493dfdb734bbeb6a2a2558a83f09dbe834",
        ),
        (
            Points::preset(1),
            "ee29996ebcd85fbf8dd1a8061e1388f067c0c043e551a2b1e9edb11ea2c0912e",
        ),
        (
            Points::preset(2),
            "28305e810587c69e12ca312d18b3c67090f4641f9b1aca8cd0027e717648dce0",
        ),
        (
            Points::new([[0., 1.], [15., 0.9], [27., 2.1], [36., 1.6], [240., 0.2]]).unwrap(),
            "205df896b3e14765b36d1547ca073a89d37699d1df995c3f69807aa7c871a980",
        ),
    ];
    for (points, expected) in cases {
        let bytes = points.samples().unwrap();
        assert_eq!(
            fingerprint(&bytes).map(|n| format!("{n:02x}")).concat(),
            expected
        );
    }
}

struct Mouse {
    firmware: [u8; 4],
    firmware_len: u8,
    slot: u8,
    mode: u8,
    ignore_mode: bool,
    reject: Option<(u8, u8)>,
    enabled: u8,
    angle: i8,
    rotate: u8,
    table: Table,
    requests: Vec<(u8, u8)>,
    writes: Vec<[u8; 90]>,
    interrupt: Option<u8>,
    after_page: Option<fn(&mut Mouse)>,
    switch_after_read: Option<u8>,
    bad_echo: bool,
}
struct Bus(Rc<RefCell<Mouse>>, [u8; 90]);
impl Transport for Bus {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        assert_eq!(b[1], MOUSE);
        self.1 = *b;
        let mut m = self.0.borrow_mut();
        m.requests.push((b[6], b[7]));
        if b[7] < 128 {
            m.writes.push(*b);
        }
        if b[6] == 11 {
            assert_eq!(b[8], 1);
        }
        match (b[6], b[7]) {
            (0, 0x87) => {
                self.1[5] = m.firmware_len;
                self.1[8..12].copy_from_slice(&m.firmware);
            }
            (5, 0x84) => self.1[8] = m.slot,
            (11, 0x90) => self.1[9] = m.enabled,
            (11, 0x91) => self.1[9] = m.mode,
            (11, 0x94) => {
                self.1[9] = m.rotate;
                self.1[10] = m.angle as u8;
            }
            (11, 16) => m.enabled = b[9],
            (11, 17) if m.ignore_mode => (),
            (11, 17) => m.mode = b[9],
            (11, 20) => {
                m.rotate = b[9];
                m.angle = b[10] as i8;
            }
            (11, 19 | 0x93) => {
                assert_eq!(b[5], 37);
                let offset = b[11] as usize;
                assert_eq!(b[8..13], packet(offset)[..5]);
                let n = 4 * b[12] as usize;
                if b[7] == 19 {
                    m.table[4 * offset..4 * offset + n].copy_from_slice(&b[13..13 + n]);
                    if let Some(change) = m.after_page.take() {
                        change(&mut m);
                    }
                    if m.interrupt == Some(b[11]) {
                        m.interrupt = None;
                        bail!("Missing acknowledgement");
                    }
                } else {
                    self.1[13..13 + n].copy_from_slice(&m.table[4 * offset..4 * offset + n]);
                    if m.bad_echo {
                        self.1[11] += 1;
                    }
                }
            }
            other => panic!("Unexpected request {other:?}"),
        }
        if b[6] == 11 && m.switch_after_read == Some(b[7]) && (b[7] != 0x93 || b[11] == 248) {
            m.slot = 2;
            m.switch_after_read = None;
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut mouse = self.0.borrow_mut();
        // Simulate a second editor that applied the same selection or page
        // as our rejected command. The resulting bytes alone prove nothing.
        self.1[0] = if let Some((op, status)) = mouse.reject
            && self.1[7] == op
        {
            mouse.reject = None;
            status
        } else {
            2
        };
        self.1[88] = self.1[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(self.1)
    }
}
fn setup() -> (Link, Rc<RefCell<Mouse>>) {
    let m = Rc::new(RefCell::new(Mouse {
        firmware: [1, 10, 1, 0],
        firmware_len: 4,
        slot: 1,
        mode: 0,
        ignore_mode: false,
        reject: None,
        enabled: 0,
        angle: -2,
        rotate: 1,
        table: Points::preset(1).samples().unwrap(),
        requests: Vec::new(),
        writes: Vec::new(),
        interrupt: None,
        after_page: None,
        switch_after_read: None,
        bad_echo: false,
    }));
    (
        Link {
            pid: 0xc4,
            io: Box::new(Bus(m.clone(), [0; 90])),
        },
        m,
    )
}
fn custom() -> Value {
    Value::Dynamic(Dynamic {
        enabled: true,
        mode: 3,
        custom: Curve::Points(Points::preset(2)),
    })
}

#[test]
fn a_stale_selection_stops_before_reading_the_custom_table() -> Result<()> {
    for pid in [0xc4, 0xe2] {
        for (enabled, mode) in [(1, 0), (0, 3)] {
            let (mut link, mouse) = setup();
            link.pid = pid;
            let before = Control::Dynamic.read(&mut link)?;
            let mut state = mouse.borrow_mut();
            state.enabled = enabled;
            state.mode = mode;
            state.requests.clear();
            drop(state);
            let err = Control::Dynamic
                .change(&mut link, before, custom())
                .unwrap_err();
            assert!(err.to_string().contains("Sensitivity changed"));
            let state = mouse.borrow();
            assert!(state.writes.is_empty());
            assert_eq!(state.requests.len(), 3, "{:?}", state.requests);
        }
    }
    Ok(())
}

#[test]
fn every_curve_page_rechecks_the_data_and_selection() -> Result<()> {
    for pid in crate::catalog::PRODUCTS
        .keys()
        .copied()
        .filter(|&pid| supported(pid))
    {
        let (mut link, mouse) = setup();
        link.pid = pid;
        let before = Control::Dynamic.read(&mut link)?;
        mouse.borrow_mut().requests.clear();
        Control::Dynamic.change(&mut link, before, custom())?;
        let state = mouse.borrow();
        let mut guard = vec![(11, 0x93), (11, 0x90), (11, 0x91)];
        if onboard::spec(pid).is_some_and(|s| s.slots > 1) {
            guard.push((5, 0x84));
        }
        guard.push((11, 19));
        assert_eq!(
            state
                .requests
                .windows(guard.len())
                .filter(|w| *w == guard)
                .count(),
            32
        );
        assert_eq!(state.table, Points::preset(2).samples()?);
        assert_eq!(state.writes.len(), 34, "PID {pid:04X}");
    }
    Ok(())
}

#[test]
fn an_active_curve_uses_the_same_samples_for_comparison_and_transfer() -> Result<()> {
    let (mut link, mouse) = setup();
    mouse.borrow_mut().mode = 3;
    mouse.borrow_mut().enabled = 1;
    let c = Control::Dynamic;
    let before = c.read(&mut link)?;
    let same = Value::Dynamic(Dynamic {
        enabled: true,
        mode: 3,
        custom: Curve::Points(Points::preset(1)),
    });
    assert_eq!(
        c.change(&mut link, before, same).unwrap_err().to_string(),
        "No change"
    );
    assert!(mouse.borrow().writes.is_empty());
    c.change(&mut link, before, custom())?;
    assert_eq!(mouse.borrow().table, Points::preset(2).samples()?);
    let live = c.read(&mut link)?;
    mouse.borrow_mut().enabled = 0;
    mouse.borrow_mut().writes.clear();
    let off = c.read(&mut link)?;
    c.change(&mut link, off, live)?;
    let state = mouse.borrow();
    assert_eq!(state.writes.len(), 1);
    assert_eq!(state.writes[0][6..10], [11, 16, 1, 1]);
    Ok(())
}

#[test]
fn custom_write_and_saved_handles_agree() {
    let (mut l, m) = setup();
    let c = Control::Dynamic;
    let before = c.read(&mut l).unwrap();
    c.change(&mut l, before, custom()).unwrap();
    let Value::Dynamic(live) = c.read(&mut l).unwrap() else {
        panic!()
    };
    let Value::Dynamic(local) = custom() else {
        panic!()
    };
    assert!(live.matches(local));
    assert_eq!(m.borrow().writes.len(), 34);
    let b = *m.borrow().writes.last().unwrap();
    assert_eq!(b[8..13], [1, 3, 250, 248, 2]);
    assert!(b[21..45].iter().all(|b| *b == 0));
    assert!(c.change(&mut l, before, custom()).is_err());
    assert_eq!(m.borrow().writes.len(), 34);
}
#[test]
fn protect_curve_against_bad_echo_and_midway_failure() {
    let (mut l, m) = setup();
    let c = Control::Dynamic;
    let before = c.read(&mut l).unwrap();
    let bytes = m.borrow().table;
    m.borrow_mut().bad_echo = true;
    assert!(c.change(&mut l, before, custom()).is_err());
    assert!(m.borrow().writes.is_empty());
    m.borrow_mut().bad_echo = false;
    m.borrow_mut().interrupt = Some(112);
    let err = c.change(&mut l, before, custom()).unwrap_err();
    assert!(err.to_string().contains("restored"), "{err:#}");
    assert_eq!(c.read(&mut l).unwrap(), before);
    assert_eq!(m.borrow().table, bytes);
}
#[test]
fn an_ignored_mode_change_never_overwrites_the_stored_custom_curve() {
    let (mut link, mouse) = setup();
    let c = Control::Dynamic;
    let before = c.read(&mut link).unwrap();
    let original = mouse.borrow().table;
    mouse.borrow_mut().ignore_mode = true;
    assert!(c.change(&mut link, before, custom()).is_err());
    let state = mouse.borrow();
    assert!(state.writes.iter().all(|b| b[7] != 19));
    assert_eq!(state.table, original);
    assert_eq!((state.enabled, state.mode), (0, 0));
}

#[test]
fn a_profile_change_stops_the_curve_upload_before_the_next_page() {
    for pid in [0xe2, 0xe3] {
        let (mut link, mouse) = setup();
        link.pid = pid;
        let c = Control::Dynamic;
        let before = c.read(&mut link).unwrap();
        mouse.borrow_mut().after_page = Some(|m| m.slot = 2);
        assert!(c.change(&mut link, before, custom()).is_err());
        let state = mouse.borrow();
        assert_eq!(state.writes.len(), 3);
        assert_eq!(state.writes[2][7], 19);
        assert_eq!(state.writes[2][11], 0);
    }
}

#[test]
fn a_late_slot_change_invalidates_the_curve_even_if_the_bytes_match() -> Result<()> {
    fn switch_on_readback(m: &mut Mouse) {
        if m.writes.last().unwrap()[11] == 248 && m.interrupt.is_none() {
            m.switch_after_read = Some(0x93);
        } else {
            m.after_page = Some(switch_on_readback);
        }
    }
    for recovery in [false, true] {
        let (mut link, mouse) = setup();
        link.pid = 0xe2;
        let c = Control::Dynamic;
        mouse.borrow_mut().enabled = 1;
        mouse.borrow_mut().mode = 3;
        // The built-in presets share the last page. Make this one differ
        // on every page so recovery also has to write the final pair.
        mouse.borrow_mut().table = 2_f32.to_le_bytes().repeat(250).try_into().unwrap();
        let before = c.read(&mut link)?;
        if recovery {
            mouse.borrow_mut().interrupt = Some(248);
        }
        mouse.borrow_mut().after_page = Some(switch_on_readback);
        let err = c.change(&mut link, before, custom()).unwrap_err();
        let detail = format!("{err:#}");
        assert!(detail.contains("Select onboard slot 1"), "{detail}");
        assert!(
            !detail.contains("Previous sensitivity restored"),
            "{detail}"
        );
        let m = mouse.borrow();
        assert_eq!(m.slot, 2);
        assert_eq!(m.writes.len(), if recovery { 65 } else { 33 });
    }
    Ok(())
}

#[test]
fn a_slot_switch_during_rotation_preflight_blocks_the_write() -> Result<()> {
    let (mut link, mouse) = setup();
    link.pid = 0xe3;
    let before = Control::Rotation.read(&mut link)?;
    mouse.borrow_mut().switch_after_read = Some(0x94);
    let err = Control::Rotation
        .change(&mut link, before, Value::Rotation(true, 10))
        .unwrap_err();
    assert!(err.to_string().contains("Select onboard slot 1"), "{err:#}");
    assert!(mouse.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn a_recovery_error_cannot_supply_the_original_status() -> Result<()> {
    let (mut link, mouse) = setup();
    let before = Control::Dynamic.read(&mut link)?;
    mouse.borrow_mut().interrupt = Some(0);
    mouse.borrow_mut().after_page = Some(|m| m.reject = Some((0x91, 5)));
    let err = Control::Dynamic
        .change(&mut link, before, custom())
        .unwrap_err();
    assert!(!err.is::<crate::link::DeviceStatus>());
    let detail = format!("{err:#}");
    assert!(detail.contains("Missing acknowledgement"), "{detail}");
    assert!(detail.contains("0B/91 unsupported"), "{detail}");
    assert_eq!(mouse.borrow().writes.len(), 3);
    Ok(())
}

#[test]
fn rejected_sensitivity_changes_do_not_own_matching_external_edits() {
    for (op, count) in [(16, 1), (17, 2), (19, 3)] {
        for status in [3, 4, 5] {
            let (mut link, mouse) = setup();
            let c = Control::Dynamic;
            let before = c.read(&mut link).unwrap();
            let original = mouse.borrow().table;
            mouse.borrow_mut().reject = Some((op, status));
            let err = c.change(&mut link, before, custom()).unwrap_err();
            assert_eq!(
                err.downcast_ref::<crate::link::DeviceStatus>()
                    .and_then(|s| s.code_for(link.pid)),
                Some(status),
                "op {op}, {err:#}"
            );
            let m = mouse.borrow();
            assert!(m.reject.is_none());
            if status == 4 {
                // USB timeout after a write. The mouse may have accepted it.
                assert_eq!((m.enabled, m.mode, m.table), (0, 0, original));
            } else {
                assert_eq!(m.writes.len(), count, "op {op}, status {status}");
                assert_eq!(m.enabled, 1);
                assert_eq!(m.mode, if op == 16 { 0 } else { 3 });
                if op == 19 {
                    assert_ne!(m.table[..32], original[..32]);
                }
            }
        }
    }
}

#[test]
fn an_external_curve_page_is_preserved_during_upload_and_recovery() {
    fn change_second_page(mouse: &mut Mouse) {
        let external = Points::preset(0).samples().unwrap();
        assert_ne!(mouse.table[32..64], external[32..64]);
        mouse.table[32..64].copy_from_slice(&external[32..64]);
    }

    for recovering in [false, true] {
        let (mut link, mouse) = setup();
        let c = Control::Dynamic;
        let before = c.read(&mut link).unwrap();
        if recovering {
            mouse.borrow_mut().interrupt = Some(0);
            mouse.borrow_mut().after_page = Some(|m| m.after_page = Some(change_second_page));
        } else {
            mouse.borrow_mut().after_page = Some(change_second_page);
        }
        assert!(c.change(&mut link, before, custom()).is_err());
        let m = mouse.borrow();
        let external = Points::preset(0).samples().unwrap();
        assert_eq!(m.table[32..64], external[32..64]);
        assert!(m.writes.iter().all(|w| w[7] != 19 || w[11] == 0));
    }
}

#[test]
fn recovery_does_not_write_a_refused_page_or_the_unsent_tail() -> Result<()> {
    for refused in [false, true] {
        let (mut link, mouse) = setup();
        let before = Control::Dynamic.read(&mut link)?;
        let original = mouse.borrow().table;
        if refused {
            mouse.borrow_mut().after_page = Some(|m| {
                m.after_page = Some(|m| {
                    // The second page was refused and still holds its old bytes.
                    let original = Points::preset(1).samples().unwrap();
                    m.table[32..64].copy_from_slice(&original[32..64]);
                    m.reject = Some((19, 5));
                });
            });
        } else {
            mouse.borrow_mut().interrupt = Some(0);
        }
        let err = Control::Dynamic
            .change(&mut link, before, custom())
            .unwrap_err();
        assert!(err.to_string().contains("restored"), "{err:#}");
        let m = mouse.borrow();
        let pages: Vec<_> = m
            .writes
            .iter()
            .filter(|w| w[7] == 19)
            .map(|w| w[11])
            .collect();
        if refused {
            assert_eq!(pages, [0, 8, 0]);
            assert_eq!(
                err.downcast_ref::<crate::link::DeviceStatus>()
                    .and_then(|s| s.code_for(link.pid)),
                Some(5)
            );
        } else {
            assert_eq!(pages, [0, 0]);
        }
        assert_eq!(m.table, original);
        assert_eq!((m.enabled, m.mode), (0, 0));
    }
    Ok(())
}

#[test]
fn recovery_still_checks_the_active_profile_on_untouched_pages() -> Result<()> {
    let (mut link, mouse) = setup();
    link.pid = 0xe2;
    mouse.borrow_mut().mode = 3;
    mouse.borrow_mut().enabled = 1;
    let before = Control::Dynamic.read(&mut link)?;
    mouse.borrow_mut().interrupt = Some(0);
    mouse.borrow_mut().after_page = Some(|m| m.after_page = Some(|m| m.slot = 2));
    let err = Control::Dynamic
        .change(&mut link, before, custom())
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("Select onboard slot 1"),
        "{err:#}"
    );
    assert_eq!(mouse.borrow().writes.len(), 3);
    Ok(())
}

#[test]
fn an_edit_to_an_unchanged_page_stops_recovery_before_the_next_write() -> Result<()> {
    fn after_page(m: &mut Mouse) {
        if m.writes.iter().filter(|w| w[7] == 19).count() == 4 {
            // Page 0 has just been restored. Page 1 needed no write.
            m.table[32] ^= 1;
        } else {
            m.after_page = Some(after_page);
        }
    }
    let (mut link, mouse) = setup();
    let desired = Points::preset(2).samples()?;
    mouse.borrow_mut().table[32..64].copy_from_slice(&desired[32..64]);
    let before = Control::Dynamic.read(&mut link)?;
    mouse.borrow_mut().interrupt = Some(16);
    mouse.borrow_mut().after_page = Some(after_page);
    let err = Control::Dynamic
        .change(&mut link, before, custom())
        .unwrap_err();
    assert!(format!("{err:#}").contains("Another curve is now present"));
    let m = mouse.borrow();
    assert_eq!(m.table[32], desired[32] ^ 1);
    assert_eq!(m.table[64..96], desired[64..96]);
    assert_eq!(m.writes.len(), 6);
    Ok(())
}

#[test]
fn an_ignored_recovery_page_cannot_confirm_the_original_curve() -> Result<()> {
    let (mut link, mouse) = setup();
    let before = Control::Dynamic.read(&mut link)?;
    mouse.borrow_mut().interrupt = Some(0);
    mouse.borrow_mut().after_page = Some(|m| {
        m.after_page = Some(|m| {
            // Acknowledgement alone cannot show that a partial table took effect.
            let applied = Points::preset(2).samples().unwrap();
            m.table[..32].copy_from_slice(&applied[..32]);
        });
    });
    let err = Control::Dynamic
        .change(&mut link, before, custom())
        .unwrap_err();
    assert!(format!("{err:#}").contains("Curve recovery failed"));
    let m = mouse.borrow();
    assert_eq!(m.writes.len(), 4);
    assert_eq!((m.enabled, m.mode), (1, 3));
    Ok(())
}

#[test]
fn recovery_does_not_claim_a_matching_page_that_was_never_sent() {
    let (mut link, mouse) = setup();
    let c = Control::Dynamic;
    let before = c.read(&mut link).unwrap();
    mouse.borrow_mut().interrupt = Some(0);
    mouse.borrow_mut().after_page = Some(|m| {
        let external = Points::preset(2).samples().unwrap();
        assert_ne!(m.table[32..64], external[32..64]);
        m.table[32..64].copy_from_slice(&external[32..64]);
    });
    let err = c.change(&mut link, before, custom()).unwrap_err();
    assert!(format!("{err:#}").contains("Another curve is now present"));
    assert_eq!(mouse.borrow().writes.len(), 3);
}

#[test]
fn firmware_connection_and_signed_rotation() {
    let (mut l, m) = setup();
    let c = Control::Rotation;
    let before = c.read(&mut l).unwrap();
    assert_eq!(before, Value::Rotation(true, -2));
    for len in [3, 5] {
        m.borrow_mut().firmware_len = len;
        assert!(c.change(&mut l, before, Value::Rotation(true, 4)).is_err());
    }
    m.borrow_mut().firmware_len = 4;
    m.borrow_mut().firmware = [1, 10, 0, 255];
    assert!(c.change(&mut l, before, Value::Rotation(true, 4)).is_err());
    assert!(Control::Dynamic.read(&mut l).is_ok());
    m.borrow_mut().firmware = [1, 10, 1, 0];
    assert!(
        c.change(&mut l, before, Value::Rotation(true, -45))
            .is_err()
    );
    assert!(m.borrow().writes.is_empty());
    c.change(&mut l, before, Value::Rotation(true, -44))
        .unwrap();
    assert_eq!(m.borrow().angle, -44);
    l.pid = 0xe4;
    assert!(c.read(&mut l).is_err());
}

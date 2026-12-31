use super::super::{read_controls, tests::Script};
use super::*;
use crate::catalog::{
    PRODUCTS,
    saved::{accepts, compatible, setting_key},
};
use std::sync::{Arc, atomic::AtomicBool};

const WHITE_ON: &[u8] = &[1, 0, 0, 1, 255, 255, 255];
const WHITE_PULSE: &[u8] = &[2, 1, 0, 1, 255, 255, 255];
const ON: Value = Value::Effect(1, [255; 3]);
const PULSE: Value = Value::Effect(2, [255; 3]);

impl Script {
    fn probe(&self, regions: &[u8], ids: &[u8]) {
        self.reply(regions);
        self.reply(ids);
    }

    fn active(&self, payload: &[u8]) {
        self.probe(&[0x45], &[1, 2, 8]);
        self.reply(payload);
    }

    fn write_headers(&self) -> usize {
        self.sends
            .borrow()
            .iter()
            .filter(|v| v.len() == 8 && v[4..6] == [0x10, 3])
            .count()
    }
}

fn keyboard() -> (Capabilities, Change) {
    let cap = Capabilities {
        pid: 0x025b,
        regions: 1 << 5,
        mask: BASE,
    };
    (
        cap,
        Change {
            pid: cap.pid,
            control: cap.control(0).unwrap(),
            previous: ON,
            next: PULSE,
        },
    )
}

#[test]
fn paired_keyboard_restore_rechecks_the_slot_after_reading_the_effect() -> Result<()> {
    for slot in [0, 1, 5, 6, 7] {
        let (mut cap, mut change) = keyboard();
        cap.pid = 0x02f6;
        change.pid = cap.pid;
        let io = Script::default();
        io.active(WHITE_ON);
        io.reply(&[slot]);
        if slot == 6 {
            io.reply(&[]);
            io.active(WHITE_PULSE);
        }
        assert_eq!(cap.apply(&io, change, Some(6)).is_ok(), slot == 6);
        assert!(io.replies.borrow().is_empty());
        assert_eq!(io.write_headers(), usize::from(slot == 6));
        let sent = io.sends.borrow();
        assert_eq!(&sent[3][4..], &[3, 0x82, 0, 0]);
        if slot == 6 {
            // Storage flag and region are independent of the user's active slot.
            assert_eq!(&sent[4][4..], &[0x10, 3, 1, 0]);
        }
    }
    Ok(())
}

#[test]
fn only_explicit_aliases_get_preset_controls_and_each_read_uses_its_live_mask() -> Result<()> {
    let candidates = PRODUCTS
        .values()
        .filter(|p| {
            p.controls
                .iter()
                .any(|c| matches!(c, Control::BluetoothEffect { .. }))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        candidates.iter().map(|p| p.pid).collect::<Vec<_>>(),
        [
            0x0248, 0x025b, 0x0272, 0x0291, 0x0297, 0x02b5, 0x02bb, 0x02c3, 0x02ca, 0x02ce, 0x02d3,
            0x02d6, 0x02f6, STRIPS
        ]
    );
    for p in candidates {
        let pid = p.pid;
        assert!(p.bluetooth && p.interface.is_none() && p.can_write());
        let io = Script::default();
        let zones: &[u8] = if pid == STRIPS { &[26, 27, 28] } else { &[0] };
        let regions: &[u8] = if pid == STRIPS {
            &[26, 0x5b, 0x9c]
        } else {
            &[5]
        };
        let cap = |payload: &[u8]| {
            io.probe(regions, &[1, 2, 8, 13, 22]);
            io.reply(payload);
        };
        if pid != STRIPS {
            io.reply(&[0]);
            io.reply(&[255]);
            io.reply(&[0]);
        }
        io.probe(regions, &[1, 2, 8, 13, 22]);
        for _ in zones {
            io.reply(WHITE_ON);
        }
        let (caps, _, results) = read_controls(p, &io);
        let caps = caps.unwrap();
        assert!(io.replies.borrow().is_empty());
        for (&zone, (control, old)) in zones.iter().zip(&results[results.len() - zones.len()..]) {
            assert_eq!(*control, Control::BluetoothEffect { zone, mask: BASE });
            assert_eq!(*old, Ok(ON));
            assert!(p.diagnostic_label(*control).is_some());
            assert!(
                p.diagnostic_label(Control::BluetoothEffect {
                    zone,
                    mask: BASE | 1 << 8
                })
                .is_none()
            );
            let key = setting_key(*control);
            assert!(accepts(pid, &key, PULSE));
            assert!(!accepts(p.model, &key, PULSE));
            assert!(!accepts(pid, &format!("effect-{zone}"), PULSE));
            assert!(compatible(pid, PULSE, ON, *control));
            assert!(!compatible(pid, Value::Effect(3, [0; 3]), ON, *control));
            let change = Change {
                pid,
                control: *control,
                previous: ON,
                next: PULSE,
            };
            io.sends.borrow_mut().clear();
            cap(WHITE_ON);
            io.reply(if zone == 27 { WHITE_PULSE } else { &[] });
            cap(WHITE_PULSE);
            caps.apply(&io, change, None)?;
            assert!(io.replies.borrow().is_empty());
            let sent = io.sends.borrow();
            assert_eq!(sent.len(), 8);
            assert_eq!(sent[0][1..], [0, 0, 0, 16, 128, 0, 1]);
            assert_eq!(sent[1][1..], [0, 0, 0, 16, 130, 0, 0]);
            assert_eq!(sent[2][1..], [0, 0, 0, 16, 131, 1, zone]);
            assert_eq!(sent[3][1..], [7, 0, 0, 16, 3, 1, zone]);
            assert_eq!(sent[4], WHITE_PULSE);
            assert_eq!(sent[7][1..], sent[2][1..]);
        }
    }
    Ok(())
}

#[test]
fn only_reported_strip_channels_can_be_addressed() {
    let io = Script::default();
    io.probe(&[26, 28], &[1, 3]);
    io.reply(WHITE_ON);
    io.replies
        .borrow_mut()
        .push_back(vec![255, 4, 0, 0, 0, 0, 0, 2, 3, 0, 0, 0]);
    let (caps, _, rows) = read_controls(&PRODUCTS[&STRIPS], &io);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, caps.unwrap().control(26).unwrap());
    assert_eq!(rows[1].0, caps.unwrap().control(28).unwrap());
    assert_eq!(rows[0].1, Ok(ON));
    assert_eq!(rows[1].1, Ok(Value::Effect(3, [0; 3])));
    assert_eq!(io.sends.borrow().len(), 4);
    let cap = caps.unwrap();
    for zone in [0, 1, 5, 25, 27, 29, 255] {
        assert!(cap.control(zone).is_err());
    }
    io.probe(&[26, 27, 28], &[1, 3]);
    let change = Change {
        pid: STRIPS,
        control: cap.control(26).unwrap(),
        previous: ON,
        next: Value::Effect(3, [0; 3]),
    };
    assert!(cap.apply(&io, change, None).is_err());
    assert_eq!(io.write_headers(), 0);
}

#[test]
fn an_advertised_port_with_an_incomplete_reply_keeps_its_own_error() {
    let io = Script::default();
    io.probe(&[26, 28], &[1, 3]);
    io.reply(WHITE_ON);
    let (caps, _, rows) = read_controls(&PRODUCTS[&STRIPS], &io);
    let caps = caps.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (caps.control(26).unwrap(), Ok(ON)));
    assert_eq!(rows[1].0, caps.control(28).unwrap());
    assert!(rows[1].1.is_err());
    assert_eq!(io.write_headers(), 0);
}

#[test]
fn missing_or_malformed_capabilities_cannot_enable_a_write() {
    for (regions, ids) in [
        (vec![], vec![1]),
        (vec![0], vec![1]),
        (vec![5, 0x45], vec![1]),
        (vec![26], vec![1]),
        (vec![5], vec![]),
        (vec![5], vec![8, 13]),
        (vec![5], vec![1, 1]),
    ] {
        let io = Script::default();
        io.probe(&regions, &ids);
        assert!(Capabilities::read(&io, 0x25b).is_err());
    }
    let (cap, change) = keyboard();
    for payload in [
        &[][..],
        &[1, 0, 0],
        &[1, 0, 0, 1],
        &[1, 0, 0, 3],
        &[3, 0, 0, 0],
        &[8, 0, 0, 0],
        &[1, 0, 0, 1, 1, 2, 3, 0, 1, 0],
        &[1, 0, 3, 1, 1, 2, 3],
        WHITE_PULSE,
    ] {
        let io = Script::default();
        io.active(payload);
        assert!(cap.apply(&io, change, None).is_err());
        assert_eq!(io.write_headers(), 0);
    }
    let io = Script::default();
    for pid in [0x0278, 0x025a, 0xf1f, 0xf2c, 0x00e9] {
        assert!(Capabilities::read(&io, pid).is_err());
    }
    for altered in [
        Change {
            pid: STRIPS,
            ..change
        },
        Change {
            next: Value::Preset(presets::Preset::Fire),
            ..change
        },
        Change {
            control: Control::BluetoothEffect {
                zone: 0,
                mask: KEYS,
            },
            ..change
        },
    ] {
        assert!(cap.apply(&io, altered, None).is_err());
    }
    assert!(io.sends.borrow().is_empty());
    assert!(!supports(WHITE, BASE, Value::Effect(1, [255, 0, 0])));
    assert!(!supports(
        0x2ce,
        WAVE,
        Value::Preset(presets::Preset::Wave {
            direction: 1,
            rate: 33
        })
    ));
}

#[test]
fn a_changed_capability_lost_reply_or_lighting_handoff_stops_the_transfer() {
    let (cap, change) = keyboard();
    let io = Script::default();
    io.probe(&[5], &[1, 3]);
    assert!(cap.apply(&io, change, None).is_err());
    assert_eq!(io.write_headers(), 0);

    let io = Script::default();
    io.active(WHITE_ON);
    assert!(cap.apply(&io, change, None).is_err());
    assert_eq!(io.write_headers(), 1);
    assert_eq!(io.sends.borrow().last().unwrap(), WHITE_PULSE);

    for interrupted in [false, true] {
        let blocked = Arc::new(AtomicBool::new(!interrupted));
        let io = Script {
            handoff: Some(blocked.clone()),
            ..Default::default()
        };
        io.active(WHITE_ON);
        assert!(scenes::with_management(&blocked, || cap.apply(&io, change, None)).is_err());
        assert_eq!(io.write_headers(), usize::from(interrupted));
        assert!(!io.sends.borrow().iter().any(|p| p == WHITE_PULSE));
    }
    for ack in [
        vec![255, 0, 0, 0, 0, 0, 0, 2],
        vec![255, 0, 0, 0, 0, 0, 0, 4],
        vec![255, 1, 0, 0, 0, 0, 0, 2, 0],
    ] {
        let io = Script::default();
        io.active(WHITE_ON);
        io.replies.borrow_mut().push_back(ack);
        io.active(WHITE_ON);
        assert!(cap.apply(&io, change, None).is_err());
        assert_eq!(io.write_headers(), 1);
    }
}

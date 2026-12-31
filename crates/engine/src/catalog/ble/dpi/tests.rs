use super::super::tests::Script;
use super::*;

fn table(x: u16) -> Vec<u8> {
    let mut data = vec![3, 5];
    for (i, dpi) in [400, 800, x, 3200, 6400].into_iter().enumerate() {
        let [lo, hi] = dpi.to_le_bytes();
        data.extend([i as u8 + 1, lo, hi, lo, hi, 0, 0]);
    }
    data.pop();
    data
}

fn frame(io: &Script, data: &[u8]) {
    let mut replies = io.replies.borrow_mut();
    replies.push_back(vec![0xff, data.len() as u8, 0, 0, 0, 0, 0, 2]);
    replies.extend(data.chunks(20).map(<[u8]>::to_vec));
}

fn edit(snapshot: &Table) -> Change {
    Change {
        pid: snapshot.pid,
        control: snapshot.control,
        previous: snapshot.value,
        next: Value::Stages {
            active: 3,
            count: 5,
            dpi: [[400; 2], [800; 2], [2000; 2], [3200; 2], [6400; 2]],
        },
    }
}

#[test]
fn all_registered_mice_check_the_profile_one_table_and_preserve_the_transport_layout() -> Result<()>
{
    let mut total = 0;
    let mut multiple = 0;
    for p in PRODUCTS.values().filter(|p| {
        p.controls
            .contains(&Control::BluetoothStages { editable: true })
    }) {
        assert!(p.family == "Mouse" && p.variant == "BLE");
        assert!(!crate::catalog::can_resize_stages(p.pid));
        let io = Script::default();
        let device = Protocol {
            io: &io,
            pid: p.pid,
        };
        let multi = onboard::MODELS[&p.model].slots > 1;
        let snapshot = |v| {
            let mut data = table(v);
            if p.pid == V4_HYPERSPEED {
                data[7] = 0x90;
                data[8] = 1;
            }
            frame(&io, &data);
            if multi {
                io.reply(&[1]);
            }
            data
        };
        snapshot(1600);
        let before = Table::read(device)?;
        assert!(!before.control.read_only(), "{:04X}", p.pid);
        assert!(before.control.live_only());
        let change = edit(&before);
        snapshot(1600);
        io.reply(&[]);
        let mut expected = snapshot(2000);
        before.apply(device, change)?;
        assert!(io.replies.borrow().is_empty());
        let sent = io.sends.borrow();
        let write = if multi { 4 } else { 2 };
        assert_eq!(sent.len(), write + 4 + usize::from(multi));
        for (i, packet) in sent.iter().enumerate() {
            match i.checked_sub(write) {
                Some(0) => assert_eq!(packet[1..], [38, 0, 0, 11, 4, 1, 0]),
                Some(1) => assert_eq!(packet.len(), 20),
                Some(2) => assert_eq!(packet.len(), 18),
                _ if multi && (i == 1 || i == 3 || i == sent.len() - 1) => {
                    assert_eq!(packet[1..], [0, 0, 0, 3, 0x82, 0, 0])
                }
                _ => assert_eq!(packet[1..], [0, 0, 0, 11, 0x84, 1, 0]),
            }
        }
        if p.pid != V4_HYPERSPEED {
            for entry in expected[2..].chunks_mut(7) {
                entry[0] -= 1;
            }
        }
        expected.extend([0, 0]);
        assert_eq!(sent[write + 1..=write + 2].concat(), expected);
        multiple += usize::from(multi);
        total += 1;
    }
    assert_eq!(total, 26);
    assert_eq!(multiple, 12);
    Ok(())
}

#[test]
fn reordered_ids_and_incomplete_tables_show_the_matching_token_without_an_edit() -> Result<()> {
    let io = Script::default();
    let device = Protocol { io: &io, pid: 0xba };
    for len in [22, 23] {
        let data = [
            1, 3, 2, 128, 12, 128, 12, 0, 0, 0, 32, 3, 32, 3, 0, 0, 1, 64, 6, 64, 6, 0, 3,
        ];
        frame(&io, &data[..len]);
        let s = Table::read(device)?;
        assert_eq!(
            s.value,
            Value::Stages {
                active: 3,
                count: 3,
                dpi: [[3200; 2], [800; 2], [1600; 2], [0; 2], [0; 2]]
            }
        );
        assert!(s.control.read_only());
        assert!(s.apply(device, edit(&s)).is_err());
    }
    let mut unknown = table(1600);
    unknown.push(3);
    frame(&io, &unknown);
    let s = Table::read(device)?;
    assert!(s.control.read_only());
    assert!(s.apply(device, edit(&s)).is_err());
    assert!(io.sends.borrow().iter().all(|p| p[1] == 0));
    Ok(())
}

#[test]
fn missing_invalid_or_changed_active_slot_blocks_sending_any_part_of_a_table() -> Result<()> {
    for slot in [Some(2), Some(0), None] {
        let io = Script::default();
        let device = Protocol { io: &io, pid: 0xe9 };
        frame(&io, &table(1600));
        io.reply(&[1]);
        let s = Table::read(device)?;
        frame(&io, &table(1600));
        if let Some(slot) = slot {
            io.reply(&[slot]);
        }
        assert!(s.apply(device, edit(&s)).is_err());
        assert!(io.sends.borrow().iter().all(|p| p[1] == 0));
        assert!(io.replies.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn reject_unknown_shapes_and_verify_the_returned_xy_not_just_the_acknowledgement() -> Result<()> {
    let io = Script::default();
    let device = Protocol { io: &io, pid: 0x61 };
    for (at, b) in [(0, 6), (1, 0), (1, 6), (2, 2), (2, 9), (4, 255)] {
        let mut data = table(1600);
        data[at] = b;
        frame(&io, &data);
        assert!(Table::read(device).is_err());
    }
    frame(&io, &table(1600)[..35]);
    assert!(Table::read(device).is_err());

    frame(&io, &table(1600));
    let snapshot = Table::read(device)?;
    let mut c = edit(&snapshot);
    if let Value::Stages { dpi, .. } = &mut c.next {
        dpi[0] = [1600, 1700];
    }
    assert!(snapshot.apply(device, c).is_err());
    frame(&io, &table(1600));
    io.reply(&[]);
    frame(&io, &table(1600));
    assert!(snapshot.apply(device, edit(&snapshot)).is_err());
    assert_eq!(
        io.sends
            .borrow()
            .iter()
            .filter(|p| p.len() == 8 && p[1] > 0)
            .count(),
        1
    );
    assert!(io.replies.borrow().is_empty());
    Ok(())
}

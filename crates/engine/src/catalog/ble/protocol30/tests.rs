use super::super::{accessory, tests::Script};
use super::*;

impl Script {
    fn padded(&self, part: &[u8]) {
        let mut first = vec![0xff, part.len() as u8, 0, 0, 0, 0, 0, 2];
        first.resize(FRAME, 0);
        let mut pending = self.replies.borrow_mut();
        pending.push_back(first);
        for chunk in part.chunks(FRAME) {
            let mut packet = chunk.to_vec();
            packet.resize(FRAME, 0);
            pending.push_back(packet);
        }
    }
}

#[test]
fn v3_x_reads_the_continuation_instead_of_zero_header_padding() -> Result<()> {
    let io = Script::default();
    let device = Protocol {
        io: &io,
        pid: BASILISK_V3_X,
    };
    io.padded(&[1]);
    io.padded(&[82]);
    let (percent, status) = accessory::input_battery(&io, device.pid)?;
    assert_eq!(percent, 32);
    assert_eq!(status, crate::catalog::Charge::LevelOnly);
    for _ in 0..4 {
        io.padded(&[1]);
    }
    assert_eq!(accessory::profiles(device, 1)?, (1, 1, vec![1]));
    assert!(io.replies.borrow().is_empty());
    let data = (0..23).collect::<Vec<u8>>();
    io.padded(&data);
    assert_eq!(device.get([11, 132, 1, 0], 38)?, data);
    io.padded(&[1]);
    io.replies.borrow_mut().pop_back();
    assert!(device.get([5, 0x81, 0, 1], 1).is_err());
    assert!(
        io.sends
            .borrow()
            .iter()
            .all(|p| p.len() == HEADER && p[1] == 0)
    );
    Ok(())
}

#[test]
fn mismatched_header_padding_and_oversized_or_ambiguous_replies_are_rejected() {
    for (pid, header, byte) in [(0x00e9, 0, 0), (BASILISK_V3_X, 1, 0), (BASILISK_V3_X, 0, 1)] {
        let io = Script::default();
        io.padded(&[6]);
        io.replies.borrow_mut()[0][3] = header;
        io.replies.borrow_mut()[1][4] = byte;
        assert!(Protocol { io: &io, pid }.get([5, 0x80, 0, 1], 1).is_err());
    }
    for header in [
        vec![0xff, 2, 0, 0, 0, 0, 0, 2],
        vec![0xff, 1, 1, 0, 0, 0, 0, 2],
        vec![0xff, 1, 0, 0, 0, 0, 0, 2, 0, 0],
        vec![0xff, 1, 0, 0, 0, 0, 0, 3],
        vec![32, 1, 0, 0, 0, 0, 0, 2],
    ] {
        let io = Script::default();
        io.replies.borrow_mut().push_back(header);
        assert!(
            Protocol {
                io: &io,
                pid: 0x00e9
            }
            .get([5, 0x80, 0, 1], 1)
            .is_err()
        );
        assert_eq!(io.sends.borrow().len(), 1);
    }
}

#[test]
fn only_the_body_is_split_and_no_fragment_is_retried() -> Result<()> {
    let data = (0..38).collect::<Vec<u8>>();
    let io = Script::default();
    let device = Protocol {
        io: &io,
        pid: 0x00e9,
    };
    let key = [11, 4, 1, 0];
    assert!(device.set(key, &[], || Ok(())).is_err());
    assert!(device.set(key, &[0; 39], || Ok(())).is_err());
    assert!(device.set([5, 0x81, 0, 1], &[1], || Ok(())).is_err());
    assert!(device.get(key, 1).is_err());
    assert!(io.sends.borrow().is_empty());
    io.reply(&[]);
    device.set(key, &data, || Ok(()))?;
    {
        let sent = io.sends.borrow();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0][1..], [38, 0, 0, 11, 4, 1, 0]);
        assert_eq!(sent[1], data[..20]);
        assert_eq!(sent[2], data[20..]);
    }
    io.sends.borrow_mut().clear();
    assert!(
        device
            .set(key, &data, || {
                ensure!(io.sends.borrow().len() < 2, "Device changed");
                Ok(())
            })
            .is_err()
    );
    assert_eq!(io.sends.borrow().len(), 2);
    io.reply(&[1]);
    assert!(device.get([3, 0x82, 0, 0], 1).is_err());
    assert_eq!(io.sends.borrow().len(), 2);
    Ok(())
}

#[test]
fn missing_fragments_retire_the_stream_but_a_complete_rejection_does_not() -> Result<()> {
    let get = [5, 0x81, 0, 1];
    for interruption in [
        vec![],
        vec![vec![0xff, 1, 0, 0, 0, 0, 0, 2]],
        vec![vec![0xff, 0, 0, 0, 0, 0, 0, 1]],
        vec![vec![0xff, 1, 0, 0, 0, 0, 0, 3]],
        vec![vec![0xfe, 0, 0, 0, 0, 0, 0, 5]],
    ] {
        let io = Script::default();
        let device = Protocol { io: &io, pid: 0xe9 };
        io.replies.borrow_mut().extend(interruption);
        assert!(device.get(get, 1).is_err());
        io.reply(&[42]);
        assert!(device.get(get, 1).is_err());
        assert!(device.set([3, 2, 0, 0], &[1], || Ok(())).is_err());
        assert_eq!(io.sends.borrow().len(), 1);
        assert_eq!(io.replies.borrow().len(), 2);
    }
    for (pid, status, width) in [
        (0xe9, 3, HEADER),
        (0xe9, 5, HEADER),
        (0x92, 3, FRAME),
        (BASILISK_V3_X, 5, FRAME),
    ] {
        let io = Script::default();
        let device = Protocol { io: &io, pid };
        let mut reject = vec![0xff, 0, 0, 0, 0, 0, 0, status];
        reject.resize(width, 0x53);
        io.replies.borrow_mut().push_back(reject);
        assert!(device.get(get, 1).is_err());
        io.reply(&[42]);
        assert_eq!(device.get(get, 1)?, [42]);
    }
    Ok(())
}

#[test]
fn subscription_status_only_matches_the_first_packet_on_captured_radios() {
    for pid in [0x92, NAGA_V2, BASILISK_V3_X, 0xac, 0xd5, 0xd8, 0xe9] {
        let mut status = vec![1, 0, 0, 0, 0, 0, 0, 3];
        if matches!(pid, 0x92 | NAGA_V2 | BASILISK_V3_X) {
            status.resize(FRAME, 0x53);
        }
        let startup = StartupStatus::default();
        assert!(!startup.consume(&status));
        startup.subscribe(pid);
        assert!(startup.consume(&status));
        assert!(!startup.consume(&status));

        for n in 0..HEADER {
            let mut other = status.clone();
            other[n] ^= 1;
            startup.subscribe(pid);
            assert!(!startup.consume(&other));
            assert!(!startup.consume(&status));
        }
        startup.subscribe(pid);
        assert!(!startup.consume(&status[..status.len() - 1]));
        startup.subscribe(0xec);
        assert!(!startup.consume(&status));

        let io = Script::default();
        let device = Protocol { io: &io, pid };
        for _ in 0..62 {
            assert_ne!(device.next_id(), 1);
        }
        io.replies.borrow_mut().push_back(status);
        assert!(device.get([5, 0x81, 0, 1], 1).is_err());
        assert_eq!(io.sends.borrow().len(), 1);
    }
}

#[test]
fn fixed_length_radios_reuse_tail_bytes_but_only_return_declared_payloads() -> Result<()> {
    for pid in [NAGA_V2, BASILISK_V3_X] {
        for len in 1..=63 {
            let io = Script::default();
            let device = Protocol { io: &io, pid };
            let payload = (1..=len).collect::<Vec<u8>>();
            let mut packet = vec![0xff, len, 0, 0, 0, 0, 0, 2];
            packet.resize(FRAME, 0x53);
            let mut packets = vec![packet.clone()];
            for data in payload.chunks(FRAME) {
                packet[..data.len()].copy_from_slice(data);
                packets.push(packet.clone());
            }
            io.replies.borrow_mut().extend(packets.clone());
            assert_eq!(device.get([11, 132, 1, 0], 63)?, payload);
            assert!(io.replies.borrow().is_empty());

            if !usize::from(len).is_multiple_of(FRAME) {
                packets.last_mut().unwrap()[FRAME - 1] ^= 0x40;
                io.replies.borrow_mut().extend(packets);
                assert!(device.get([11, 132, 1, 0], 63).is_err());
                assert!(io.replies.borrow().is_empty());
            }
        }
    }
    Ok(())
}

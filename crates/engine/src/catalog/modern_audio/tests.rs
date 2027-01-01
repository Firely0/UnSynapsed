use super::*;
use Request::*;

fn packet(cmd: [u8; 6]) -> [u8; 90] {
    let mut p = [0; 90];
    p[1] = 31;
    p[5..11].copy_from_slice(&cmd);
    p[88] = xor(&p[2..88]);
    p
}

#[test]
fn hammerhead_compares_one_usb_receiver_version_for_all_four_models() -> Result<()> {
    use crate::catalog::audio::firmware;
    use crate::link::{Link, ReadOnly, Transport};

    struct Receiver {
        model: Model,
        reply: Option<[u8; 90]>,
        forwarded: bool,
    }
    impl Transport for Receiver {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            self.forwarded.then_some((0xf1, false))
        }
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            assert!(!self.forwarded);
            self.reply = Some(self.model.earbud_firmware(p, &mut 0, |sent| {
                assert_eq!(sent[..9], [2, 0, 0xe1, 0, 0, 0, 4, 0, 0x93]);
                assert!(sent[9..62].iter().all(|&b| b == 0));
                assert_eq!(sent[62..], [0x97, 0]);
                let mut wire = *sent;
                wire[1] = 2;
                wire[9..13].copy_from_slice(&[1, 4, 6, 0]);
                wire[62] = xor(&wire[3..62]);
                Ok(wire)
            })?);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.reply.take().context("Missing receiver reply")
        }
    }
    for (pid, interface) in [(0xa61, 3), (0xa64, 0), (0xa68, 0), (0xa6c, 0)] {
        let model = model(pid).unwrap();
        assert!(model.feature() && model.interface == interface);
        assert!(firmware::receiver_listing(pid) && firmware::supported(pid));
        assert!(!firmware::dongle_supported(pid));
        let link = |forwarded| Link {
            pid,
            io: Box::new(ReadOnly(Box::new(Receiver {
                model,
                reply: None,
                forwarded,
            }))),
        };
        assert_eq!(firmware::read(&mut link(false))?, [1, 4, 6, 0]);
        assert!(firmware::read(&mut link(true)).is_err());
        assert!(firmware::read_dongle(&mut link(false)).is_err());
    }
    Ok(())
}

#[test]
fn hammerhead_alternate_get_requires_a_verified_unsupported_reply() -> Result<()> {
    let m = model(0xa64).unwrap();
    let p = packet([4, 0, 0x93, 0, 0, 0]);
    let mut seq = 30;
    let result = m.earbud_firmware(&p, &mut seq, |sent| {
        let mut wire = *sent;
        if sent[8] == 0x93 {
            assert_eq!(sent[2], 0xff);
            wire[1] = 5;
            wire[6] = 0;
        } else {
            assert_eq!(sent[..9], [2, 0, 0xe1, 0, 0, 0, 0, 0, 0x87]);
            assert_eq!(sent[62], 0x87);
            wire[1] = 2;
            wire[6] = 4;
            wire[9..13].copy_from_slice(&[1, 3, 2, 1]);
        }
        wire[62] = xor(&wire[3..62]);
        Ok(wire)
    })?;
    assert_eq!(seq, 1);
    assert_eq!(result[5..12], [4, 0, 0x93, 1, 3, 2, 1]);
    assert_eq!(result[88], xor(&result[2..88]));
    for status in [2, 5] {
        for index in [0, 2, 3, 4, 5, 6, 7, 8, 62] {
            let result = m.earbud_firmware(&p, &mut 0, |sent| {
                assert_eq!(sent[8], 0x93);
                let mut wire = *sent;
                wire[1] = status;
                wire[9] = 2;
                wire[index] ^= 1;
                if index != 62 {
                    wire[62] = xor(&wire[3..62]);
                }
                Ok(wire)
            });
            assert!(result.is_err());
        }
    }
    for (status, fill) in [(0, 1), (1, 1), (2, 0), (2, 255), (3, 1), (4, 1)] {
        let result = m.earbud_firmware(&p, &mut 0, |sent| {
            assert_eq!(sent[8], 0x93);
            let mut wire = *sent;
            wire[1] = status;
            wire[9..13].fill(fill);
            wire[62] = xor(&wire[3..62]);
            Ok(wire)
        });
        assert!(result.is_err());
    }
    for (pid, invalid) in [
        (0xa81, p),
        (0xa64, packet([0, 0, 0x93, 0, 0, 0])),
        (0xa64, packet([4, 0, 0x87, 0, 0, 0])),
        (0xa64, packet([4, 0, 0x13, 0, 0, 0])),
        (0xa64, packet([4, 0, 0x93, 1, 0, 0])),
    ] {
        assert!(
            model(pid)
                .unwrap()
                .earbud_firmware(&invalid, &mut 0, |_| panic!("Unexpected USB request"))
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn kraken_v4_reads_only_the_first_version_from_the_selected_local_endpoint() {
    use crate::catalog::{audio::firmware, firmware::Target};
    for (pid, receiver, first) in [(0x056b, false, [1, 8, 2, 0]), (0x056c, true, [2, 1, 0, 4])] {
        let m = model(pid).unwrap();
        assert_eq!(m.interface, 5);
        assert_eq!(output_usage(pid), Some((0xff14, 1)));
        assert!(!m.feature());
        assert!(firmware::local_only(pid));
        assert_eq!(firmware::supported(pid), !receiver);
        assert_eq!(firmware::dongle_supported(pid), receiver);
        let target = Target { pid, via: None };
        assert!(target.readable());
        assert_eq!(target.has_receiver(), receiver);
        assert!(
            !Target {
                pid,
                via: Some(0xa4)
            }
            .readable()
        );
        let op = if receiver { 0x93 } else { 0x87 };
        let request = packet([4, 0, op, 0, 0, 0]);
        let mut wire = [0; 64];
        wire[..13].copy_from_slice(&[2, 2, 96, 0, 0, 0, 28, 0, 0, 0, 2, 1, 24]);
        wire[13..17].copy_from_slice(&first);
        wire[17..21].copy_from_slice(&[8, 0, 0, 0]);
        wire[33..37].copy_from_slice(&[9, 9, 9, 9]);
        wire[62] = xor(&wire[..62]);
        let result = m
            .local_firmware(&request, |sent| {
                let mut expected = [0; 64];
                expected[..13].copy_from_slice(&[2, 0, 96, 0, 0, 0, 4, 0, 0, 0, 2, 0, 0]);
                expected[62] = 100;
                assert_eq!(sent, &expected);
                m.interrupt_reply(sent, |buf, _| {
                    *buf = wire;
                    Ok(buf.len())
                })
            })
            .unwrap();
        assert_eq!(result[5..8], [4, 0, op]);
        assert_eq!(result[8..12], first);
        assert_eq!(result[88], xor(&result[2..88]));
        for i in 0..90 {
            let mut other = request;
            other[i] ^= 1;
            assert!(
                m.local_firmware(&other, |_| panic!("unexpected transfer"))
                    .is_err()
            );
        }
        for i in (0..13).chain([62, 63]) {
            let mut bad = wire;
            bad[i] ^= 1;
            if i != 62 {
                bad[62] = xor(&bad[..62]);
            }
            assert!(m.local_firmware(&request, |_| Ok(bad)).is_err());
        }
        for invalid in [0, 255] {
            let mut bad = wire;
            bad[13..17].fill(invalid);
            bad[62] = xor(&bad[..62]);
            assert!(m.local_firmware(&request, |_| Ok(bad)).is_err());
        }
        let mut remote = wire;
        remote[9] = 128;
        remote[62] = xor(&remote[..62]);
        assert!(m.local_firmware(&request, |_| Ok(remote)).is_err());
        for n in [0, 63] {
            assert!(
                m.local_firmware(&request, |sent| m.interrupt_reply(sent, |buf, _| {
                    *buf = wire;
                    Ok(n)
                }))
                .is_err()
            );
        }
    }
}

#[test]
fn firmware_uses_the_local_usb_target_and_highest_component() {
    use crate::catalog::audio::firmware;
    let mut wire = [0; 64];
    wire[..13].copy_from_slice(&[2, 2, 96, 0, 0, 0, 28, 0, 0, 0, 2, 1, 24]);
    wire[13..21].copy_from_slice(&[1, 9, 255, 0, 1, 10, 0, 0]);
    wire[33..37].copy_from_slice(&[1, 10, 0, 2]);
    wire[62] = xor(&wire[..62]);
    for pid in [
        0x567, 0x568, 0x576, 0x577, 0x579, 0x57a, 0xa4e, 0xa51, 0xa55, 0xa58, 0x101b, 0x101c,
        0x101e,
    ] {
        let m = model(pid).unwrap();
        let receiver = matches!(pid, 0x568 | 0x577 | 0x57a | 0xa55 | 0xa58 | 0x101b | 0x101e);
        assert_eq!(firmware::supported(pid), !receiver);
        assert_eq!(firmware::dongle_supported(pid), receiver);
        let op = if receiver { 0x93 } else { 0x87 };
        let request = packet([4, 0, op, 0, 0, 0]);
        let reply = m
            .local_firmware(&request, |sent| {
                assert_eq!(sent[..13], [2, 0, 96, 0, 0, 0, 4, 0, 0, 0, 2, 0, 0]);
                assert!(sent[13..62].iter().all(|&b| b == 0));
                assert_eq!(sent[62..], [100, 0]);
                Ok(wire)
            })
            .unwrap();
        assert_eq!(reply[5..12], [4, 0, op, 1, 10, 0, 2]);
        assert_eq!(reply[88], xor(&reply[2..88]));
        for wrong in [0x87, 0x93, 0x07, 0x13].into_iter().filter(|&n| n != op) {
            let other = packet([4, 0, wrong, 0, 0, 0]);
            assert!(
                m.local_firmware(&other, |_| panic!("unexpected transfer"))
                    .is_err()
            );
        }
    }
    let m = model(0x577).unwrap();
    let request = packet([4, 0, 0x93, 0, 0, 0]);
    for i in (0..13).chain([62]) {
        let mut bad = wire;
        bad[i] ^= 1;
        if i != 62 {
            bad[62] = xor(&bad[..62]);
        }
        assert!(m.local_firmware(&request, |_| Ok(bad)).is_err());
    }
    for fill in [0, 255] {
        wire[13..37].fill(fill);
        wire[62] = xor(&wire[..62]);
        assert!(m.local_firmware(&request, |_| Ok(wire)).is_err());
    }
}

#[test]
fn audio_valkyrie_uses_full_report_xor_and_zero_based_indicators() {
    let m = model(0x577).unwrap();
    let sent = m.frame(Indicator, None, 5);
    assert_eq!(&sent[..13], &[2, 0, 96, 0, 0, 0, 4, 0, 0, 128, 102, 0, 0]);
    assert_eq!(&sent[62..], &[128, 0]);
    let mut wire = [0; 64];
    wire[..14].copy_from_slice(&[2, 2, 96, 0, 0, 0, 5, 0, 0, 128, 102, 1, 1, 2]);
    wire[62] = 129;
    assert_eq!(m.decode(Indicator, &sent, &wire).unwrap(), 3);
    for idx in [0, 1, 2, 6, 7, 8, 9, 10, 11, 12, 13, 62] {
        let mut bad = wire;
        bad[idx] ^= 1;
        if idx != 62 {
            bad[62] = xor(&bad[..62]);
        }
        assert!(m.decode(Indicator, &sent, &bad).is_err(), "byte {idx}");
    }
    let (cmd, value) = m.parse(&packet([1, 7, 16, 2, 0, 0])).unwrap();
    let set = m.frame(cmd, value, 7);
    assert_eq!(&set[..14], &[2, 0, 96, 0, 0, 0, 5, 0, 0, 128, 230, 0, 1, 1]);
    assert_eq!(&set[62..], &[1, 0]);
    assert_eq!(m.frame(Connected, None, 7)[9..13], [0, 32, 0, 0]);
    assert_eq!(model(0x576).unwrap().frame(Indicator, None, 7)[9], 0);
    assert_eq!(model(0x101e).unwrap().frame(Indicator, None, 7)[9], 128);
}

#[test]
fn kraken_hub_interleaves_unsolicited_status_with_link_battery_and_display_replies() -> Result<()> {
    // Hub capture described in Sebax95/Razer-Kraken-V4-Pro-Battery-Detector-Linux.
    // Command 20 can also be an unsolicited status on the same endpoint.
    let m = model(0x568).unwrap();
    let mut status = [0; 64];
    status[..15].copy_from_slice(&[2, 2, 96, 0, 0, 0, 6, 0, 128, 128, 32, 2, 2, 1, 0]);
    status[62] = xor(&status[..62]);
    assert!(dock_status(&status));
    for (op, value) in [
        (Connected, 1),
        (Battery, 84),
        (Charging, 0),
        (Assign(Setting::Dial), 23),
    ] {
        let sent = m.frame(op, None, 1);
        let mut good = sent;
        good[1] = 2;
        if sent[7] == 23 {
            good[6] = 1;
            good[9] = value;
        } else {
            good[6] = 5;
            good[11..14].copy_from_slice(&[1, 1, value]);
        }
        good[62] = xor(&good[..62]);
        let mut stale = good;
        stale[2] ^= 1;
        let mut other = good;
        other[if sent[7] == 23 { 8 } else { 10 }] ^= 1;
        let mut incoming = [status, stale, other, good].into_iter();
        let reply = m.interrupt_reply(&sent, |wire, timeout| {
            assert!((1..=400).contains(&timeout));
            *wire = incoming.next().unwrap();
            Ok(64)
        })?;
        assert_eq!(m.decode(op, &sent, &reply)?, u16::from(value));
        assert!(incoming.next().is_none());
    }
    Ok(())
}

fn audio_answer(sent: Frame, value: u8) -> Frame {
    let mut reply = sent;
    reply[1] = 2;
    reply[6] = 5;
    reply[11..14].copy_from_slice(&[1, 1, value]);
    reply[62] = xor(&reply[..62]);
    reply
}

#[test]
fn kraken_pro_reads_power_on_the_selected_endpoint_and_checks_each_radio_write() -> Result<()> {
    // The 0568 dock answers 0xff when the headset is off or on its USB
    // cable. A zero percent battery is still a connected headset.
    for (pid, interface, target) in [(0x567, 5, 0), (0x568, 4, 128)] {
        let m = model(pid).unwrap();
        assert_eq!(m.interface, interface);
        for (op, cmd, n) in [(0x80, 0x21, 84), (0x84, 0x2a, 1)] {
            let mut count = 0;
            let r = m.transact(&packet([2, 7, op, 0, 0, 0]), |req, value| {
                count += 1;
                assert_ne!(req, Connected);
                let sent = m.frame(req, value, 1);
                assert_eq!(sent[..13], [2, 0, 96, 0, 0, 0, 4, 0, 0, target, cmd, 0, 0]);
                assert_eq!(sent[62..], [0x66 ^ target ^ cmd, 0]);
                assert!(m.decode(req, &sent, &audio_answer(sent, 255)).is_err());
                m.decode(req, &sent, &audio_answer(sent, n))
            })?;
            assert_eq!(count, 1);
            assert_eq!(r[8..10], [0, n]);
        }
    }
    let hub = model(0x568).unwrap();
    for level in [0, 1, 84, 100, 101, 254, 255] {
        let mut writes = 0;
        let change = hub.transact(&packet([3, 24, 3, 1, 3, 8]), |req, v| {
            let sent = hub.frame(req, v, 2);
            if req == Connected {
                assert_eq!(sent, hub.frame(Battery, None, 2));
                let response = hub.decode(Connected, &sent, &audio_answer(sent, level));
                assert_eq!(
                    response.as_ref().ok().copied(),
                    match level {
                        0..=100 => Some(1),
                        255 => Some(0),
                        _ => None,
                    }
                );
                return response;
            }
            writes += 1;
            assert_eq!((req, v), (SideLevel, Some(8)));
            // RGBLizard/razer-kraken-v4-pro-linux, oled-custom-upload,
            // interleaved microphone-monitoring level and acknowledgement.
            assert_eq!(sent[6..14], [5, 0, 0, 128, 0x99, 0, 1, 8]);
            assert_eq!(sent[62], 0x77);
            let ack = audio_answer(sent, 0);
            assert_eq!(ack[62], 0x7c);
            hub.decode(req, &sent, &ack)
        });
        assert_eq!(change.is_ok(), level <= 100);
        assert_eq!(writes, usize::from(level <= 100));
    }
    Ok(())
}

#[test]
fn marked_audio_replies_validate_role_target_length_and_checksum() -> Result<()> {
    // Kraken V4 receiver prefix and values from Sapd/HeadsetControl#587.
    for (pid, marker) in [(0x56c, 128), (0x568, 0), (0x565, 128), (0x588, 128)] {
        let m = model(pid).unwrap();
        let sent = m.frame(Battery, None, 1);
        let mut wire = [0; 64];
        wire[..14].copy_from_slice(&[2, 2, sent[2], 0, 0, 0, 5, 0, marker, 128, 0x21, 1, 1, 49]);
        wire[62] = xor(&wire[usize::from(marker != 0)..62]);
        assert_eq!(m.decode(Battery, &sent, &wire)?, 49);
        wire[62] = xor(&wire[..62]);
        assert_eq!(m.decode(Battery, &sent, &wire)?, 49);
        for i in (0..13).chain([62, 63]) {
            let mut bad = wire;
            bad[i] ^= if i == 9 { 128 } else { 1 };
            if i != 62 {
                bad[62] = xor(&bad[..62]);
            }
            assert!(
                m.decode(Battery, &sent, &bad).is_err(),
                "{pid:04x} byte {i}"
            );
        }
        let set = m.frame(SideLevel, Some(8), 1);
        if matches!(pid, 0x568 | 0x565) {
            assert!(m.decode(SideLevel, &set, &audio_answer(set, 255)).is_err());
        }
    }
    // Only the BlackShark V2 HyperSpeed cable has the 1.7 target alias.
    for pid in [0x56e, 0x567, 0x56b, 0x587, 0x576] {
        let m = model(pid).unwrap();
        let sent = m.frame(Battery, None, 1);
        let mut reply = audio_answer(sent, 82);
        reply[8..10].copy_from_slice(&[128, 128]);
        reply[62] = xor(&reply[..62]);
        assert_eq!(m.decode(Battery, &sent, &reply).is_ok(), pid == 0x56e);
    }
    Ok(())
}

#[test]
fn only_a_link_reply_may_include_a_second_status_byte() {
    let m = model(0x101b).unwrap();
    for (radio, second) in [(0, 1), (1, 0), (1, 1), (2, 0), (1, 2)] {
        for req in [Connected, Battery, SideSwitch] {
            let sent = m.frame(req, None, 1);
            let mut rx = audio_answer(sent, radio);
            rx[6] = 6;
            rx[12] = 2;
            rx[14] = second;
            rx[62] = xor(&rx[..62]);
            assert_eq!(
                m.decode(req, &sent, &rx).ok(),
                (req == Connected && radio <= 1 && second <= 1).then_some(u16::from(radio))
            );
            rx[11] = 2;
            rx[62] = xor(&rx[..62]);
            assert!(m.decode(req, &sent, &rx).is_err());
        }
    }
}

#[test]
fn unsolicited_headset_input_is_bounded_and_never_masks_a_bad_matching_reply() {
    for pid in [0x567, 0x568, 0x56c, 0x565, 0x577, 0x588, 0x592] {
        let m = model(pid).unwrap();
        let sent = m.frame(Battery, None, 1);
        let mut reads = 0;
        let timeout = m.interrupt_reply(&sent, |buf, _| {
            reads += 1;
            *buf = sent;
            if m.v4() {
                buf[8] ^= 1;
            } else {
                buf[11] = 2;
            }
            Ok(64)
        });
        assert!(timeout.is_err());
        assert!((1..=32).contains(&reads));
        assert!(m.interrupt_reply(&sent, |_, _| Ok(0)).is_err());
        assert!(
            m.interrupt_reply(&sent, |buf, _| {
                buf[0] = sent[0];
                Ok(13)
            })
            .is_err()
        );
        reads = 0;
        let bad = m
            .interrupt_reply(&sent, |buf, _| {
                reads += 1;
                *buf = sent;
                buf[1] = 2;
                buf[11] = 1;
                buf[62] ^= 127;
                Ok(64)
            })
            .unwrap();
        assert_eq!(reads, 1);
        assert!(m.decode(Battery, &sent, &bad).is_err());
    }
}

#[test]
fn receiver_status_decodes_radio_independently_of_bluetooth() {
    for pid in [0x565, 0x56c, 0x577, 0x588, 0x592, 0xa61, 0xa81] {
        let m = model(pid).unwrap();
        let sent = m.frame(Connected, None, 1);
        let max = if earbuds(pid) { 3 } else { 1 };
        for radio in 0..=max + 1 {
            let mut reply = sent;
            reply[1] = 2;
            if m.kind == Kind::Airoha {
                reply[6] = 2;
                reply[9..11].copy_from_slice(&[radio, 1]);
            } else if earbuds(pid) {
                reply[6] = 3;
                reply[9..12].copy_from_slice(&[1, radio, 3]);
            } else {
                reply[6] = 5;
                reply[11..14].copy_from_slice(&[1, 1, radio]);
            }
            reply[62] = xor(&reply[if m.v4() { 3 } else { 0 }..62]);
            assert_eq!(
                m.decode(Connected, &sent, &reply).ok(),
                (radio <= max).then_some(u16::from(radio != 0)),
                "{pid:04X}, status {radio}"
            );
            reply[62] ^= 1;
            assert!(m.decode(Connected, &sent, &reply).is_err());
        }
    }
}

#[test]
fn receiver_checks_precede_each_exchange_and_block_disconnected_writes() {
    let m = model(0x565).unwrap();
    let set = packet([2, 24, 5, 1, 1, 0]);
    let mut sent = vec![];
    assert!(
        m.transact(&set, |cmd, value| {
            sent.push((cmd, value));
            Ok(0)
        })
        .is_err()
    );
    assert_eq!(sent, [(Connected, None)]);
    let reply = m
        .transact(&packet([2, 24, 0x85, 1, 0, 0]), |cmd, value| {
            sent.push((cmd, value));
            Ok(1)
        })
        .unwrap();
    assert_eq!(&sent[1..], &[(Connected, None), (Dnd, None)]);
    assert_eq!(&reply[5..10], &[2, 24, 0x85, 1, 1]);
    assert_eq!(reply[88], xor(&reply[2..88]));
    let wire = m.frame(Dnd, Some(1), 7);
    assert_eq!(wire[2], 103);
    assert_eq!(wire[9..14], [128, 167, 0, 1, 1]);
}

#[test]
fn earbud_levels_use_the_declared_target_and_independent_left_and_right_percentages() {
    use crate::catalog::{PRODUCTS, Value};
    use crate::link::{Link, ReadOnly};

    struct Receiver {
        model: Model,
        radio: u8,
        levels: [u8; 2],
        pending: Option<[u8; 90]>,
    }
    impl Transport for Receiver {
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            assert_eq!(*p, packet([2, 7, 0x80, 0, 0, 0]));
            let mut seq = 0;
            let target = if self.model.pid == 0xa81 { 96 } else { 0 };
            self.pending = Some(self.model.transact(p, |op, value| {
                seq += 1;
                assert_eq!(value, None);
                let sent = self.model.frame(op, value, seq);
                let mut wire = sent;
                wire[1] = 2;
                if seq == 2 {
                    assert_eq!(op, EarbudLevels);
                    assert_eq!(&sent[..9], &[2, 0, target | 2, 0, 0, 0, 0, 7, 0x80]);
                    assert!(sent[9..62].iter().all(|&b| b == 0));
                    assert_eq!(sent[62..], [0x87, 0]);
                    wire[6] = 2;
                    wire[9..11].copy_from_slice(&self.levels);
                } else {
                    assert_eq!(op, EarbudMask);
                    assert_eq!(&sent[..10], &[2, 0, target | seq, 0, 0, 0, 1, 24, 154, 1]);
                    wire[6] = 3;
                    wire[9..12].copy_from_slice(&[1, self.radio, 3]);
                }
                wire[62] = xor(&wire[3..62]);
                self.model.decode(op, &sent, &wire)
            })?);
            assert_eq!(seq, 3);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.pending.take().context("Missing receiver reply")
        }
    }

    for pid in [0xa61, 0xa64, 0xa68, 0xa6c, 0xa81] {
        let p = &PRODUCTS[&pid];
        let field = Control::EarbudLevels;
        assert!(p.controls.contains(&field));
        assert!(p.battery_control().is_none());
        assert!(field.read_only());
        assert_eq!(field.tab_for(pid), "Power");
        for (radio, levels, shown) in [
            (3, [0, 100], [Some(0), Some(100)]),
            (3, [255, 6], [None, Some(6)]),
            (3, [74, 255], [Some(74), None]),
            (1, [43, 77], [Some(43), None]),
            (2, [43, 77], [None, Some(77)]),
        ] {
            let mut link = Link {
                pid,
                io: Box::new(ReadOnly(Box::new(Receiver {
                    model: model(pid).unwrap(),
                    radio,
                    levels,
                    pending: None,
                }))),
            };
            assert_eq!(field.read(&mut link).unwrap(), Value::EarbudLevels(shown));
            assert!(Control::Battery(31).read(&mut link).is_err());
        }
    }
    assert_eq!(
        Value::EarbudLevels([Some(0), None]).display(),
        "Left 0% · Right Unavailable"
    );
}

#[test]
fn earbud_levels_reject_stale_masks_incomplete_pairs_and_invalid_values() {
    for pid in [0xa61, 0xa81] {
        let m = model(pid).unwrap();
        let p = packet([2, 7, 0x80, 0, 0, 0]);
        for (before, pair, after) in [
            (0, [52, 32], 0),
            (3, [52, 32], 1),
            (1, [52, 32], 2),
            (2, [52, 32], 0),
            (3, [255, 255], 3),
            (1, [255, 32], 1),
            (2, [52, 255], 2),
        ] {
            let mut replies = [before, u16::from_be_bytes(pair), after].into_iter();
            assert!(m.transact(&p, |_, _| Ok(replies.next().unwrap())).is_err());
            assert_eq!(replies.len(), if before == 0 { 2 } else { 0 });
        }
        let sent = m.frame(EarbudLevels, None, 3);
        let mut reply = sent;
        reply[1] = 2;
        reply[6] = 2;
        reply[9..11].copy_from_slice(&[18, 0]);
        reply[62] = xor(&reply[3..62]);
        for (idx, n) in [
            (0, 1),
            (1, 5),
            (2, 4),
            (6, 1),
            (6, 3),
            (7, 24),
            (8, 132),
            (9, 101),
            (10, 254),
        ] {
            let mut bad = reply;
            bad[idx] = n;
            bad[62] = xor(&bad[3..62]);
            assert!(m.decode(EarbudLevels, &sent, &bad).is_err());
        }
        reply[62] ^= 1;
        assert!(m.decode(EarbudLevels, &sent, &reply).is_err());
        for cmd in [
            [2, 7, 0, 0, 0, 0],
            [2, 7, 132, 0, 0, 0],
            [2, 7, 128, 1, 0, 0],
        ] {
            assert!(m.parse(&packet(cmd)).is_err());
        }
    }
}

#[test]
fn earbuds_dnd_get_requests_one_byte_and_requires_two_in_response() {
    for pid in [0xa61, 0xa64, 0xa68, 0xa6c, 0xa81] {
        let m = model(pid).unwrap();
        let status = m.frame(Connected, None, 1);
        assert_eq!(status[2], if pid == 0xa81 { 97 } else { 1 });
        assert_eq!(status[6..10], [1, 24, 154, 1]);
        let get = m.frame(Dnd, None, 2);
        assert_eq!(&get[..10], &[2, 0, 98, 0, 0, 0, 1, 24, 133, 1]);
        assert_eq!(get[62], 157);
        let mut wire = get;
        wire[1] = 2;
        wire[6] = 2;
        wire[10] = 1;
        wire[62] = xor(&wire[3..62]);
        assert_eq!(m.decode(Dnd, &get, &wire).unwrap(), 1);
        for (idx, b) in [
            (0, 7),
            (1, 5),
            (2, 99),
            (6, 1),
            (6, 54),
            (7, 7),
            (8, 5),
            (9, 0),
            (10, 2),
        ] {
            let mut bad = wire;
            bad[idx] = b;
            bad[62] = xor(&bad[3..62]);
            assert!(m.decode(Dnd, &get, &bad).is_err());
        }
        let set = m.frame(Dnd, Some(1), 3);
        assert_eq!(set[6..11], [2, 24, 5, 1, 1]);
        assert_eq!(set[62], 31);
    }
}

#[test]
fn kraken_brightness_toggles_the_headset_leds_and_verifies_each_transition() -> Result<()> {
    for (pid, target) in [(0x567, 0), (0x568, 128)] {
        let m = model(pid).unwrap();
        let mut light = [1, 100];
        let mut writes = Vec::new();
        let mut adjust = |value: Option<u8>| {
            let p = packet([
                3,
                15,
                if value.is_some() { 4 } else { 0x84 },
                1,
                0,
                value.unwrap_or(0),
            ]);
            m.transact(&p, |cmd, new| {
                if cmd == Connected {
                    return Ok(1);
                }
                let sent = m.frame(cmd, new, 1);
                assert_eq!(sent[9], target);
                let (index, op) = match cmd {
                    ChromaEnabled => (0, 0x43),
                    Brightness => (1, 0x41),
                    _ => panic!("unrelated control"),
                };
                if let Some(level) = new {
                    assert_eq!(sent[10..14], [op | 0x80, 0, 1, level as u8]);
                    writes.push((sent[10], sent[13]));
                    light[index] = sent[13];
                    if cmd == Brightness && level == 105 {
                        bail!("lost ACK");
                    }
                    m.decode(cmd, &sent, &audio_answer(sent, 0))
                } else {
                    assert_eq!(sent[10..13], [op, 0, 0]);
                    m.decode(cmd, &sent, &audio_answer(sent, light[index]))
                }
            })
        };
        assert_eq!(adjust(None)?[10], 100);
        for level in [0, 105, 255] {
            adjust(Some(level))?;
            assert_eq!(adjust(None)?[10], level);
        }
        assert_eq!(
            writes,
            [(0xc3, 0), (0xc1, 1), (0xc3, 1), (0xc1, 105), (0xc1, 255)]
        );
        let sent = m.frame(ChromaEnabled, None, 1);
        assert!(
            m.decode(ChromaEnabled, &sent, &audio_answer(sent, 2))
                .is_err()
        );
    }
    let other = model(0x56c).unwrap();
    other.transact(&packet([3, 15, 4, 1, 0, 50]), |cmd, _| {
        assert!(matches!(cmd, Connected | Brightness));
        Ok(1)
    })?;
    Ok(())
}

#[test]
fn kraken_failed_level_restores_only_an_unchanged_intermediate_state() {
    for external in [false, true] {
        let (mut on, mut level) = (0, 1);
        let mut sets = vec![];
        let result = kraken_brightness(Some(100), |cmd, v| {
            if let Some(value) = v {
                sets.push((cmd, value));
                if cmd == ChromaEnabled {
                    on = value;
                } else {
                    if external {
                        level = 120;
                    }
                    bail!("level rejected");
                }
            }
            Ok(if cmd == ChromaEnabled { on } else { level })
        });
        assert!(result.is_err());
        assert_eq!(on, u16::from(external));
        assert_eq!(sets[..2], [(ChromaEnabled, 1), (Brightness, 100)]);
        assert_eq!(sets.len(), if external { 2 } else { 3 });
    }
}

#[test]
fn protocol40_targets_and_silence_units_are_binding_specific() {
    for (pid, id, tx) in [
        (0x5b9, 2, 4),
        (0x59f, 2, 4),
        (0x5ab, 7, 100),
        (0x5ad, 7, 100),
    ] {
        let m = model(pid).unwrap();
        let wire = m.frame(Brightness, Some(127), 4);
        assert_eq!(wire[..12], [id, 0, tx, 0, 0, 0, 3, 15, 4, 1, 0, 127]);
        assert_eq!(wire[62], 118);
    }
    let a = model(0x592).unwrap();
    assert_eq!(a.frame(Connected, None, 2)[2], 224);
    assert_eq!(a.frame(Timeout, None, 3)[2..9], [96, 0, 0, 0, 0, 7, 131]);
    assert_eq!(a.frame(Timeout, Some(900), 4)[6..11], [2, 7, 3, 3, 132]);
    let b = model(0x587).unwrap();
    assert_eq!(b.frame(Timeout, Some(900), 4)[10..14], [172, 0, 1, 15]);
    assert_eq!(b.frame(Brightness, Some(170), 5)[10..14], [193, 0, 1, 170]);
}

#[test]
fn unrelated_routes_and_unsupported_writes_fail_before_transport() {
    for pid in [
        0x572, 0x575, 0x57b, 0x589, 0xa4d, 0xa4f, 0xa62, 0xa69, 0xa82, 0x101d, 0x1020,
    ] {
        assert!(model(pid).is_none());
    }
    assert!(headset_controls(0x577, "Main").is_err());
    assert!(headset_controls(0x576, "Receiver").is_err());
    assert!(headset_controls(0xa64, "Main").is_err());
    for (pid, args) in [
        (0x577, [1, 7, 16, 0, 0, 0]),
        (0x577, [1, 7, 16, 4, 0, 0]),
        (0x577, [2, 7, 3, 0, 1, 0]),
        (0x577, [2, 7, 3, 1, 44, 0]),
        (0x577, [3, 15, 4, 1, 0, 10]),
        (0x5b9, [3, 15, 4, 1, 1, 20]),
        (0xa61, [2, 24, 5, 1, 2, 0]),
        (0xa61, [2, 24, 5, 0, 1, 0]),
        (0xa61, [2, 7, 8, 0, 2, 0]),
        (0x56b, [1, 7, 16, 1, 0, 0]),
        (0x568, [2, 24, 5, 1, 1, 0]),
        (0x574, [2, 7, 3, 3, 133, 0]),
    ] {
        assert!(
            model(pid)
                .unwrap()
                .transact(&packet(args), |_, _| panic!("unexpected I/O"))
                .is_err()
        );
    }
}

#[test]
fn headset_functions_validate_every_model_and_option_before_io() -> Result<()> {
    for (&pid, p) in crate::catalog::PRODUCTS.iter() {
        let Some(m) = model(pid) else { continue };
        for setting in Setting::ALL {
            let c = Control::Headset(setting);
            assert_eq!(
                p.controls.contains(&c),
                m.has_assignment(setting),
                "pid {pid:04x} {c:?}"
            );
            for n in [
                0, 1, 2, 3, 4, 5, 6, 15, 16, 23, 24, 47, 48, 255, 256, 511, 512, 65535u16,
            ] {
                let [hi, lo] = n.to_be_bytes();
                let set = packet([3, 24, 28, setting as u8, hi, lo]);
                assert_eq!(
                    m.parse(&set).is_ok(),
                    p.controls.contains(&c) && setting.accepts(n)
                );
                if !p.controls.contains(&c) || !setting.accepts(n) {
                    continue;
                }
                let get = packet([3, 24, 156, setting as u8, 0, 0]);
                let read = m.transact(&get, |cmd, val| {
                    if cmd == Connected {
                        return Ok(1);
                    }
                    assert_eq!((cmd, val), (Assign(setting), None));
                    Ok(n)
                })?;
                assert_eq!(read[8..11], [setting as u8, hi, lo]);
                let wrote = m.transact(&set, |cmd, val| {
                    if cmd == Connected {
                        return Ok(1);
                    }
                    assert_eq!((cmd, val), (Assign(setting), Some(n)));
                    Ok(0)
                })?;
                assert_eq!(wrote[5], 0);
            }
        }
    }
    Ok(())
}

#[test]
fn eq_button_and_roller_use_distinct_audio_opcodes() -> Result<()> {
    for (pid, setting, get, count, set, value) in [
        (0x567, Setting::Button, 94, 1, 222, 1),
        (0x568, Setting::Button, 94, 1, 222, 1),
        (0x56b, Setting::Button, 227, 0, 226, 1),
        (0x56c, Setting::Button, 227, 0, 226, 1),
        (0x587, Setting::Button, 227, 0, 226, 1),
        (0x588, Setting::Button, 227, 0, 226, 1),
        (0x576, Setting::Roller, 106, 0, 234, 3),
        (0x577, Setting::Roller, 106, 0, 234, 47),
        (0x101e, Setting::Roller, 106, 0, 234, 2),
    ] {
        let m = model(pid).unwrap();
        let target = if m.receiver { 128 } else { 0 };
        let command = Assign(setting);
        let sent = m.frame(command, None, 12);
        assert_eq!(sent[6..14], [4, 0, 0, target, get, 0, count, 0]);
        let mut wire = sent;
        wire[1] = 2;
        wire[6] = 5;
        wire[11..14].copy_from_slice(&[1, 1, value]);
        wire[62] = xor(&wire[..62]);
        assert_eq!(m.decode(command, &sent, &wire)?, u16::from(value));
        for (index, error) in [(9, target ^ 128), (10, set), (13, 200)] {
            let mut bad = wire;
            bad[index] = error;
            bad[62] = xor(&bad[..62]);
            assert!(m.decode(command, &sent, &bad).is_err());
        }
        let write = m.frame(command, Some(value.into()), 12);
        assert_eq!(write[6..14], [5, 0, 0, target, set, 0, 1, value]);
        assert!(m.decode(command, &write, &wire).is_err());
    }
    Ok(())
}

#[test]
fn airoha_multifunction_button_checks_slot_and_trigger() -> Result<()> {
    for pid in [0x592, 0x593] {
        let m = model(pid).unwrap();
        for (idx, s) in [Setting::Single, Setting::Double, Setting::Hold]
            .into_iter()
            .enumerate()
        {
            let cmd = Assign(s);
            let get = m.frame(cmd, None, 7);
            let set = m.frame(cmd, Some(255), 7);
            assert_eq!(get[..11], [2, 0, 96, 0, 0, 0, 2, 24, 156, 1, idx as u8]);
            assert_eq!(set[..12], [2, 0, 96, 0, 0, 0, 3, 24, 28, 1, idx as u8, 255]);
            let mut wire = get;
            wire[1] = 2;
            wire[6] = 3;
            wire[11] = 3;
            wire[62] = xor(&wire[3..62]);
            assert_eq!(m.decode(cmd, &get, &wire)?, 3);
            for (i, b) in [(6, 2), (9, 2), (10, 9), (11, 6)] {
                let mut bad = wire;
                bad[i] = b;
                bad[62] = xor(&bad[3..62]);
                assert!(m.decode(cmd, &get, &bad).is_err());
            }
        }
    }
    Ok(())
}

#[test]
fn oled_dial_uses_the_receiver_and_all_nine_mode_flags() -> Result<()> {
    let m = model(0x568).unwrap();
    let list = Assign(Setting::Cycle);
    let active = Assign(Setting::Dial);
    assert_eq!(
        m.frame(active, Some(23), 1)[..10],
        [2, 0, 96, 0, 0, 0, 1, 23, 0, 23]
    );
    let get = m.frame(list, None, 1);
    assert_eq!(get[..10], [2, 0, 96, 0, 0, 0, 0, 23, 129, 0]);
    let write = m.frame(list, Some(0x101), 1);
    assert_eq!(write[6..18], [9, 23, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1]);
    let mut reply = write;
    reply[1] = 2;
    reply[8] = 129;
    assert_eq!(m.decode(list, &get, &reply)?, 0x101);
    reply[6] = 0;
    let read = packet([3, 24, 0x9c, Setting::Cycle as u8, 0, 0]);
    let result = m.transact(&read, |cmd, value| {
        assert_eq!((cmd, value), (list, None));
        m.decode(cmd, &get, &reply)
    })?;
    assert_eq!(result[9..11], [1, 1]);
    let set = packet([3, 24, 0x1c, Setting::Cycle as u8, 1, 1]);
    m.transact(&set, |cmd, value| {
        assert_eq!((cmd, value), (list, Some(0x101)));
        let mut ack = write;
        ack[1] = 2;
        m.decode(cmd, &write, &ack)
    })?;
    for (i, v) in [(1, 3), (2, 0), (6, 8), (7, 0), (8, 128), (10, 2)] {
        let mut bad = reply;
        bad[i] = v;
        assert!(m.decode(list, &get, &bad).is_err());
    }
    assert!(!model(0x567).unwrap().has_assignment(Setting::Dial));
    Ok(())
}

#[test]
fn oled_screen_saver_retained_slots_are_reply_only() -> Result<()> {
    let rx = model(oled::RECEIVER).unwrap();
    for slot in 1..=2 {
        let reply = rx.transact(&packet([2, 23, 0x96, 0, 0, 0]), |cmd, value| {
            assert_eq!(cmd, Display(oled::Setting::Saver));
            assert_eq!(value, None);
            let sent = rx.frame(cmd, value, 5);
            let mut wire = sent;
            wire[1] = 2;
            wire[9..11].copy_from_slice(&[0, slot]);
            let echoed = rx.decode(cmd, &sent, &wire)?;
            wire[6] = 2;
            assert_eq!(rx.decode(cmd, &sent, &wire)?, echoed);
            Ok(echoed)
        })?;
        assert_eq!(&reply[8..10], &[0, slot]);
        let write = packet([2, 23, 22, 0, slot, 0]);
        assert!(
            rx.transact(&write, |_, _| panic!("forwarded a reply as a write"))
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn oled_receiver_screensaver_and_home_screen_have_distinct_wire_lengths() -> Result<()> {
    let rx = model(oled::RECEIVER).unwrap();
    for (op, bytes) in [
        (3, &[30][..]),
        (4, &[4]),
        (6, &[0]),
        (13, &[3]),
        (22, &[0, 0]),
        (22, &[1, 2]),
    ] {
        for get in [true, false] {
            let mut p = [
                bytes.len() as u8,
                23,
                if get { op | 128 } else { op },
                0,
                0,
                0,
            ];
            if !get {
                p[3..3 + bytes.len()].copy_from_slice(bytes);
            }
            let packet = packet(p);
            assert!(model(0x567).unwrap().parse(&packet).is_err());
            assert!(model(0x56c).unwrap().parse(&packet).is_err());
            let reply = rx.transact(&packet, |cmd, value| {
                assert!(matches!(cmd, Display(_)));
                let sent = rx.frame(cmd, value, 5);
                assert_eq!(
                    &sent[1..9],
                    &[0, 96, 0, 0, 0, if get { 0 } else { p[0] }, 23, p[2]]
                );
                assert_eq!(sent[62], 0);
                let mut wire = sent;
                wire[1] = 2;
                if get {
                    wire[9..9 + bytes.len()].copy_from_slice(bytes);
                    let echoed = rx.decode(cmd, &sent, &wire)?;
                    wire[6] = p[0];
                    assert_eq!(rx.decode(cmd, &sent, &wire)?, echoed);
                } else {
                    assert_eq!(&sent[9..9 + bytes.len()], bytes);
                }
                let mut bad = wire;
                bad[8] ^= 1;
                assert!(rx.decode(cmd, &sent, &bad).is_err());
                bad = wire;
                bad[6] = 255;
                assert!(rx.decode(cmd, &sent, &bad).is_err());
                rx.decode(cmd, &sent, &wire)
            })?;
            if get {
                assert_eq!(&reply[8..8 + bytes.len()], bytes);
            }
        }
    }
    for p in [
        [1, 23, 3, 29, 0, 0],
        [1, 23, 13, 8, 0, 0],
        [1, 23, 18, 10, 0, 0],
        [2, 23, 22, 0, 1, 0],
        [2, 23, 22, 1, 3, 0],
        [2, 23, 13, 0, 0, 0],
        [1, 23, 0x86, 1, 0, 0],
        [1, 23, 5, 1, 0, 0],
    ] {
        assert!(rx.parse(&packet(p)).is_err());
    }
    Ok(())
}

#[test]
fn prompt_index_and_header_follow_the_product_transport() -> Result<()> {
    for (pid, index) in [
        (0x576, 0),
        (0x577, 0),
        (0x593, 0),
        (0x592, 0),
        (0xa64, 255),
        (0xa81, 255),
    ] {
        let m = model(pid).unwrap();
        let (cmd, value) = m.parse(&packet([2, 24, 144, 1, index, 0]))?;
        assert_eq!((cmd, value), (Prompt(index), None));
        let sent = m.frame(cmd, value, 4);
        let write = m.frame(cmd, Some(1), 4);
        let mut wire = sent;
        wire[1] = 2;
        let (start, id) = if m.v4() {
            assert_eq!(sent[6..12], [2, 24, 144, 1, index, 0]);
            assert_eq!(write[6..12], [3, 24, 16, 1, index, 1]);
            wire[6] = 3;
            wire[11] = 1;
            (3, 10)
        } else {
            let dest = if m.receiver { 128 } else { 0 };
            assert_eq!(sent[6..14], [5, 0, 0, dest, 101, 0, 1, 0]);
            assert_eq!(write[6..15], [6, 0, 0, dest, 229, 0, 2, 0, 1]);
            wire[6] = 6;
            wire[11] = 1;
            wire[12] = 2;
            wire[14] = 1;
            (0, 13)
        };
        wire[62] = xor(&wire[start..62]);
        assert_eq!(m.decode(cmd, &sent, &wire)?, 1);
        for (pos, wrong) in [(id, index ^ 1), (id + 1, 2)] {
            let mut bad = wire;
            bad[pos] = wrong;
            bad[62] = xor(&bad[start..62]);
            assert!(m.decode(cmd, &sent, &bad).is_err());
        }
        for bad in [
            [2, 24, 144, 0, index, 0],
            [3, 24, 16, 1, index, 2],
            [3, 24, 16, 1, !index, 0],
            [3, 24, 16, 1, 1, 0],
        ] {
            assert!(m.parse(&packet(bad)).is_err());
        }
        let response = m.transact(&packet([2, 24, 144, 1, index, 0]), |cmd, _| {
            Ok(u16::from(cmd == Connected))
        })?;
        assert_eq!(response[5..11], [3, 24, 144, 1, index, 0]);
        if m.receiver {
            assert!(
                m.transact(&packet([3, 24, 16, 1, index, 1]), |request, _| {
                    assert_eq!(request, Connected);
                    Ok(0)
                })
                .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn cancellation_is_bound_to_exact_headset_and_preserves_independent_level() -> Result<()> {
    use crate::catalog::PRODUCTS;
    let enabled = PRODUCTS
        .values()
        .filter(|p| p.controls.contains(&Control::Cancellation))
        .count();
    assert_eq!(enabled, 10);
    for p in PRODUCTS.values() {
        let Some(m) = model(p.pid) else { continue };
        let get = packet([1, 24, 134, 1, 0, 0]);
        let put = packet([3, 24, 6, 1, 80, 4]);
        if !p.controls.contains(&Control::Cancellation) {
            assert!(m.parse(&get).is_err() && m.parse(&put).is_err());
            continue;
        }
        let (cmd, value) = m.parse(&get)?;
        assert_eq!(cmd, Cancellation);
        let sent = m.frame(cmd, value, 4);
        let (cmd, value) = m.parse(&put)?;
        let write = m.frame(cmd, value, 4);
        let mut wire = sent;
        wire[1] = 2;
        let (start, slot, offset) = if m.v4() {
            assert_eq!(sent[6..12], [1, 24, 134, 1, 0, 0]);
            assert_eq!(write[6..12], [3, 24, 6, 1, 80, 4]);
            wire[6] = 3;
            (3, 9, 10)
        } else {
            assert_eq!(sent[10..13], [18, 0, 0]);
            let argument = if p.pid == 0x101b { 1 } else { 4 };
            assert_eq!(write[10..15], [146, 0, 2, 80, argument]);
            wire[6] = 6;
            wire[11] = 1;
            wire[12] = 2;
            (0, 11, 13)
        };
        wire[offset..offset + 2].copy_from_slice(&[1, 7]);
        wire[62] = xor(&wire[start..62]);
        assert_eq!(m.decode(cmd, &sent, &wire)?, 0x0107);
        for (n, b) in [(slot, 3), (offset, 255), (offset + 1, 12), (6, 2)] {
            let mut bad = wire;
            bad[n] = b;
            bad[62] = xor(&bad[start..62]);
            assert!(m.decode(cmd, &sent, &bad).is_err());
        }
        for bad in [
            [1, 24, 134, 0, 0, 0],
            [3, 24, 6, 0, 80, 7],
            [3, 24, 6, 1, 10, 7],
            [3, 24, 6, 1, 1, 11],
        ] {
            assert!(m.parse(&packet(bad)).is_err());
        }
        if m.receiver {
            assert!(
                m.transact(&put, |command, _| {
                    assert_eq!(command, Connected);
                    Ok(0)
                })
                .is_err()
            );
        }
    }
    Ok(())
}

#[test]
fn blackshark_ps_noise_status_is_valid_only_for_writes() -> Result<()> {
    for pid in [0x101b, 0x101c, 0x577] {
        let m = model(pid).unwrap();
        for state in [0, noise::ANC, noise::AMBIENT] {
            let request = packet([3, 24, 6, 1, state, 4]);
            let (cmd, value) = m.parse(&request)?;
            let sent = m.frame(cmd, value, 0);
            let level = if pid == 0x101b && state == noise::AMBIENT {
                1
            } else {
                4
            };
            assert_eq!(sent[10..15], [0x92, 0, 2, state, level]);
            let mut reply = audio_answer(sent, 0);
            reply[14] = 0;
            reply[62] = xor(&reply[..62]);
            assert_eq!(m.decode(cmd, &sent, &reply).is_ok(), pid == 0x101b);
            assert!(m.decode(cmd, &sent, &audio_answer(sent, 1)).is_err());
            let get = m.frame(cmd, None, 0);
            assert!(m.decode(cmd, &get, &audio_answer(get, 0)).is_err());
            reply[6] = 6;
            reply[12..15].copy_from_slice(&[2, state, 4]);
            reply[10] = 0x12;
            reply[62] = xor(&reply[..62]);
            assert_eq!(m.decode(cmd, &get, &reply)?, u16::from_be_bytes([state, 4]));
        }
        assert_eq!(m.parse(&packet([3, 24, 6, 1, 1, 5])).is_ok(), pid != 0x101b);
    }
    Ok(())
}

#[test]
fn protocols_keep_off_distinct_from_the_shortest_audio_timeout() -> Result<()> {
    for (id, minutes) in [
        (0x567, 20u8),
        (0x568, 25),
        (0x56c, 17),
        (0x56e, 16),
        (0x574, 5),
        (0x574, 15),
        (0x587, 15),
        (0x592, 15),
        (0x577, 30),
        (0x5ab, 45),
        (0x5ad, 60),
        (0xa61, 5),
        (0xa81, 5),
    ] {
        let m = model(id).unwrap();
        let s = u16::from(minutes) * 60;
        let [hi, lo] = s.to_be_bytes();
        let (cmd, v) = m.parse(&packet([2, 7, 3, hi, lo, 0]))?;
        assert_eq!((cmd, v), (Timeout, Some(s)));
        let w = m.frame(cmd, v, 3);
        assert!(m.parse(&packet([2, 7, 3, hi, lo + 1, 0])).is_err());
        assert_eq!(m.parse(&packet([2, 7, 3, 0, 0, 0])).is_ok(), !m.v4());
        assert_eq!(m.parse(&packet([2, 7, 8, 0, 1, 0])).is_ok(), m.v4());
        let get = m.frame(cmd, None, 3);
        let mut rx = get;
        rx[1] = 2;
        let start = if m.v4() {
            assert_eq!(w[6..11], [2, 7, 3, hi, lo]);
            assert_eq!(m.frame(Silence, Some(1), 3)[6..11], [2, 7, 8, 1, 1]);
            rx[6] = 2;
            rx[9..11].copy_from_slice(&[hi, lo]);
            3
        } else {
            assert_eq!(w[10..14], [172, 0, 1, minutes]);
            rx[6] = 5;
            rx[11..14].copy_from_slice(&[1, 1, minutes]);
            0
        };
        rx[62] = xor(&rx[start..62]);
        assert_eq!(m.decode(cmd, &get, &rx)?, s);
        rx[9 + if m.v4() { 0 } else { 4 }] = 255;
        rx[62] = xor(&rx[start..62]);
        assert!(m.decode(cmd, &get, &rx).is_err());
    }
    let m = model(0x5b9).unwrap();
    assert!(m.parse(&packet([2, 7, 0x83, 0, 0, 0])).is_err());
    Ok(())
}

#[test]
fn sidetone_uses_the_monitor_channel_and_never_speaker_volume() -> Result<()> {
    use crate::catalog::{Control, PRODUCTS, Value};
    for p in PRODUCTS.values() {
        let Some(m) = model(p.pid) else { continue };
        for (toggle, get_op, transport, cmd, v) in [
            (false, 131, 25, SideLevel, 12),
            (true, 132, 24, SideSwitch, 1),
        ] {
            let get = packet([2, 24, get_op, 1, 3, 0]);
            let set = packet([3, 24, get_op - 128, 1, 3, v]);
            if !sidetone::supported(p.pid) {
                assert!(m.parse(&get).is_err() && m.parse(&set).is_err());
                continue;
            }
            assert_eq!(m.parse(&get)?, (cmd, None));
            assert_eq!(m.parse(&set)?, (cmd, Some(v.into())));
            let w = m.frame(cmd, Some(v.into()), 2);
            let sent = m.frame(cmd, None, 2);
            let mut rx = sent;
            rx[1] = 2;
            let (start, index) = if m.v4() {
                assert_eq!(w[6..12], [3, 24, get_op - 128, 1, 3, v]);
                assert_eq!(sent[6..12], [2, 24, get_op, 1, 3, 0]);
                rx[6] = 3;
                (3, 11)
            } else {
                assert_eq!(w[10..14], [transport | 128, 0, 1, v]);
                assert_eq!(sent[10..13], [transport, 0, 0]);
                rx[6] = 5;
                rx[11] = 1;
                rx[12] = 1;
                (0, 13)
            };
            rx[index] = v;
            rx[62] = xor(&rx[start..62]);
            assert_eq!(m.decode(cmd, &sent, &rx)?, u16::from(v));
            rx[index] = if toggle { 2 } else { 16 };
            rx[62] = xor(&rx[start..62]);
            assert!(m.decode(cmd, &sent, &rx).is_err());
            for (channel, level) in [(1, v), (2, v), (4, v), (3, if toggle { 2 } else { 16 })] {
                assert!(
                    m.parse(&packet([3, 24, get_op - 128, 1, channel, level]))
                        .is_err()
                );
            }
        }
        if sidetone::supported(p.pid) {
            let mut l = crate::catalog::tests::fake(p.pid);
            let c = Control::Sidetone(sidetone::Field::Level);
            assert!(p.controls.contains(&c));
            let old = c.read(&mut l)?;
            c.change(&mut l, old, Value::MonitorLevel(13))?;
            assert_eq!(c.read(&mut l)?, Value::MonitorLevel(13));
            assert!(c.change(&mut l, old, Value::MonitorLevel(5)).is_err());
        }
    }
    Ok(())
}

#[test]
fn listening_commands_are_bound_to_family_and_reject_invalid_modes() -> Result<()> {
    use crate::catalog::{PRODUCTS, listening::Field::*};
    let mut count = [0; 6];
    for p in PRODUCTS.values() {
        let Some(m) = model(p.pid) else { continue };
        for (i, (field, op, transport, len, v, bad)) in [
            (AutoPause, 30, 0, 1, 0, 2),
            (Gestures, 34, 0, 2, 0, 2),
            (Call, 11, 93, 1, 2, 3),
            (Latency, 14, 95, 1, 0, 2),
            (Source, 18, 0, 2, 2, 1),
            (BluetoothSwitch, 18, 0, 2, 3, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let cmd = Listening(field);
            let get = packet([2, 24, op | 128, 1, 0, 0]);
            let set = packet([2, 24, op, 1, v, 0]);
            let c = Control::Listening(field);
            if !field.supported(p.pid) {
                assert!(!p.controls.contains(&c));
                if op == 18 && Field::from_op(p.pid, op).is_some() {
                    // The same read exists on both families. AUX is unavailable on the earbuds.
                    if field == Source {
                        assert!(m.parse(&set).is_err());
                    }
                    continue;
                }
                assert!(
                    m.parse(&get).is_err() && m.parse(&set).is_err(),
                    "{:x} {field:?}",
                    p.pid
                );
                continue;
            }
            count[i] += 1;
            assert!(p.controls.contains(&c));
            assert_eq!(m.parse(&get)?, (cmd, None));
            assert_eq!(m.parse(&set)?, (cmd, Some(v.into())));
            for bad in [
                [2, 24, op, 1, bad, 0],
                [2, 24, op, 2, v, 0],
                [1, 24, op, 1, v, 0],
                [2, 24, op | 128, 1, 1, 0],
            ] {
                assert!(m.parse(&packet(bad)).is_err());
            }
            let w = m.frame(cmd, Some(v.into()), 2);
            let sent = m.frame(cmd, None, 2);
            let mut rx = sent;
            rx[1] = 2;
            let (start, index) = if m.v4() {
                assert_eq!(w[6..12], [2, 24, op, 1, v, 0]);
                assert_eq!(sent[6..12], [len, 24, op | 128, 1, 0, 0]);
                rx[6] = 2;
                (3, 10)
            } else {
                assert!(transport > 0);
                assert_eq!(w[10..14], [transport | 128, 0, 1, v]);
                assert_eq!(sent[10..13], [transport, 0, 0]);
                rx[6] = 5;
                rx[11] = 1;
                rx[12] = 1;
                (0, 13)
            };
            rx[index] = v;
            rx[62] = xor(&rx[start..62]);
            assert_eq!(m.decode(cmd, &sent, &rx)?, u16::from(v));
            rx[index] = bad;
            rx[62] = xor(&rx[start..62]);
            assert!(m.decode(cmd, &sent, &rx).is_err());
            let mut l = crate::catalog::tests::fake(p.pid);
            let before = c.read(&mut l)?;
            let after = field.decode(v).unwrap();
            c.change(&mut l, before, after)?;
            assert_eq!(c.read(&mut l)?, after);
        }
    }
    assert_eq!(count, [5, 5, 13, 11, 2, 5]);
    Ok(())
}

#[test]
fn stored_preset_selection_round_trips_on_each_blackshark_connection() -> Result<()> {
    use crate::catalog::{
        PRODUCTS, Value,
        bands::order::{self, Edit},
    };
    use crate::link::Link;

    struct Headset {
        model: Model,
        active: [bool; 9],
        staged: Option<u8>,
        mask: [u8; 11],
        gains: [u8; 10],
        edited: bool,
        enabled: u8,
        batch: bool,
        reply: Option<[u8; 90]>,
    }
    impl Transport for Headset {
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            let sent = self.model.eq_frame(p, 0)?;
            assert_eq!(sent[9], if self.model.receiver { 128 } else { 0 });
            let data = &sent[13..13 + sent[12] as usize];
            let payload = match (sent[10], data) {
                (0x60, &[i]) => vec![
                    i,
                    i,
                    u8::from(i < 5),
                    self.active[i as usize] as u8,
                    order::PRESETS[i as usize].0,
                    u8::from(i == 1 && self.edited),
                ],
                (0x15, [0]) => vec![0; 11],
                (0x15, [1]) => [vec![1], self.gains.to_vec()].concat(),
                (0x1e, []) => vec![self.enabled],
                (0x6b, []) => self.mask.to_vec(),
                (0xe1, &[flag @ 1..=2]) => {
                    assert_ne!(self.batch, flag == 1);
                    assert!(self.staged.is_none());
                    self.batch = flag == 1;
                    vec![0]
                }
                (0x95, [1, gains @ ..]) if self.batch => {
                    assert!(self.staged.replace(1).is_none());
                    if self.active[1] {
                        assert_eq!(gains[0], if self.edited { 6 } else { 0x84 });
                        assert_eq!(gains[1..], [1; 9]);
                    } else {
                        // Selecting this position must preserve its saved curve.
                        assert_eq!(gains, self.gains);
                    }
                    self.gains.copy_from_slice(gains);
                    vec![0]
                }
                (0xe0, &[1, 1, 1, 1, 1, edited @ 0..=1]) if self.batch => {
                    assert_eq!(self.staged.take(), Some(1));
                    self.edited = edited == 1;
                    self.active.fill(false);
                    self.active[1] = true;
                    vec![0]
                }
                (0xeb, mask) if !self.batch => {
                    self.mask.copy_from_slice(mask);
                    vec![0]
                }
                (0x9e, &[on @ 0..=1]) if !self.batch => {
                    self.enabled = on;
                    vec![0]
                }
                _ => panic!("Unexpected headset EQ request {:02x} {data:?}", sent[10]),
            };
            let mut answer = audio_answer(sent, 0);
            answer[6] = 4 + payload.len() as u8;
            answer[12] = payload.len() as u8;
            answer[13..62].fill(0);
            answer[13..13 + payload.len()].copy_from_slice(&payload);
            answer[62] = xor(&answer[..62]);
            self.reply = Some(self.model.eq_reply(p, &sent, &answer)?);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.reply.take().context("Missing headset EQ response")
        }
    }

    let eq = Control::PlaybackEq;
    for &pid in PRODUCTS.keys().filter(|&&pid| order::supports(pid)) {
        let mut link = Link {
            pid,
            io: Box::new(Headset {
                model: model(pid).unwrap(),
                active: std::array::from_fn(|i| i == 0),
                staged: None,
                mask: [0; 11],
                gains: [1; 10],
                edited: false,
                enabled: 0,
                batch: false,
                reply: None,
            }),
        };
        let before = eq.read(&mut link)?;
        eq.change(&mut link, before, Value::StoreEq(Edit::Play(1)))?;
        let Value::StoredEq(after) = eq.read(&mut link)? else {
            panic!()
        };
        assert_eq!(
            (after.active, after.processing, after.gains),
            (1, Some(true), [1; 10]),
            "{pid:04x}"
        );
        for (enabled, gain) in [(true, -4), (false, 6)] {
            if !enabled {
                let current = eq.read(&mut link)?;
                eq.change(&mut link, current, Value::StoreEq(Edit::Power(false)))?;
            }
            let before = eq.read(&mut link)?;
            let Value::StoredEq(board) = before else {
                panic!()
            };
            assert_eq!(board.processing, Some(enabled));
            let mut next = board.gains;
            next[0] = gain;
            eq.change(&mut link, before, Value::StoreEq(Edit::Curve(next)))?;
            let Value::StoredEq(saved) = eq.read(&mut link)? else {
                panic!()
            };
            assert_eq!(saved.gains, next, "{pid:04x}");
            assert_eq!((saved.active, saved.processing), (1, Some(true)));
            assert!(saved.edited(1));
        }
    }
    Ok(())
}

#[test]
fn stored_preset_switch_stays_on_the_blackshark_playback_endpoint() -> Result<()> {
    let mut seen = 0;
    for &pid in crate::catalog::PRODUCTS
        .keys()
        .filter(|&&id| bands::order::supports(id))
    {
        let m = model(pid).unwrap();
        let read = packet([0, 24, 0x9e, 0, 0, 0]);
        let tx = m.eq_frame(&read, 1)?;
        assert_eq!(
            tx[6..13],
            [4, 0, 0, if m.receiver { 128 } else { 0 }, 30, 0, 0]
        );
        for level in [0, 1] {
            assert_eq!(m.eq_reply(&read, &tx, &audio_answer(tx, level))?[8], level);
            let set = packet([1, 24, 30, level, 0, 0]);
            let out = m.eq_frame(&set, 2)?;
            assert_eq!(out[6..14], [5, 0, 0, tx[9], 158, 0, 1, level]);
            assert!(m.eq_reply(&set, &out, &audio_answer(out, 0)).is_ok());
            assert!(m.eq_reply(&set, &out, &audio_answer(out, 1)).is_err());
            let mut wrong = audio_answer(tx, level);
            wrong[9] ^= 128;
            wrong[62] ^= 128;
            assert!(m.eq_reply(&read, &tx, &wrong).is_err());
        }
        assert!(m.eq_frame(&packet([1, 24, 30, 2, 0, 0]), 3).is_err());
        assert!(m.eq_frame(&packet([0, 24, 30, 0, 0, 0]), 3).is_err());
        seen += 1;
    }
    assert!(seen > 1);
    Ok(())
}

#[test]
fn signed_bands_reject_a_wrong_receiver_or_corrupt_header() {
    for id in [0x565, 0x56e, 0x567, 0x568, 0x56b, 0x56c, 0x574] {
        let m = model(id).unwrap();
        let get = packet([10, 24, 0x95, 0, 0, 0]);
        let tx = m.eq_frame(&get, 5).unwrap();
        assert_eq!(tx[10..13], [21, 0, 0]);
        assert_eq!(tx[9], if m.receiver { 128 } else { 0 });
        let mut response = tx;
        response[1] = 2;
        response[6] = 14;
        response[11] = 1;
        response[12] = 10;
        response[13] = 251;
        response[62] = xor(&response[..62]);
        let result = m.eq_reply(&get, &tx, &response).unwrap();
        assert_eq!(result[8] as i8, -5);
        response[8] = 128;
        response[62] = xor(&response[..62]);
        assert_eq!(m.eq_reply(&get, &tx, &response).unwrap(), result);
        for i in 0..13 {
            let mut bad = response;
            bad[i] ^= 1;
            bad[62] = xor(&bad[..62]);
            assert!(m.eq_reply(&get, &tx, &bad).is_err(), "{id:04x} byte {i}");
        }
        let mut set = packet([10, 24, 21, 251, 0, 0]);
        let out = m.eq_frame(&set, 1).unwrap();
        let expected = if matches!(id, 0x565 | 0x56e) { 0 } else { 251 };
        assert_eq!(out[10..14], [149, 0, 10, expected]);
        if matches!(id, 0x565 | 0x56e | 0x567 | 0x568) {
            assert!(m.eq_reply(&set, &out, &audio_answer(out, 0)).is_ok());
            assert!(m.eq_reply(&set, &out, &audio_answer(out, 255)).is_err());
        }
        set[17] = 13;
        assert!(m.eq_frame(&set, 1).is_err());
        assert!(m.eq_frame(&packet([1, 24, 19, 250, 0, 0]), 1).is_err());
    }
    assert!(
        model(0x577)
            .unwrap()
            .eq_frame(&packet([1, 24, 0x93, 0, 0, 0]), 1)
            .is_err()
    );
}

#[test]
fn hyperspeed_eq_calibrates_only_speaker_writes_and_rejects_saturation() {
    for id in [0x565, 0x56e] {
        let m = model(id).unwrap();
        let mut set = packet([10, 24, 21, 0, 0, 0]);
        set[8..18].copy_from_slice(&[-9i8, -8, -7, -6, -5, 0, 1, 2, 5, 6].map(|x| x as u8));
        let out = m.eq_frame(&set, 3).unwrap();
        assert_eq!(out[13..23], [252, 253, 254, 255, 0, 5, 6, 7, 10, 11]);
        assert_eq!(out[62], xor(&out[..62]));
        for gain in [-10i8, 7] {
            set[8] = gain as u8;
            assert!(m.eq_frame(&set, 1).is_err());
        }
        let preset = packet([1, 24, 19, 255, 0, 0]);
        assert_eq!(m.eq_frame(&preset, 1).unwrap()[13], 255);
    }
}

#[test]
fn v4_eq_keeps_profiles_speaker_target_and_legacy_query_widths_separate() {
    for pid in [0x5ab, 0x5ad, 0x5b9, 0xa61, 0xa64, 0xa68, 0xa6c, 0xa81] {
        let m = model(pid).unwrap();
        let legacy = matches!(pid, 0x5ab | 0xa81);
        let get = if legacy {
            packet([2, 24, 128, 1, 0, 0])
        } else {
            packet([3, 24, 128, 1, 1, 0])
        };
        let sent = m.eq_frame(&get, 7).unwrap();
        assert_eq!(sent[2], if pid == 0x5b9 { 7 } else { 103 });
        assert_eq!(sent[6..12], get[5..11]);
        assert_eq!(sent[62], xor(&sent[3..62]));
        let mut response = sent;
        response[1] = 2;
        response[6] = 4;
        response[9..13].copy_from_slice(&[1, 1, 0, 2]);
        response[62] = xor(&response[3..62]);
        assert_eq!(
            m.eq_reply(&get, &sent, &response).unwrap()[8..12],
            [1, 1, 0, 2]
        );
        for j in 0..9 {
            let mut bad = response;
            bad[j] ^= 1;
            bad[62] = xor(&bad[3..62]);
            assert!(m.eq_reply(&get, &sent, &bad).is_err());
        }
        let read = if legacy {
            packet([12, 24, 129, 1, 0, 0])
        } else {
            packet([if pid == 0x5b9 { 3 } else { 2 }, 24, 129, 1, 1, 0])
        };
        assert!(m.eq_frame(&read, 3).is_ok());
        let mut bad = read;
        bad[9] = 2;
        assert!(m.eq_frame(&bad, 3).is_err());
        let mut set = packet([4, 24, 0, 1, 1, 0]);
        set[11] = if matches!(pid, 0x5ab | 0x5ad) { 16 } else { 31 };
        let sent = m.eq_frame(&set, 8).unwrap();
        let mut ack = sent;
        ack[1] = 2;
        ack[12] = 1;
        ack[62] = xor(&ack[3..62]);
        assert!(m.eq_reply(&set, &sent, &ack).is_err());
        set[11] = 255;
        assert!(m.eq_frame(&set, 1).is_err());
    }
}

#[test]
fn microphone_writes_never_target_playback() {
    for pid in [0x576, 0x577, 0x579, 0x57a, 0x592, 0x593] {
        let m = model(pid).unwrap();
        let v4 = m.kind == Kind::Airoha;
        let mut set = if v4 {
            packet([12, 24, 1, 1, 2, 132])
        } else {
            packet([10, 24, 23, 132, 0, 0])
        };
        let frame = m.eq_frame(&set, 6).unwrap();
        if v4 {
            assert_eq!(frame[2], 96);
            assert_eq!(frame[6..12], [12, 24, 1, 1, 2, 132]);
            set[9] = 3;
        } else {
            assert_eq!(frame[9], if m.receiver { 128 } else { 0 });
            assert_eq!(frame[10..14], [151, 0, 10, 132]);
            set[7] = 21;
        }
        assert!(m.eq_frame(&set, 6).is_err());
        let bad = if v4 {
            packet([4, 24, 0, 1, 2, 0])
        } else {
            packet([1, 24, 22, 255, 0, 0])
        };
        assert!(m.eq_frame(&bad, 3).is_err());
    }
}

#[test]
fn presets_use_a_position_query_and_an_eleven_byte_reply() {
    for pid in [0x576, 0x577, 0x101e] {
        let m = model(pid).unwrap();
        let cmd = packet([1, 24, 149, 8, 0, 0]);
        let sent = m.eq_frame(&cmd, 7).unwrap();
        assert_eq!(&sent[10..14], &[21, 0, 1, 8]);
        let mut wire = sent;
        wire[1] = 2;
        wire[6] = 15;
        wire[11] = 1;
        wire[12] = 11;
        wire[14] = 134;
        wire[62] = xor(&wire[..62]);
        let answer = m.eq_reply(&cmd, &sent, &wire).unwrap();
        assert_eq!(answer[5], 11);
        assert_eq!(&answer[8..10], &[8, 134]);
        assert!(m.eq_frame(&packet([1, 24, 149, 9, 0, 0]), 3).is_err());
        assert!(m.eq_frame(&packet([1, 24, 97, 0, 0, 0]), 3).is_err());
        assert!(m.eq_frame(&packet([11, 24, 21, 8, 7, 0]), 3).is_err());
    }
}

#[test]
fn balance_is_reversed_once_on_each_game_chat_headset() -> Result<()> {
    use crate::catalog::{Control, PRODUCTS, Value, tests::fake};
    let mut count = 0;
    for p in PRODUCTS
        .values()
        .filter(|p| p.controls.contains(&Control::GameChat))
    {
        count += 1;
        let m = model(p.pid).unwrap();
        let (get, val) = m.parse(&packet([1, 24, 228, 0, 0, 0]))?;
        let tx = m.frame(get, val, 7);
        let (read, write) = match p.pid {
            0x56b | 0x56c | 0x587 | 0x588 => (0xe5, 0xe4),
            _ => (0x5c, 0xdc),
        };
        assert_eq!(&tx[10..13], &[read, 0, 0]);
        let mut link = fake(p.pid);
        let mut old = Control::GameChat.read(&mut link)?;
        assert_eq!(old, Value::MonitorLevel(10));
        for v in [20, 0, 10] {
            let (set, val) = m.parse(&packet([1, 24, 100, 20 - v, 0, 0]))?;
            let sent = m.frame(set, val, 7);
            assert_eq!(&sent[10..14], &[write, 0, 1, 20 - v]);
            let mut wire = tx;
            wire[1] = 2;
            wire[6] = 5;
            wire[11] = 1;
            wire[12] = 1;
            wire[13] = 20 - v;
            wire[62] = xor(&wire[..62]);
            assert_eq!(m.decode(get, &tx, &wire)?, u16::from(20 - v));
            let next = Value::MonitorLevel(v);
            Control::GameChat.change(&mut link, old, next)?;
            old = Control::GameChat.read(&mut link)?;
            assert_eq!(old, next);
        }
        assert!(m.parse(&packet([1, 24, 100, 21, 0, 0])).is_err());
    }
    assert_eq!(count, 17);
    Ok(())
}

#[test]
fn mic_and_speaker_curves_use_independent_v4_banks() {
    for pid in [0x592, 0x593] {
        let m = model(pid).unwrap();
        for kind in [1, 2] {
            let get = packet([3, 24, 128, 1, kind, 0]);
            let sent = m.eq_frame(&get, 2).unwrap();
            assert_eq!(sent[2], 96);
            assert_eq!(sent[9..12], [1, kind, 0]);
            for index in [0, 1, 2, 3, 31, 32, 33, 34, 35] {
                let mut set = packet([4, 24, 0, 1, kind, 0]);
                set[11] = index;
                assert_eq!(
                    m.eq_frame(&set, 5).is_ok(),
                    kind == 1 && index <= 3 || kind == 2 && index >= 32
                );
            }
        }
    }
}

#[test]
fn speaker_microphone_presence_is_separate_from_headphones_and_aux() {
    let p = packet([5, 24, 147, 0, 0, 0]);
    for pid in [0x5ab, 0x5ad] {
        let model = model(pid).unwrap();
        let (cmd, value) = model.parse(&p).unwrap();
        let sent = model.frame(cmd, value, 4);
        assert_eq!(sent[6..12], [5, 24, 147, 0, 0, 0]);
        for (len, state, want) in [
            (5, 0, Some(2)),
            (6, 0, Some(0)),
            (6, 1, Some(1)),
            (4, 0, None),
            (6, 3, None),
        ] {
            let mut wire = sent;
            wire[1] = 2;
            wire[6] = len;
            wire[9..15].copy_from_slice(&[1, 1, 1, 0, 0, state]);
            wire[62] = xor(&wire[3..62]);
            let decoded = model.transact(&p, |cmd, _| model.decode(cmd, &sent, &wire));
            assert_eq!(decoded.ok().map(|r| (r[5], r[8])), want.map(|x| (1, x)));
        }
        assert!(model.parse(&packet([5, 24, 19, 0, 0, 0])).is_err());
    }
    assert!(model(0x577).unwrap().parse(&p).is_err());
}

#[test]
fn lighting_handoff_interrupts_headset_level_switch_and_rollback() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let m = model(0x568).unwrap();
    // Revoke during the radio check, after the switch, or on a failed
    // brightness SET which would normally restore the previous switch.
    for after in 0..=2 {
        let blocked = Arc::<AtomicBool>::default();
        let mut on = 0;
        let mut writes = 0;
        let result = crate::catalog::scenes::with_management(&blocked, || {
            m.transact(&packet([3, 15, 4, 1, 0, 100]), |cmd, v| {
                if v.is_some() {
                    writes += 1;
                }
                if writes == after {
                    blocked.store(true, Ordering::Release);
                }
                match (cmd, v) {
                    (Connected, None) => Ok(1),
                    (ChromaEnabled, Some(n)) => {
                        on = n;
                        Ok(0)
                    }
                    (ChromaEnabled, None) => Ok(on),
                    (Brightness, None) => Ok(1),
                    (Brightness, Some(_)) => bail!("Level rejected"),
                    _ => panic!("Unexpected headset operation"),
                }
            })
        });
        assert!(result.is_err());
        assert_eq!(writes, after);
        assert_eq!(on, u16::from(after > 0));
    }
}

#[test]
fn lighting_handoff_during_a_radio_check_blocks_effects_and_keeps_reads_available() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    for (op, effect) in [(2, 8), (0x82, 0)] {
        let blocked = Arc::<AtomicBool>::default();
        let mut writes = 0;
        let result = crate::catalog::scenes::with_management(&blocked, || {
            model(0x568)
                .unwrap()
                .transact(&packet([1, 15, op, effect, 0, 0]), |cmd, v| {
                    if cmd == Connected {
                        blocked.store(true, Ordering::Release);
                        return Ok(1);
                    }
                    assert_eq!(cmd, ChromaEffect);
                    writes += usize::from(v.is_some());
                    Ok(8)
                })
        });
        assert_eq!(writes, 0);
        assert!(blocked.load(Ordering::Acquire));
        if op == 2 {
            assert!(result.is_err());
        } else {
            assert_eq!(result?[8], 8);
        }
    }
    Ok(())
}

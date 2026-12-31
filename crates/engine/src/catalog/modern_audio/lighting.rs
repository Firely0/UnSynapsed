//! Kraken V4 Pro. Effects and pixels need the OLED hub 0568, while
//! Force Chroma can address the headset over either USB route. Synapse 1383, chunk 6640
//! (AudioBillieT1), uses class 00 for local mode, protocolAudio 40/C0
//! for the headset effect and class 0F without an ACK for each RGB row.
//! The 1384 lighting manifest describes one row of nine LEDs on interface 4.
//! <https://github.com/RGBLizard/razer-kraken-v4-pro-linux/blob/main/docs/PROTOCOL.md#6-lighting-cap--hw>
//! <https://github.com/RGBLizard/razer-kraken-v4-pro-linux/blob/main/captures/D-lighting.cmds.txt>
use super::*;

pub(super) fn class_reply(sent: &Frame, wire: &Frame) -> Result<u16> {
    ensure!(
        wire[3..6] == [0; 3]
            && wire[7..10] == sent[7..10]
            && wire[63] == 0
            && wire[62] == xor(&wire[..62]),
        "Invalid lighting checksum or length"
    );
    match (sent[8], wire[6], wire[10]) {
        (0x84, 2, mode @ (0 | 3)) => Ok(mode.into()),
        // Force Chroma is independent of the 43/C3 lights-on switch.
        // The class reader returns the first data byte after a 12-byte
        // header. Do not interpret zero padding on a short reply as Windows.
        (0x90, 4, _) if wire[12] <= 1 => Ok(wire[12].into()),
        (4 | 0x10, 1, _) => Ok(0),
        (4 | 0x10, 2, v) if v == sent[10] => Ok(0),
        _ => bail!("Unexpected audio acknowledgement"),
    }
}

fn row(pid: u16, p: &[u8; 90]) -> Result<Frame> {
    ensure!(
        pid == oled::RECEIVER
            && p[..13] == [0, 31, 0, 0, 0, 32, 15, 3, 0, 0, 0, 0, 8]
            && p[40..88].iter().all(|&v| v == 0)
            && p[88] == xor(&p[2..88])
            && p[89] == 0,
        "Invalid RGB row"
    );
    let mut wire = [0; 64];
    wire[..10].copy_from_slice(&[2, 0, 96, 0, 0, 0, 33, 15, 3, 128]);
    wire[10..42].copy_from_slice(&p[8..40]);
    wire[62] = xor(&wire[..62]);
    Ok(wire)
}

// The model-specific rzDevice40 senders (1439/1540, 1453/3487,
// 1465/6917) put the actual length in both fields for a variable-size 0F
// write. Earlier shared senders left the command maximum at byte 6.
// Never copy 80 bytes of logical GET capacity into a 64-byte report.
fn direct_report(model: Model, p: &[u8; 90], seq: u8) -> Result<Frame> {
    ensure!(
        matches!(model.kind, Kind::Chroma | Kind::Jolie)
            && !model.receiver
            && (1..=31).contains(&seq)
            && crate::catalog::scenes::wired::allowed(model.pid, p),
        "Invalid lighting setting"
    );
    let mut sent = [0; 64];
    sent[0] = model.report_id();
    sent[2] = if model.kind == Kind::Jolie {
        96 | seq
    } else {
        seq
    };
    let n = if p[7] < 128 { usize::from(p[5]) } else { 2 };
    sent[6..9 + n].copy_from_slice(&p[5..8 + n]);
    if matches!(p[6..8], [15, 2 | 3]) {
        sent[4] = p[5];
    }
    sent[62] = xor(&sent[3..62]);
    Ok(sent)
}

fn direct_reply(p: &[u8; 90], sent: &Frame, wire: &Frame) -> Result<[u8; 90]> {
    ensure!(
        wire[..6] == [sent[0], 2, sent[2], 0, 0, 0]
            && wire[7..9] == sent[7..9]
            && wire[6] <= 53
            && wire[62] == xor(&wire[3..62])
            && wire[63] == 0,
        "Unexpected lighting response"
    );
    let n = usize::from(wire[6]);
    let data = &wire[9..9 + n];
    ensure!(
        p[7] >= 128 || data.is_empty() || data == &p[8..8 + usize::from(p[5])],
        "Unexpected audio acknowledgement"
    );
    let mut reply = [0; 90];
    reply[0] = 2;
    reply[1] = p[1];
    reply[5..8 + n].copy_from_slice(&wire[6..9 + n]);
    reply[88] = xor(&reply[2..88]);
    Ok(reply)
}

impl Headset {
    pub(super) fn wired_lighting(&mut self, packet: &[u8; 90]) -> Result<()> {
        self.seq = self.seq % 31 + 1;
        let sent = direct_report(self.model, packet, self.seq)?;
        if packet[6..8] == [15, 3] {
            // A row has no feature reply. Reading one can return a stale
            // selector acknowledgement and poison the next status check.
            crate::catalog::scenes::require_device_management(self.model.pid)?;
            #[cfg(target_os = "macos")]
            match &self.device {
                Device::Feature(device) => device.send(&sent)?,
                _ => bail!("Wrong USB audio model"),
            }
            #[cfg(not(target_os = "macos"))]
            self.device.send_feature_report(&sent)?;
        } else {
            let wire = self.transfer_checked(&sent, packet[7] < 128)?;
            self.reply = Some(direct_reply(packet, &sent, &wire)?);
        }
        Ok(())
    }

    pub(super) fn send_row(&mut self, packet: &[u8; 90]) -> Result<()> {
        let wire = row(self.model.pid, packet)?;
        ensure!(
            self.exchange(Request::Connected, None)? == 1,
            "Headset not connected"
        );
        // A frame has no interrupt acknowledgement. In particular, don't
        // leave a synthetic reply queued ahead of the next checked read.
        thread::sleep(Duration::from_millis(10));
        crate::catalog::scenes::require_management()?;
        #[cfg(target_os = "macos")]
        let Device::Interrupt(device) = &self.device else {
            bail!("Wrong USB audio model")
        };
        #[cfg(not(target_os = "macos"))]
        let device = &self.device;
        ensure!(
            device.write(&wire)? == wire.len(),
            "Incomplete audio output"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Link;

    fn packet(fields: [u8; 4]) -> [u8; 90] {
        let mut p = [0; 90];
        p[1] = 31;
        p[5..9].copy_from_slice(&fields);
        p[88] = xor(&p[2..88]);
        p
    }

    #[test]
    fn direct_headset_reports_preserve_both_lengths_and_reject_unverified_writes() -> Result<()> {
        for pid in [0x059f, 0x05b9] {
            let m = model(pid).unwrap();
            assert_eq!(m.interface, if pid == 0x059f { 0 } else { 3 });
            for (cmd, lengths) in [
                (&[2, 0, 0x84][..], (0, 2)),
                (&[2, 0, 4, 3, 0], (0, 2)),
                (&[80, 15, 0x80], (0, 80)),
                (&[80, 15, 0x81, 4], (0, 80)),
                (&[80, 15, 0x82, 0, 0], (0, 80)),
                (&[6, 15, 2, 0, 0, 8, 0, 0, 0], (6, 6)),
                (&[8, 15, 3, 0, 0, 0, 0, 0, 11, 127, 208], (8, 8)),
                (&[6, 15, 2, 0, 0, 3, 0, 0, 0], (6, 6)),
                (&[2, 0, 4, 0, 0], (0, 2)),
            ] {
                let mut p = [0; 90];
                p[1] = 31;
                p[5..5 + cmd.len()].copy_from_slice(cmd);
                p[88] = xor(&p[2..88]);
                let sent = direct_report(m, &p, 12)?;
                assert_eq!(sent[..7], [2, 0, 12, 0, lengths.0, 0, lengths.1]);
                assert_eq!(&sent[7..6 + cmd.len()], &cmd[1..]);
                assert_eq!(sent[62], xor(&sent[3..62]));
                assert_eq!(sent[63], 0);
                assert!(direct_report(m, &p, 0).is_err());
                for wrong in [0x0567, 0x0568, 0x056b, 0x05ab] {
                    assert!(direct_report(model(wrong).unwrap(), &p, 12).is_err());
                }
                if p[7] == 0x82 {
                    let mut wire = sent;
                    wire[1] = 2;
                    wire[6] = 6;
                    wire[11] = 3;
                    wire[62] = xor(&wire[3..62]);
                    let reply = direct_reply(&p, &sent, &wire)?;
                    assert_eq!(reply[..14], [2, 31, 0, 0, 0, 6, 15, 0x82, 0, 0, 3, 0, 0, 0]);
                    assert!(crate::link::valid_checksum(&reply));
                    for index in [0, 1, 2, 3, 4, 7, 8, 62, 63] {
                        wire[index] ^= 1;
                        assert!(direct_reply(&p, &sent, &wire).is_err());
                        wire[index] ^= 1;
                    }
                }
                if p[6] == 15 && p[7] < 128 {
                    for i in [8, 9, 11, 12, 16] {
                        let mut bad = p;
                        bad[i] = 1;
                        bad[88] = xor(&bad[2..88]);
                        assert!(direct_report(m, &bad, 12).is_err());
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn mako_x_requires_report_seven_the_audio_target_and_all_ten_pixels() -> Result<()> {
        let m = model(0x05ad).unwrap();
        assert_eq!(m.interface, 0);
        let mut p = packet([35, 15, 3, 0]);
        p[12] = 9;
        for (i, v) in p[13..43].iter_mut().enumerate() {
            *v = i as u8 + 1;
        }
        p[88] = xor(&p[2..88]);
        let sent = direct_report(m, &p, 31)?;
        assert_eq!(sent[..14], [7, 0, 127, 0, 35, 0, 35, 15, 3, 0, 0, 0, 0, 9]);
        assert_eq!(sent[14..44], p[13..43]);
        assert_eq!(sent[44..62], [0; 18]);
        assert_eq!(sent[62], xor(&sent[3..62]));
        assert_eq!(sent[63], 0);
        for i in [0, 1, 5, 6, 7, 8, 9, 10, 11, 12, 43, 87, 88, 89] {
            let mut bad = p;
            bad[i] ^= 1;
            if i != 88 {
                bad[88] = xor(&bad[2..88]);
            }
            assert!(direct_report(m, &bad, 1).is_err());
        }
        let power = packet([0, 7, 0x9a, 0]);
        let pd = direct_report(m, &power, 1)?;
        assert_eq!(pd[..9], [7, 0, 97, 0, 0, 0, 0, 7, 0x9a]);
        assert!(direct_report(m, &packet([0, 7, 0x1a, 0]), 1).is_err());
        assert!(direct_report(m, &packet([8, 15, 3, 0]), 1).is_err());
        for wrong in [0x0568, 0x059f, 0x05ab, 0x05b9] {
            assert!(direct_report(model(wrong).unwrap(), &p, 1).is_err());
            assert!(direct_report(model(wrong).unwrap(), &power, 1).is_err());
        }
        Ok(())
    }

    #[test]
    fn kraken_mode_is_local_and_effect_is_forwarded_only_on_the_hub() -> Result<()> {
        let hub = model(oled::RECEIVER).unwrap();
        for (cmd, header) in [
            ([1, 0, 0x84, 0], [1, 0, 0x84, 0, 0, 0, 0, 0]),
            ([1, 0, 4, 3], [2, 0, 4, 0, 3, 0, 0, 0]),
            ([1, 0, 4, 0], [2, 0, 4, 0, 0, 0, 0, 0]),
            ([1, 15, 0x82, 0], [4, 0, 0, 128, 0x40, 0, 0, 0]),
            ([1, 15, 2, 8], [5, 0, 0, 128, 0xc0, 0, 1, 8]),
        ] {
            let p = packet(cmd);
            let (request, value) = hub.parse(&p)?;
            let sent = hub.frame(request, value, 1);
            assert_eq!(sent[..6], [2, 0, 96, 0, 0, 0]);
            assert_eq!(sent[6..14], header);
            assert_eq!(sent[62], xor(&sent[..62]));
            for pid in [0x567, 0x56b, 0x56c, 0x577, 0xa55] {
                assert!(model(pid).unwrap().parse(&p).is_err());
            }
            assert!(
                hub.transact(&p, |request, _| {
                    assert_eq!(request, Request::Connected);
                    Ok(0)
                })
                .is_err()
            );
        }
        for cmd in [
            [1, 0, 4, 1],
            [1, 0, 4, 4],
            [1, 0, 4, 5],
            [1, 15, 2, 9],
            [1, 15, 0x82, 8],
        ] {
            assert!(hub.parse(&packet(cmd)).is_err());
        }
        Ok(())
    }

    #[test]
    fn owner_queries_use_the_headsets_protocol_and_never_toggle_brightness() -> Result<()> {
        let get = packet([1, 15, 0x90, 0]);
        let put = packet([1, 15, 0x10, 1]);
        for pid in [0x567, 0x568, 0x59f] {
            let m = model(pid).unwrap();
            assert_eq!(m.parse(&get)?, (Request::ForceChroma, None));
            assert_eq!(m.parse(&put)?, (Request::ForceChroma, Some(1)));
            for bad in [[1, 15, 0x10, 2], [1, 15, 0x90, 1], [2, 15, 0x10, 0]] {
                assert!(m.parse(&packet(bad)).is_err());
            }
            let out = m.frame(Request::ForceChroma, Some(1), 7);
            let sent = m.frame(Request::ForceChroma, None, 7);
            let mut reply = sent;
            reply[1] = 2;
            let v4 = pid == 0x59f;
            let start = if v4 { 3 } else { 0 };
            let state = if v4 { 9 } else { 12 };
            if v4 {
                assert_eq!(sent[6..10], [1, 15, 0x90, 0]);
                assert_eq!(out[6..10], [1, 15, 0x10, 1]);
            } else {
                let target = if pid == 0x568 { 128 } else { 0 };
                assert_eq!(sent[6..11], [1, 15, 0x90, target, 0]);
                assert_eq!(out[6..11], [2, 15, 0x10, target, 1]);
                reply[6] = 4;
            }
            for frame in [sent, out] {
                assert_eq!(frame[62], xor(&frame[start..62]));
            }
            for value in [0, 1] {
                reply[state] = value;
                reply[62] = xor(&reply[start..62]);
                assert_eq!(
                    m.decode(Request::ForceChroma, &sent, &reply)?,
                    u16::from(value)
                );
            }
            for (index, value) in [(6, 0), (8, 0x84), (state, 2), (7, 0), (2, 3)] {
                let mut bad = reply;
                bad[index] = value;
                bad[62] = xor(&bad[start..62]);
                assert!(m.decode(Request::ForceChroma, &sent, &bad).is_err());
            }
            reply[62] ^= 1;
            assert!(m.decode(Request::ForceChroma, &sent, &reply).is_err());
        }
        for pid in [0x56b, 0x56c, 0x574, 0x587, 0x588, 0x5b9] {
            let m = model(pid).unwrap();
            assert!(m.parse(&get).is_err());
            assert!(m.parse(&put).is_err());
        }
        model(0x568)
            .unwrap()
            .transact(&put, |cmd, value| {
                assert_eq!((cmd, value), (Request::Connected, None));
                Ok(0)
            })
            .unwrap_err();
        Ok(())
    }

    #[test]
    fn kraken_mode_reply_checks_the_outer_command_and_full_wire_checksum() -> Result<()> {
        let hub = model(oled::RECEIVER).unwrap();
        let sent = hub.frame(Request::ChromaMode, None, 1);
        let mut reply = sent;
        reply[1] = 2;
        reply[6] = 2;
        reply[10] = 3;
        reply[62] = xor(&reply[..62]);
        let event = hub.frame(Request::Battery, None, 1);
        let mut queue = [event, reply].into_iter();
        let actual = hub.interrupt_reply(&sent, |buf, _| {
            *buf = queue.next().unwrap();
            Ok(64)
        })?;
        assert_eq!(hub.decode(Request::ChromaMode, &sent, &actual)?, 3);
        for i in [0, 1, 2, 5, 6, 7, 8, 9, 10, 62, 63] {
            let mut bad = reply;
            bad[i] = 0xff;
            if i != 62 {
                bad[62] = xor(&bad[..62]);
            }
            assert!(hub.decode(Request::ChromaMode, &sent, &bad).is_err());
        }
        Ok(())
    }

    #[test]
    fn kraken_row_is_a_single_unacknowledged_nine_pixel_output() -> Result<()> {
        struct Sink;
        impl Transport for Sink {
            fn send(&mut self, p: &[u8; 90]) -> Result<()> {
                let wire = row(oled::RECEIVER, p)?;
                assert_eq!(
                    wire[..15],
                    [2, 0, 96, 0, 0, 0, 33, 15, 3, 128, 0, 0, 0, 0, 8]
                );
                assert_eq!(wire[15..42], [255, 0, 0].repeat(9));
                assert_eq!(wire[42..62], [0; 20]);
                assert_eq!(wire[62], 2 ^ 96 ^ 33 ^ 15 ^ 3 ^ 128 ^ 8 ^ 255);
                assert!(row(0x567, p).is_err());
                for i in [1, 5, 6, 7, 8, 9, 10, 11, 12, 40, 87, 88, 89] {
                    let mut bad = *p;
                    bad[i] ^= 1;
                    if i != 88 {
                        bad[88] = xor(&bad[2..88]);
                    }
                    assert!(row(oled::RECEIVER, &bad).is_err());
                }
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                panic!("a pixel frame must not consume an interrupt report")
            }
        }
        Link {
            pid: oled::RECEIVER,
            io: Box::new(Sink),
        }
        .lighting_row(31, 0, &[255, 0, 0].repeat(9))
    }
}

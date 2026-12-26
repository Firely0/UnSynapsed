//! The Pro headset wraps the haptic controller in its own audio envelope.
//! This selector space is separate from microphone and playback EQ.
use super::{Frame, Kind, Model, xor};
use anyhow::{Result, bail, ensure};

impl Model {
    pub(super) fn haptic_frame(self, p: &[u8; 90], seq: u8) -> Result<Frame> {
        ensure!(
            (self.kind == Kind::BilliePro || self.pid == 0x59f)
                && p[..5] == [0, 31, 0, 0, 0]
                && p[6] == 22
                && p[10..88].iter().all(|&v| v == 0),
            "Invalid haptic controller"
        );
        let mut out = [0; 64];
        out[0] = self.report_id();
        if self.pid == 0x59f {
            ensure!(
                matches!(
                    p[5..10],
                    [0, 22, 164 | 165, 0, 0]
                        | [1, 22, 36, 1..=4, 0]
                        | [2, 22, 37, 0, 0]
                        | [2, 22, 37, 1, 1..=6]
                ) && (1..=31).contains(&seq),
                "Invalid V4 X haptic command"
            );
            out[2] = seq;
            out[6..11].copy_from_slice(&p[5..10]);
            out[62] = xor(&out[3..62]);
            return Ok(out);
        }
        out[2] = 96;
        out[6..10].copy_from_slice(&[37, 22, 95, if self.receiver { 128 } else { 0 }]);
        let mut put = |payload: &[u8]| out[10..10 + payload.len()].copy_from_slice(payload);
        match p[5..10] {
            [0, 22, 165, 0, 0] => put(&[139, 0]),
            [2, 22, 37, 0, 0] => put(&[138, 1, 0, 0]),
            [2, 22, 37, 1, value @ 1..=6] => put(&[138, 1, 1, value]),
            [0, 22, 164, 0, 0] => put(&[140, 164]),
            [1, 22, 36, v @ 1..=4, 0] => put(&[140, 36, v]),
            [0, 22, 163, 0, 0] => put(&[140, 163]),
            [1, 22, 35, v @ 20..=200, 0] => put(&[140, 35, 1, 0, v]),
            // Synapse Billie T1, get/setHapticsPerceptionVolume. The set
            // addresses the headset (body part 216). Both GETs repeat the selector.
            [0, 22, 137, 0, 0] => put(&[140, 137, 140, 137, 1]),
            [1, 22, 9, pct, 0] if crate::catalog::vibration::GAIN.contains(&pct) => {
                put(&[140, 9, 1, 0, 216, 0, pct])
            }
            // The published band query repeats the selector in its arguments.
            [0, 22, 140, 0, 0] => put(&[140, 140, 140, 140, 1]),
            [1, 22, 12, v @ 0..=100, 0] => put(&[140, 12, 1, 1, 0, v]),
            _ => bail!("Invalid haptic request"),
        }
        // Billie T1 wraps a 36-byte haptic command starting at byte 10.
        // Its final byte is the sum check. The ordinary audio XOR is unused.
        out[45] = out[10..36].iter().fold(0u8, |c, b| c.wrapping_sub(*b));
        Ok(out)
    }

    pub(super) fn haptic_reply(self, p: &[u8; 90], sent: &Frame, wire: &Frame) -> Result<[u8; 90]> {
        if self.pid == 0x59f {
            ensure!(
                wire[..6] == [self.report_id(), 2, sent[2], 0, 0, 0]
                    && wire[7..9] == sent[7..9]
                    && wire[6] <= 2
                    && wire[62] == xor(&wire[3..62]),
                "Mismatched V4 X reply"
            );
            let args = &wire[9..9 + usize::from(wire[6])];
            ensure!(
                match p[7] {
                    165 => matches!(args, [0, 0] | [1, 1..=6]),
                    164 => matches!(args, [1..=4]),
                    36 | 37 => args.is_empty() || args == &sent[9..9 + usize::from(sent[6])],
                    _ => false,
                },
                "Invalid V4 X haptic response"
            );
            let mut reply = *p;
            reply[0] = 2;
            reply[5] = wire[6];
            reply[8..8 + args.len()].copy_from_slice(args);
            reply[88] = xor(&reply[2..88]);
            return Ok(reply);
        }
        // Several controls (and dial notifications) share 8c. The
        // response moves the requested subcommand from byte 11 to 12.
        // RGBLizard/razer-kraken-v4-pro-linux, docs/PROTOCOL.md §5.
        ensure!(
            wire[..6] == [self.report_id(), 2, 96, 0, 0, 0]
                && wire[6..11] == sent[6..11]
                && wire[11] == 1
                && (sent[10] != 0x8c || wire[12] == sent[11]),
            "Haptic command was not confirmed"
        );
        let mut reply = *p;
        reply[0] = 2;
        if p[7] >= 128 {
            let data = match p[7] {
                165 if matches!(&wire[13..15], [0, 0] | [1, 1..=6]) => &wire[13..15],
                164 if (1..=4).contains(&wire[13]) => &wire[13..14],
                163 if wire[14] == 0 && (20..=200).contains(&wire[15]) => &wire[15..16],
                137 if wire[14..17] == [0, 216, 0]
                    && crate::catalog::vibration::GAIN.contains(&wire[17]) =>
                {
                    &wire[17..18]
                }
                // Only a matched 8C/89 can report these five parameters.
                // An unknown region or gain must never authorize a write.
                137 => bail!("Unexpected haptic response (8C/89 {:02X?})", &wire[13..18]),
                140 if wire[14] == 1 && wire[15] == 0 && wire[16] <= 100 => &wire[16..17],
                _ => bail!("Unexpected haptic response"),
            };
            reply[5] = data.len() as u8;
            reply[8..8 + data.len()].copy_from_slice(data);
        } else {
            ensure!(wire[13] == 0, "Headset rejected the command");
        }
        reply[88] = xor(&reply[2..88]);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::super::model;
    #[test]
    fn billie_audio_gain_uses_headset_perception_volume_and_checks_the_region() {
        let mut p = [0; 90];
        p[1] = 31;
        for (pid, route) in [(0x567, 0), (0x568, 128)] {
            let m = model(pid).unwrap();
            p[5..10].copy_from_slice(&[0, 22, 137, 0, 0]);
            let sent = m.haptic_frame(&p, 1).unwrap();
            assert_eq!(sent[9..15], [route, 140, 137, 140, 137, 1]);
            let mut wire = sent;
            wire[1] = 2;
            wire[11] = 1;
            wire[12] = sent[11];
            wire[13..18].copy_from_slice(&[1, 0, 216, 0, 67]);
            assert_eq!(m.haptic_reply(&p, &sent, &wire).unwrap()[8], 67);
            for i in [6, 7, 8, 9, 12, 14, 15, 16, 17] {
                let mut bad = wire;
                bad[i] = 255;
                let error = m.haptic_reply(&p, &sent, &bad).unwrap_err().to_string();
                assert_eq!(error.contains("8C/89"), i >= 14);
            }
            wire[17] = 19;
            wire[18..].fill(0xaa);
            assert_eq!(
                m.haptic_reply(&p, &sent, &wire).unwrap_err().to_string(),
                "Unexpected haptic response (8C/89 [01, 00, D8, 00, 13])"
            );
            for &pct in &crate::catalog::vibration::GAIN {
                p[5..10].copy_from_slice(&[1, 22, 9, pct, 0]);
                let sent = m.haptic_frame(&p, 1).unwrap();
                assert_eq!(sent[9..17], [route, 140, 9, 1, 0, 216, 0, pct]);
                assert_eq!(sent[10..].iter().copied().fold(0, u8::wrapping_add), 0);
                assert!(model(0x59f).unwrap().haptic_frame(&p, 1).is_err());
            }
            p[8] = 101;
            assert!(m.haptic_frame(&p, 1).is_err());
        }
    }
    #[test]
    fn intensity_and_perception_volume_match_the_synapse_startup_capture() -> anyhow::Result<()> {
        // RGBLizard/razer-kraken-v4-pro-linux, A-synapse-startup.hid-out.tsv.
        let hub = model(0x568).unwrap();
        for (request, args, sum) in [
            ([2, 22, 37, 1, 1], [0x8a, 1, 1, 1, 0, 0, 0], 0x73),
            ([2, 22, 37, 0, 0], [0x8a, 1, 0, 0, 0, 0, 0], 0x75),
            ([1, 22, 9, 67, 0], [0x8c, 9, 1, 0, 216, 0, 67], 0x4f),
        ] {
            let mut p = [0; 90];
            p[1] = 31;
            p[5..10].copy_from_slice(&request);
            let mut expected = [0; 64];
            expected[..10].copy_from_slice(&[2, 0, 96, 0, 0, 0, 37, 22, 95, 128]);
            expected[10..17].copy_from_slice(&args);
            expected[45] = sum;
            assert_eq!(hub.haptic_frame(&p, 1)?, expected);
        }
        Ok(())
    }

    #[test]
    fn hub_gain_reads_ignore_the_profile_knob_even_after_a_successful_read() -> anyhow::Result<()> {
        // F-knob.in.txt shows profile events under the same 8C / role 1
        // header as a perception-volume reply (subcommand 89).
        let hub = model(0x568).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[5..8].copy_from_slice(&[0, 22, 137]);
        let sent = hub.haptic_frame(&p, 1)?;
        let mut profile = [0; 64];
        profile[..14].copy_from_slice(&[2, 2, 96, 0, 0, 0, 37, 22, 95, 128, 140, 1, 164, 2]);
        let mut reply = profile;
        reply[12..18].copy_from_slice(&[137, 1, 0, 216, 0, 100]);
        for gain in [100, 67] {
            reply[17] = gain;
            let mut queue = [profile, reply].into_iter();
            let wire = hub.interrupt_reply(&sent, |wire, _| {
                *wire = queue.next().unwrap();
                Ok(64)
            })?;
            assert_eq!(hub.haptic_reply(&p, &sent, &wire)?[8], gain);
        }
        Ok(())
    }

    #[test]
    fn knob_events_cannot_confirm_a_haptic_write() -> anyhow::Result<()> {
        let hub = model(0x568).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[5..9].copy_from_slice(&[1, 22, 36, 2]);
        let sent = hub.haptic_frame(&p, 1)?;
        let mut ack = sent;
        ack[11..14].copy_from_slice(&[1, 36, 0]);
        ack[1] = 2;
        let mut event = ack;
        event[12..14].copy_from_slice(&[164, 2]);
        assert!(hub.haptic_reply(&p, &sent, &event).is_err());
        let mut queue = [event, ack].into_iter();
        let response = hub.interrupt_reply(&sent, |wire, _| {
            *wire = queue.next().unwrap();
            Ok(64)
        })?;
        assert_eq!(response, ack);
        hub.haptic_reply(&p, &sent, &response)?;
        ack[13] = 255;
        assert!(hub.haptic_reply(&p, &sent, &ack).is_err());
        Ok(())
    }
    #[test]
    fn v4x_haptics_use_sequence_and_checksum_without_a_band_command() {
        let m = model(0x59f).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[6..8].copy_from_slice(&[22, 164]);
        let sent = m.haptic_frame(&p, 26).unwrap();
        assert_eq!(sent[..9], [2, 0, 26, 0, 0, 0, 0, 22, 164]);
        let mut wire = sent;
        wire[1] = 2;
        wire[6] = 1;
        wire[9] = 3;
        wire[62] = super::xor(&wire[3..62]);
        assert_eq!(m.haptic_reply(&p, &sent, &wire).unwrap()[8], 3);
        wire[2] = 27;
        assert!(m.haptic_reply(&p, &sent, &wire).is_err());
        p[5..9].copy_from_slice(&[1, 22, 12, 75]);
        assert!(m.haptic_frame(&p, 1).is_err());
        assert!(model(0x5b9).unwrap().haptic_frame(&p, 1).is_err());
    }
    #[test]
    fn band_limits_receiver_and_headers_are_checked() {
        let mut p = [0; 90];
        p[1] = 31;
        p[6] = 22;
        for (pid, route) in [(0x567, 0), (0x568, 128)] {
            let m = model(pid).unwrap();
            for (op, len, arg, cmd) in [
                (165, 0, [0, 0], [139, 0, 0, 0, 0, 0]),
                (37, 2, [1, 6], [138, 1, 1, 6, 0, 0]),
                (37, 2, [0, 0], [138, 1, 0, 0, 0, 0]),
                (36, 1, [4, 0], [140, 36, 4, 0, 0, 0]),
                (35, 1, [199, 0], [140, 35, 1, 0, 199, 0]),
                (12, 1, [73, 0], [140, 12, 1, 1, 0, 73]),
                (140, 0, [0, 0], [140, 140, 140, 140, 1, 0]),
            ] {
                p[5..10].copy_from_slice(&[len, 22, op, arg[0], arg[1]]);
                let wire = m.haptic_frame(&p, 1).unwrap();
                assert_eq!(&wire[..10], &[2, 0, 96, 0, 0, 0, 37, 22, 95, route]);
                assert_eq!(&wire[10..16], &cmd);
                assert_eq!(wire[10..].iter().copied().fold(0u8, u8::wrapping_add), 0);
                assert!(model(0x56b).unwrap().haptic_frame(&p, 1).is_err());
            }
            let mut wire = m.haptic_frame(&p, 1).unwrap();
            let sent = wire;
            wire[1] = 2;
            wire[11] = 1;
            wire[14..17].copy_from_slice(&[1, 0, 82]);
            assert_eq!(m.haptic_reply(&p, &sent, &wire).unwrap()[8], 82);
            for index in [0, 1, 2, 10, 11, 14, 15, 16] {
                let mut bad = wire;
                bad[index] = 255;
                assert!(m.haptic_reply(&p, &sent, &bad).is_err());
            }
            for b in [
                [2, 22, 37, 0, 4],
                [1, 22, 12, 101, 0],
                [1, 22, 35, 19, 0],
                [1, 22, 36, 5, 0],
            ] {
                p[5..10].copy_from_slice(&b);
                assert!(m.haptic_frame(&p, 1).is_err());
            }
        }
    }
}

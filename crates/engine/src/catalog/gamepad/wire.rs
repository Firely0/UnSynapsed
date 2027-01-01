//! Sage and SagePC add a HID report ID to a standard 90-byte request.
//! Transaction IDs run from 0 through 30 and are outside the checksum.
use super::{Layout, layout};
use crate::link::Transport;
#[cfg(not(target_os = "macos"))]
use anyhow::Context;
use anyhow::{Result, ensure};
use std::{thread, time::Duration};

struct Feature {
    route: Layout,
    tx: u8,
    delay: Duration,
    #[cfg(target_os = "macos")]
    device: crate::mac::Audio,
    #[cfg(not(target_os = "macos"))]
    device: hidapi::HidDevice,
}

pub(in crate::catalog) fn open(pid: u16, route: Layout) -> Result<Box<dyn Transport>> {
    ensure!(layout(pid) == Some(route), "Wrong controller interface");
    #[cfg(target_os = "macos")]
    let device = crate::mac::Audio::open(pid, route.interface)?;
    #[cfg(not(target_os = "macos"))]
    let device = {
        let api = crate::catalog::units::usb_hid_api()?;
        let mut found = api
            .device_list()
            .filter(|d| crate::catalog::units::hid(d))
            .filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == pid
                    && d.interface_number() == route.interface
                    && matches!(d.bus_type(), hidapi::BusType::Usb)
            });
        let d = found.next().context("Missing USB controller interface")?;
        ensure!(
            found.all(|other| cfg!(target_os = "linux") && d.path() == other.path()),
            "Ambiguous USB controller interface"
        );
        crate::catalog::units::open_usb_hid(d, &api)
            .context("Cannot open USB controller interface")?
    };
    Ok(Box::new(Feature {
        route,
        tx: 30,
        delay: Duration::from_millis(if route.report == 10 { 30 } else { 10 }),
        device,
    }))
}

pub(super) fn encode(route: Layout, tx: u8, packet: &[u8; 90]) -> Result<[u8; 91]> {
    // Only the live profile list authorizes a preset. This wire-level
    // bound also rejects malformed reports outside the product layout.
    let spec = crate::catalog::onboard::MODELS[&route.model];
    let slot = (1..=spec.slots.max(1)).contains(&packet[8]);
    let allowed = match packet[5..8] {
        // The Kitsune's SagePC interface wraps the same owner read
        // and write as rzDevice25. Never address an onboard slot here.
        [1, 15, op @ (0x10 | 0x90)] => {
            cfg!(any(windows, test))
                && route.model == 0x1013
                && packet[..5] == [0; 5]
                && packet[8] <= u8::from(op == 0x10)
                && packet[9..88].iter().all(|&b| b == 0)
        }
        [_, 15, 0x80 | 0x82 | 2 | 0x84 | 4] | [1, 0, 0xd6]
            if route.model == super::lighting::PID =>
        {
            route.variant == "Main" && route.report == 4 && super::lighting::allowed(packet, slot)
        }
        [80, 15, 0x80] | [3, 15, 0x84 | 4] => {
            route.model == 0x1013
                && packet[..5] == [0; 5]
                && packet[11..88].iter().all(|&b| b == 0)
                && matches!(
                    packet[7..11],
                    [0x80, 0, 0, 0] | [0x84, 1, 5 | 10 | 11, 0] | [4, 1, 0, _]
                )
        }
        // SagePC's Studio player can temporarily replace a known Spectrum
        // setting on the live selector. Static Extended and stored effects
        // are deliberately absent, including their color-table commands.
        [80, 15, 0x81 | 0x82] | [6, 15, 2] | [26 | 80, 15, 3] => {
            route.model == 0x1013
                && packet[..5] == [0; 5]
                && packet[89] == 0
                && packet[88] == packet[2..88].iter().fold(0, |a, b| a ^ b)
                && match packet[5..14] {
                    [80, 15, 0x81, 5 | 10 | 11, ..] => packet[9..88].iter().all(|&b| b == 0),
                    [80, 15, 0x82, ..] => packet[8..88].iter().all(|&b| b == 0),
                    [6, 15, 2, 0, 0, 8, 0, 0, 0] | [6, 15, 2, 0, 0, 3, 0, 0..=2, 0] => {
                        packet[14..88].iter().all(|&b| b == 0)
                    }
                    [80, 15, 3, 0, 0, 0, 0, 24, _] => true,
                    [26, 15, 3, 0, 0, 0, 25, 31, _] => packet[34..88].iter().all(|&b| b == 0),
                    _ => false,
                }
        }
        [2, 7, 0x80 | 0x84] | [22, 0, 0x82] => route.has_battery(),
        [10, 2, 0x8c | 0x0c] => {
            route.model != 0x1013 && slot && matches!(packet[9], 16..=21 | 61) && packet[10] == 0
        }
        // Both original Sage handlers offer only "Switch to Xbox".
        // No V4 mode getter, alternative modes or trailing payload here.
        [1, 0, 0x53] if matches!(route.model, 0xa45 | 0xa4c) => {
            route.variant == "Main" && route.report == 4 && *packet == super::xbox::RETURN
        }
        [1, 0, op @ (0x53 | 0xd3)] => {
            route.variant != "Receiver"
                && matches!(route.model, 0xa74 | 0xa7c)
                && packet[8] <= if op == 0xd3 { 0 } else { 2 }
        }
        [4, 0, 0x87] => route.firmware_endpoint() && *packet == version_request(0x87),
        [4, 0, 0x93] => route.model == 0xa4c && *packet == version_request(0x93),
        [80, 5, 0x81] | [1, 5, 0x80 | 0x84] => spec.controller(),
        [1, 5, 4] => spec.controller() && slot,
        [69, 5, 0x88] | [21, 5, 0x88] => {
            spec.controller()
                && slot
                && packet[9] == 0
                && matches!((packet[5], packet[10]), (69, 0) | (21, 64))
        }
        [2, 7, 3 | 0x83] => route.variant != "Receiver" && route.has_battery(),
        [2, 0, 0x0e | 0x8e] => slot && matches!(route.model, 0xa45 | 0xa4c),
        [2, 0, 0x40 | 0xc0] => slot && !matches!(route.model, 0xa45 | 0xa4c),
        [3, 12, op @ (6 | 0x86)] => {
            route.has_motors()
                && slot
                && (5..=8).contains(&packet[9])
                && if op == 6 {
                    super::motors::GAINS.contains(&packet[10])
                } else {
                    packet[10] == 0
                }
        }
        [80, 12, 0x98] | [51, 12, 0x99 | 0x19] => {
            route.variant != "Receiver" && super::calibration::allowed(route, packet)
        }
        [2, 12, 0x17 | 0x97] => spec.controller() && slot,
        [3, 12, 0x12 | 0x92] => spec.controller() && slot && (1..=2).contains(&packet[9]),
        [3, 12, op @ (0x15 | 0x95)] | [4, 12, op @ (0x13 | 0x93 | 0x16 | 0x96)] => {
            route.has_triggers()
                && slot
                && (1..=2).contains(&packet[9])
                && match op {
                    0x15 => packet[10] <= 1,
                    0x13 => packet[10] < packet[11] && packet[11] <= 100,
                    0x16 => (1..=100).contains(&packet[10]) && packet[11] <= 1,
                    _ => packet[10..8 + usize::from(packet[5])]
                        .iter()
                        .all(|&n| n == 0),
                }
        }
        [9, 12, op @ (0x05 | 0x85)] | [3, 12, op @ (0x02 | 0x82)] => {
            route.model != 0x1013
                && slot
                && (1..=2).contains(&packet[9])
                && match op {
                    0x02 => super::CLUTCH.contains(&packet[10]),
                    0x05 => {
                        packet[10] == 0 && super::DEADZONES.contains(&packet[11]) && packet[16] <= 1
                    }
                    _ => packet[10..8 + usize::from(packet[5])]
                        .iter()
                        .all(|&v| v == 0),
                }
        }
        [2, 12, 0x1c | 0x9c] => route.model == 0x1013 && slot,
        [2, 12, op @ (0x1b | 0x9b)] => {
            slot && (op != 0x9b || packet[9] == 0)
                && super::socd_options(route.model)
                    .iter()
                    .any(|&m| m as u8 == packet[9])
        }
        _ => false,
    };
    ensure!(allowed && packet[1] == 0, "Unsupported controller request");
    let mut bytes = [0; 91];
    bytes[0] = route.report;
    bytes[1..].copy_from_slice(packet);
    bytes[2] = tx;
    Ok(bytes)
}

fn decode(report: u8, tx: u8, data: &[u8]) -> Result<[u8; 90]> {
    ensure!(
        data.len() == 91 && data[0] == report,
        "Wrong controller report"
    );
    let mut body: [u8; 90] = data[1..].try_into()?;
    ensure!(body[1] == tx, "Unrelated controller response");
    ensure!(
        body[5] <= 80 && body[88] == body[2..88].iter().fold(0, |crc, byte| crc ^ byte),
        "Corrupt controller response"
    );
    // Link checks the logical transaction, status, command and arguments.
    body[1] = 0;
    Ok(body)
}

fn version_request(op: u8) -> [u8; 90] {
    let mut packet = [0; 90];
    packet[5..8].copy_from_slice(&[4, 0, op]);
    packet[88] = 4 ^ op;
    packet
}

// 0A4C is shared with a 250 Hz receiver. Synapse identifies the receiver
// by a successful dock firmware query. Require a definite
// "unsupported" reply instead of treating any I/O failure as a cable.
// Link::request turns all negative status codes into untyped errors, so
// inspect this one read-only probe directly on the same checked transport.
pub(super) fn require_wired_v3_pro(io: &mut dyn Transport) -> Result<()> {
    let probe = version_request(0x93);
    io.send(&probe)?;
    let response = io.recv()?;
    ensure!(
        response[0] == 5 && response[1] == probe[1] && response[6..8] == probe[6..8],
        "Connect the Wolverine V3 Pro directly by USB for this operation"
    );
    Ok(())
}

impl Transport for Feature {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        self.send_observed(packet, &std::cell::Cell::default())
    }

    fn send_observed(&mut self, packet: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
        self.tx = (self.tx + 1) % 31;
        let bytes = encode(self.route, self.tx, packet)?;
        thread::sleep(self.delay);
        if packet[7] < 128 {
            crate::catalog::scenes::require_management()?;
            written.set(true);
        }
        #[cfg(target_os = "macos")]
        self.device.send(&bytes)?;
        #[cfg(not(target_os = "macos"))]
        self.device.send_feature_report(&bytes)?;
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut bytes = [0; 91];
        bytes[0] = self.route.report;
        thread::sleep(self.delay);
        #[cfg(target_os = "macos")]
        let n = self.device.recv(&mut bytes)?;
        #[cfg(not(target_os = "macos"))]
        let n = self.device.get_feature_report(&mut bytes)?;
        ensure!(n == bytes.len(), "Incomplete controller report");
        decode(self.route.report, self.tx, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kitsune_accepts_the_exact_strip_brightness_requests() {
        let route = layout(0x1013).unwrap();
        for request in [
            [80, 15, 0x80, 0, 0, 0],
            [3, 15, 0x84, 1, 10, 0],
            [3, 15, 4, 1, 0, 129],
        ] {
            let mut packet = [0; 90];
            packet[5..11].copy_from_slice(&request);
            let encoded = encode(route, 7, &packet).unwrap();
            assert_eq!(encoded[..3], [4, 0, 7]);
            assert_eq!(encoded[6..12], request);
            for other in [0xa4c, 0xa57, 0x1025, 0x1032] {
                assert!(encode(layout(other).unwrap(), 7, &packet).is_err());
            }
            for index in [1, 5, 8, 9, 11, 87] {
                let mut invalid = packet;
                invalid[index] = 2;
                assert!(encode(route, 7, &invalid).is_err());
            }
        }
    }

    #[test]
    fn only_sage_pc_wraps_the_two_exact_live_ranges_and_selectors() {
        let mut packet = [0; 90];
        let accepted = |mut p: [u8; 90]| {
            p[88] = p[2..88].iter().fold(0, |a, b| a ^ b);
            for pid in [
                0xa45, 0xa4c, 0xa57, 0xa59, 0xa5a, 0xa74, 0xa75, 0xa78, 0xa79, 0xa7c, 0xa7d,
                0x1025, 0x1027, 0x1030, 0x1032,
            ] {
                // One negative Kitsune case below selects a stored profile.
                // Only the Wolverine V3 Pro accepts that exact Spectrum edit.
                let stored = pid == 0xa4c && p[5..14] == [6, 15, 2, 1, 0, 3, 0, 0, 0];
                assert_eq!(
                    encode(layout(pid).unwrap(), 7, &p).is_ok(),
                    stored,
                    "{pid:04X} {:02X?}",
                    &p[..14]
                );
            }
            encode(layout(0x1013).unwrap(), 7, &p).is_ok()
        };
        for header in [
            [80, 15, 0x81, 10, 0, 0, 0, 0, 0],
            [80, 15, 0x82, 0, 0, 0, 0, 0, 0],
            [6, 15, 2, 0, 0, 8, 0, 0, 0],
            [6, 15, 2, 0, 0, 3, 0, 2, 0],
            [80, 15, 3, 0, 0, 0, 0, 24, 1],
            [26, 15, 3, 0, 0, 0, 25, 31, 2],
        ] {
            packet[5..14].copy_from_slice(&header);
            assert!(accepted(packet));
            for index in [0, 1, 3, 5, 8, 9, 10, 11, 12, 13, 87, 89] {
                if header[2] == 3 && (index == 13 || (index == 87 && header[0] == 80)) {
                    continue;
                }
                let mut wrong = packet;
                wrong[index] = 0xff;
                assert!(!accepted(wrong), "{header:?}, {index}");
            }
        }
        for header in [
            [6, 15, 2, 1, 0, 3, 0, 0, 0],
            [6, 15, 2, 0, 0, 3, 0, 3, 0],
            [6, 15, 2, 0, 0, 13, 0, 0, 0],
            [6, 15, 2, 0, 0, 8, 0, 1, 0],
            [80, 15, 3, 0, 0, 0, 1, 25, 0],
            [26, 15, 3, 0, 0, 0, 25, 32, 0],
            [26, 15, 3, 0, 10, 0, 25, 31, 0],
        ] {
            packet[5..14].copy_from_slice(&header);
            assert!(!accepted(packet));
        }
    }

    #[test]
    fn only_sage_pc_wraps_the_lighting_owner_report() {
        let kitsune = layout(0x1013).unwrap();
        for (op, value) in [(0x90, 0), (0x10, 0), (0x10, 1)] {
            let mut packet = [0; 90];
            packet[5..9].copy_from_slice(&[1, 15, op, value]);
            packet[88] = 1 ^ 15 ^ op ^ value;
            let bytes = encode(kitsune, 9, &packet).unwrap();
            assert_eq!(&bytes[..10], &[4, 0, 9, 0, 0, 0, 1, 15, op, value]);
            assert!(encode(layout(0xa4c).unwrap(), 9, &packet).is_err());
            for index in [8, 9, 87] {
                let mut bad = packet;
                bad[index] = 2;
                assert!(encode(kitsune, 9, &bad).is_err());
            }
        }
    }

    #[test]
    fn firmware_gets_only_accept_the_exact_read_packet_and_matching_endpoint() {
        for (pid, report, op) in [(0xa4c, 4, 0x93), (0x1013, 4, 0x87), (0xa75, 10, 0x87)] {
            let route = layout(pid).unwrap();
            let request = version_request(op);
            let wire = encode(route, 17, &request).unwrap();
            assert_eq!(&wire[..9], &[report, 0, 17, 0, 0, 0, 4, 0, op]);
            assert_eq!(wire[89], 4 ^ op);
            for index in [0, 1, 2, 3, 4, 5, 6, 8, 87, 88, 89] {
                let mut wrong = request;
                wrong[index] ^= 1;
                assert!(encode(route, 17, &wrong).is_err());
            }
            assert!(encode(route, 17, &version_request(op & 0x7f)).is_err());
        }
        for pid in [0xa59, 0xa78, 0xa79, 0x1027, 0x1032] {
            let route = layout(pid).unwrap();
            for op in [0x87, 0x93] {
                assert!(encode(route, 0, &version_request(op)).is_err());
            }
        }
        assert!(encode(layout(0xa57).unwrap(), 0, &version_request(0x93)).is_err());
    }

    #[test]
    fn preset_reports_use_the_controller_layout_on_usb_and_receiver() {
        let test = |pid, cmd: &[u8]| {
            let mut packet = [0; 90];
            packet[5..5 + cmd.len()].copy_from_slice(cmd);
            encode(layout(pid).unwrap(), 0, &packet).is_ok()
        };
        for pid in [
            0xa45, 0xa4c, 0xa57, 0xa59, 0xa5a, 0xa74, 0xa75, 0xa78, 0xa79, 0xa7c, 0xa7d, 0x1025,
            0x1027, 0x1030, 0x1032,
        ] {
            for op in [[1, 5, 0x80], [80, 5, 0x81], [1, 5, 0x84]] {
                assert!(test(pid, &op));
            }
            for slot in [0, 1, 4, 5, 255] {
                let valid = (1..=4).contains(&slot);
                for cmd in [
                    &[1, 5, 4, slot][..],
                    &[69, 5, 0x88, slot, 0, 0],
                    &[21, 5, 0x88, slot, 0, 64],
                    &[10, 2, 0x0c, slot, 16, 0],
                    &[2, 12, 0x17, slot, 1],
                ] {
                    assert_eq!(test(pid, cmd), valid);
                }
                assert!(!test(pid, &[1, 5, 2, slot]));
                assert!(!test(pid, &[1, 5, 3, slot]));
            }
            if layout(pid).unwrap().variant == "Receiver" {
                assert!(!test(pid, &[1, 0, 0x53, 1]));
                assert!(!test(pid, &[51, 12, 0x19, 1]));
            }
        }
        assert!(!test(0x1013, &[1, 5, 4, 1]));
    }

    #[test]
    fn trigger_wire_rejects_other_slots_invalid_banks_and_unsupported_connections() {
        let test = |pid, cmd: &[u8]| {
            let mut packet = [0; 90];
            packet[5..5 + cmd.len()].copy_from_slice(cmd);
            encode(layout(pid).unwrap(), 0, &packet).is_ok()
        };
        for pid in [
            0xa45, 0xa4c, 0xa57, 0xa59, 0xa74, 0xa75, 0xa78, 0xa79, 0xa7c, 0xa7d, 0x1025, 0x1027,
            0x1030, 0x1032,
        ] {
            for id in [1, 2] {
                for good in [
                    &[3, 12, 0x95, 1, id, 0][..],
                    &[3, 12, 0x15, 1, id, 1],
                    &[4, 12, 0x96, 1, id, 0, 0],
                    &[4, 12, 0x16, 1, id, 100, 0],
                    &[4, 12, 0x93, 1, id, 0, 0],
                    &[4, 12, 0x13, 1, id, 99, 100],
                ] {
                    assert!(test(pid, good));
                }
                for bad in [
                    &[3, 12, 0x95, 1, id, 1][..],
                    &[3, 12, 0x15, 1, id, 2],
                    &[4, 12, 0x96, 0, id, 0, 0],
                    &[4, 12, 0x16, 1, id, 0, 1],
                    &[4, 12, 0x16, 1, id, 45, 2],
                    &[4, 12, 0x13, 1, id, 15, 14],
                    &[4, 12, 0x13, 1, id, 40, 101],
                    &[4, 12, 0x93, 1, id, 1, 0],
                    &[4, 12, 0x13, 1, 3, 40, 91],
                ] {
                    assert!(!test(pid, bad));
                }
            }
            assert!(test(pid, &[3, 12, 0x15, 4, 2, 1]));
            assert!(!test(pid, &[3, 12, 0x15, 5, 2, 1]));
        }
        for pid in [0xa5a, 0x1013] {
            assert!(!test(pid, &[3, 12, 0x15, 1, 2, 1]));
        }
    }

    #[test]
    fn reports_preserve_checksum_and_validate_wire_id_and_counter_before_normalizing() {
        let mut packet = [0; 90];
        packet[5..10].copy_from_slice(&[2, 0, 0xc0, 1, 0]);
        packet[88] = 0xc3;
        for (pid, report) in [(0xa57, 10), (0x1013, 4), (0xa5a, 4), (0x1025, 4)] {
            let mut bytes = encode(layout(pid).unwrap(), 17, &packet).unwrap();
            assert_eq!(&bytes[..11], &[report, 0, 17, 0, 0, 0, 2, 0, 0xc0, 1, 0]);
            bytes[1] = 2;
            bytes[10] = 8;
            bytes[89] = 0xcb;
            let body = decode(report, 17, &bytes).unwrap();
            assert_eq!(&body[..10], &[2, 0, 0, 0, 0, 2, 0, 0xc0, 1, 8]);
            assert!(decode(report, 16, &bytes).is_err());
            assert!(decode(report + 1, 17, &bytes).is_err());
            assert!(decode(report, 17, &bytes[..90]).is_err());
            bytes[10] ^= 1;
            assert!(decode(report, 17, &bytes).is_err());
        }
    }

    #[test]
    fn opposite_directions_only_use_the_documented_slots_and_options() {
        let mut packet = [0; 90];
        for (pid, slot, value, allowed) in [
            (0x1013, 1, 4, true),
            (0x1025, 1, 4, false),
            (0x1025, 1, 3, true),
            (0xa74, 1, 3, false),
            (0xa74, 1, 2, true),
            (0xa78, 1, 2, true),
            (0xa79, 4, 2, true),
            (0x1027, 2, 3, true),
            (0x1032, 5, 3, false),
            (0x1013, 0, 0, false),
            (0x1013, 2, 1, false),
            (0xa4c, 1, 1, false),
        ] {
            packet[5..10].copy_from_slice(&[2, 12, 0x1b, slot, value]);
            assert_eq!(encode(layout(pid).unwrap(), 0, &packet).is_ok(), allowed);
        }
    }

    #[test]
    fn exclude_console_ids_and_unrelated_commands() {
        for pid in [
            0xa43, 0xa3f, 0xa72, 0xa76, 0xa7a, 0x1012, 0x1024, 0x1026, 0x1028, 0x102f, 0x1031,
            0x1033,
        ] {
            assert!(layout(pid).is_none());
        }
        let mut packet = [0; 90];
        packet[5..10].copy_from_slice(&[2, 12, 0x17, 1, 1]);
        assert!(encode(layout(0xa57).unwrap(), 0, &packet).is_ok());
        assert!(encode(layout(0x1013).unwrap(), 0, &packet).is_err());
        assert!(encode(layout(0xa59).unwrap(), 0, &packet).is_ok());
        packet[5..8].copy_from_slice(&[1, 0, 0x56]);
        assert!(encode(layout(0xa57).unwrap(), 0, &packet).is_err());
    }
}

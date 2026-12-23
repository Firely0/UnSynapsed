//! Numbered USB reports used by specific Synapse
//! speakers, headsets and microphones. The per-product /mw/ entry point
//! selects the interface and transport. The short
//! reports have a smaller payload and two different XOR conventions.
//! Keep all framing here. Link still validates the transaction, status,
//! command, response echo and length before any value reaches the editor.
use super::speakers::v2;
use crate::link::Transport;
pub(super) mod firmware;
#[path = "modern_audio/mod.rs"]
mod modern;
#[cfg(test)]
pub(super) mod nommo;
#[cfg(not(target_os = "macos"))]
use anyhow::Context;
use anyhow::{Result, ensure};
pub(super) use modern::{
    dock_status, earbuds, headset_controls, headset_power, modern_receiver, receiver_online,
    validate_display,
};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pid: u16,
    pub(super) interface: i32,
    id: u8,
    size: usize,
    checksum_start: usize,
    protocol: Protocol,
}

#[derive(Clone, Copy)]
enum Protocol {
    Chroma,
    Clio,
    Valkyrie,
    Kitty,
    Microphone,
    Nommo,
    Marci,
    Modern(modern::Model),
}

// BlackShark V3 X HyperSpeed. Synapse product manifests 1404, 2644 and
// 4130 all select the same Valkyrie T3 protocol. No BLE or Xbox-mode ID.
fn blackshark_v3_x(pid: u16) -> bool {
    matches!(pid, 0x57c | 0x57d | 0xa54 | 0xa5b | 0x1021 | 0x1022)
}

pub(super) fn headset_receiver(pid: u16) -> bool {
    matches!(pid, 0x57d | 0xa5b | 0x1021 | 0x5b2)
}

/// Barracuda V2 X and Kraken Kitty V3 BT USB use the same 64-byte
/// Valkyrie T3 reports. Neither exposes the BlackShark DND setting.
pub(super) fn valkyrie(pid: u16) -> bool {
    blackshark_v3_x(pid) || matches!(pid, 0x5b2 | 0x5b3 | 0x5a4)
}

pub(super) fn layout(pid: u16) -> Option<Layout> {
    if let Some(model) = modern::model(pid) {
        return Some(Layout {
            pid,
            interface: model.interface,
            id: model.report_id(),
            size: 64,
            checksum_start: 2,
            protocol: Protocol::Modern(model),
        });
    }
    // Interface, HID report ID, bytes including the ID, first byte of
    // the checksum in the body (after the HID report ID).
    let (interface, id, size, checksum_start) = match pid {
        0x532 => (2, 8, 65, 2),                         // Leviathan V2, Noa
        0x548 => (4, 8, 65, 2),                         // Leviathan V2 Pro
        0x5a3 => (0, 8, 64, 2),                         // Noa T2 ECR overrides Noa's 65 bytes
        0x54a | 0x55a | 0x55c | 0x55e => (0, 7, 91, 2), // Noa T3, Nommo V2
        0xf66 => (2, 16, 91, 2),                        // Soma Pro (Marci)
        0x56f | 0x58e | 0x5a6 => (3, 7, 65, 0),         // Seiren V3
        0x56a => (2, 7, 65, 0),                         // Seiren V3 Mini
        0x570 | 0x5a2 => (0, 7, 65, 0),                 // Clio
        0x5b6 => (0, 7, 64, 2),                         // Bastet T2
        _ if valkyrie(pid) => (0, 7, 64, 2),            // Valkyrie T3
        _ => return None,
    };
    Some(Layout {
        pid,
        interface,
        id,
        size,
        checksum_start,
        protocol: match pid {
            0x570 | 0x5a2 => Protocol::Clio,
            0x5b6 => Protocol::Kitty,
            0x56a => Protocol::Microphone,
            v2::X => Protocol::Nommo,
            0xf66 => Protocol::Marci,
            _ if valkyrie(pid) => Protocol::Valkyrie,
            _ => Protocol::Chroma,
        },
    })
}

fn xor(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |x, b| x ^ b)
}

// Marci multiplexes the device-wide dim timer and individual Chroma zones
// with audio on the numbered receiver. Discovery and readback are required.
// Raw frames belong to another interface and are never forwarded here.
fn chair_lighting(p: &[u8; 90]) -> bool {
    let len = usize::from(p[5]);
    let Some(data) = p.get(8..8 + len) else {
        return false;
    };
    if len > 80 || p[8 + len..88].iter().any(|&b| b != 0) {
        return false;
    }
    let zone = |z: u8| matches!(z, 1 | 4 | 5 | 10 | 11 | 16..=18 | 22 | 23);
    let empty = |bytes: &[u8]| bytes.iter().all(|&v| v == 0);
    match (p[6], p[7], data) {
        (7, 0x8b, [0, 0, 0, 0, 0]) => true,
        (7, 11, &[0, 0..=1, hi, lo, 0..=100]) => {
            let secs = u16::from_be_bytes([hi, lo]);
            (60..=900).contains(&secs) && secs.is_multiple_of(60)
        }
        (15, 0x80, d) => len == 80 && empty(d),
        (15, 0x81, [z, rest @ ..]) => len == 80 && zone(*z) && empty(rest),
        (15, 0x82, [0..=1, z, rest @ ..]) => len == 80 && zone(*z) && empty(rest),
        (15, 0x84, [0..=1, z, 0]) | (15, 4, [0..=1, z, _]) => zone(*z),
        (15, 2, [slot @ 0..=1, z, ..]) if zone(*z) && matches!(len, 6 | 9 | 12) => {
            super::presets::decode(data, 0x13ff, *slot, *z)
                .and_then(|v| super::presets::data(*slot, *z, v))
                .is_ok_and(|encoded| encoded == data)
        }
        _ => false,
    }
}
impl Layout {
    fn encode(self, packet: &[u8; 90]) -> Result<[u8; 91]> {
        let nommo_eq = v2::eq_report(self.pid, packet);
        let speaker_power = matches!(self.pid, 0x548 | 0x54a | 0x55a | 0x55c)
            && packet[11..88].iter().all(|&b| b == 0)
            && match packet[5..11] {
                [2, 7, 0x83, 0, 0, 0] => true,
                [2, 7, 3, hi, lo, 0] => {
                    super::power::valid_silence_timeout(self.pid, u16::from_be_bytes([hi, lo]))
                }
                [2, 7, 0x88, 0, 0, 0] | [2, 7, 8, 0, 0..=1, 0] => self.pid != 0x54a,
                _ => false,
            };
        let allowed = speaker_power
            || nommo_eq
            || firmware::allowed(self.pid, packet)
            || (matches!(self.protocol, Protocol::Marci)
                && (chair_lighting(packet) || super::freyja::chair_report(packet)))
            || super::seiren::allowed(self.pid, packet)
            || super::dsp::allowed(self.pid, packet)
            || super::speakers::allowed(self.pid, packet)
            || super::listening::Field::allowed(self.pid, packet)
            || super::valkyrie::allowed(self.pid, packet)
            || super::prompts::allowed(self.pid, packet)
            || match self.protocol {
                // Kitty V3's lighting uses the saved all-region selector.
                Protocol::Kitty => {
                    super::sound::cosplay::allowed(packet)
                        || (matches!(packet[5..11], [3, 15, 0x84, 1, 0, 0] | [3, 15, 4, 1, 0, _])
                            && packet[11..88].iter().all(|&b| b == 0))
                }
                Protocol::Modern(_) => false,
                Protocol::Nommo | Protocol::Marci => {
                    let marci = matches!(self.protocol, Protocol::Marci);
                    let valid = match packet[5..11] {
                        [2, 7, 0x83, 0, 0, 0] => true,
                        [2, 7, 3, hi, lo, 0] => super::power::valid_silence_timeout(
                            if marci { 0xf66 } else { 0x55e },
                            u16::from_be_bytes([hi, lo]),
                        ),
                        [len, 7, 0x88, 0, 0, 0] | [len, 7, 8, 0, 0 | 1, 0] => {
                            len == if marci { 3 } else { 2 }
                        }
                        [0, 22, 165, 0, 0, 0] | [2, 22, 37, 0..=1, 1..=6, 0] => marci,
                        [80, 0, 0xbf, 0, 0, 0] => marci,
                        _ => false,
                    };
                    valid && packet[11..88].iter().all(|&b| b == 0)
                }
                Protocol::Microphone => {
                    matches!(packet[5..10], [2, 8, 0x88, 1, 0] | [2, 8, 8, 1, 0 | 1])
                        && packet[10..88].iter().all(|&b| b == 0)
                }
                Protocol::Clio => match packet[5..11] {
                    [2, 7, 0x80 | 0x84 | 0x83, 0, 0, 0]
                    | [3, 7, 0x88, 0, 0, 0]
                    | [3, 7, 8, 0, 0 | 1, 0] => true,
                    [2, 7, 3, hi, lo, 0] => {
                        let sec = u16::from_be_bytes([hi, lo]);
                        (900..=3600).contains(&sec) && sec.is_multiple_of(60)
                    }
                    _ => false,
                },
                Protocol::Chroma if v2::lighting(self.pid) => {
                    super::scenes::nommo::allowed(self.pid, packet)
                }
                Protocol::Chroma => matches!(packet[6..8], [15, 0x80 | 0x81 | 0x82 | 0x84 | 2 | 4]),
                Protocol::Valkyrie => match packet[5..10] {
                    [1, 0, 0xb8, 0, 0]
                    | [2, 7, 0x80 | 0x84 | 0x88 | 0x83, 0, 0]
                    | [2, 24, 0x85, 1, 0]
                    | [2, 7, 8, 0, 0 | 1]
                    | [2, 24, 5, 1, 0 | 1] => true,
                    [2, 7, 3, hi, lo] => {
                        super::HEADSET_TIMEOUTS.contains(&u16::from_be_bytes([hi, lo]))
                    }
                    _ => false,
                },
            };
        ensure!(
            allowed && matches!(packet[..5], [0, _, 0, 0, 0]) && (packet[1] == 0x1f || nommo_eq),
            "Unsupported audio request"
        );
        let end = self.size - 3;
        // The 0x80/81/82 queries advertise an 80-byte maximum even on
        // short reports. Their actual request arguments fit in two bytes.
        ensure!(
            packet[end..88].iter().all(|&b| b == 0)
                && (8 + usize::from(packet[5]) <= end
                    || (packet[6] == 15
                        && matches!(packet[7], 0x80..=0x82)
                        && packet[5] == 80
                        && packet[10..end].iter().all(|&b| b == 0))),
            "Audio request exceeds report size"
        );
        let mut wire = [0; 91];
        wire[0] = self.id;
        wire[1..=end].copy_from_slice(&packet[..end]);
        wire[end + 1] = xor(&packet[self.checksum_start..end]);
        Ok(wire)
    }

    fn speaker_report(self) -> bool {
        matches!(
            self.pid,
            0x532 | 0x548 | 0x5a3 | 0x54a | 0x55a | 0x55c | 0x55e
        )
    }

    fn receive(self, mut read: impl FnMut(&mut [u8]) -> Result<usize>) -> Result<[u8; 90]> {
        // Noa polls the input up to ten times at 5 ms intervals. Only an
        // empty response is pending here. Never send a second SET or treat
        // partial data as an acknowledgement.
        let mut remaining = 9;
        loop {
            let mut wire = [0; 91];
            wire[0] = self.id;
            let bytes = &mut wire[..self.size];
            let n = read(bytes)?;
            ensure!(n <= bytes.len(), "Oversized audio response ({n} bytes)");
            let reply = &bytes[..n];
            if remaining == 0 || !self.speaker_report() || !(reply.is_empty() || reply == [self.id])
            {
                return self.decode(reply);
            }
            remaining -= 1;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn decode(self, wire: &[u8]) -> Result<[u8; 90]> {
        // Noa's transport requests the numbered report, then parses a body
        // starting at status. Some backends return one fewer byte. Accept
        // either the full body or a numbered report up through its checksum.
        // Never substitute zeros for missing data, including the checksum.
        let short = wire.len() == self.size - 1 && self.speaker_report();
        ensure!(
            wire.len() == self.size || short,
            "Incomplete audio response for {:04X} (report {}, got {} bytes, expected {})",
            self.pid,
            self.id,
            wire.len(),
            self.size
        );
        let body = if wire[0] == self.id {
            &wire[1..]
        } else {
            ensure!(
                short
                    && (matches!(wire, [1..=5, 0x1f, 0, 0, 0, .., 0])
                        || (self.pid == v2::X
                            && matches!(
                                wire,
                                [1..=5, 0x3f, 0, 0, 0, _, 8, 2 | 4 | 0x82 | 0x84, .., 0]
                            ))),
                "Wrong audio report"
            );
            wire
        };
        let end = self.size - 3;
        let checksum = xor(&body[self.checksum_start..end]);
        // Nommo V2 Pro firmware can include the transaction byte in
        // replies only. Outgoing reports always start the XOR at byte 2.
        let includes_tx = self.pid == 0x55a && body[1] == 0x1f && body[end] == (checksum ^ body[1]);
        ensure!(
            8 + usize::from(body[5]) <= end && (body[end] == checksum || includes_tx),
            "Invalid audio report size or checksum"
        );
        // Normalize only after checking the original wire checksum.
        let mut packet = [0; 90];
        packet[..end].copy_from_slice(&body[..end]);
        packet[88] = xor(&packet[2..88]);
        Ok(packet)
    }
}

struct Feature {
    layout: Layout,
    #[cfg(target_os = "macos")]
    device: crate::mac::Audio,
    #[cfg(not(target_os = "macos"))]
    device: hidapi::HidDevice,
}

#[cfg(not(target_os = "macos"))]
fn control_collection(pid: u16, usage: (u16, u16)) -> bool {
    match pid {
        // On wired Krakens the control reports are on Consumer Control.
        // The Telephony and vendor collections don't carry 04/05.
        _ if pid == 0xf66 || v2::supported(pid) || super::sound::wired::registered(pid) => {
            usage == (12, 1)
        }
        // Windows enumerates four collections on interface 0. Only FF82:1
        // has feature report 07 (openrazer/openrazer#2844). Linux exposes
        // the whole interface through a single hidraw path.
        _ if cfg!(windows) && blackshark_v3_x(pid) => usage == (0xff82, 1),
        _ => true,
    }
}

// hidapi's Linux backend returns the first collection on an open hidraw
// node, which may have a different usage from the one we selected. Check
// that the original collection still exists on that exact USB path.
#[cfg(not(target_os = "macos"))]
fn collection_present(
    pid: u16,
    usage: (u16, u16),
    rescan: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    if control_collection(pid, usage) {
        return Ok(true);
    }
    if cfg!(target_os = "linux") {
        return rescan();
    }
    Ok(false)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn open_usb(pid: u16, interface: i32) -> Result<hidapi::HidDevice> {
    let api = hidapi::HidApi::new()?;
    let same_device = |d: &hidapi::DeviceInfo| {
        d.vendor_id() == 0x1532
            && d.product_id() == pid
            && d.interface_number() == interface
            && matches!(d.bus_type(), hidapi::BusType::Usb)
            && crate::catalog::units::hid(d)
    };
    let matches = |d: &hidapi::DeviceInfo| {
        same_device(d) && control_collection(pid, (d.usage_page(), d.usage()))
    };
    let mut choices = api.device_list().filter(|d| matches(d));
    let d = choices.next().context("Missing USB control interface")?;
    ensure!(
        choices.all(|other| cfg!(target_os = "linux") && other.path() == d.path()),
        "Ambiguous USB control interface"
    );
    let device =
        crate::catalog::units::open_hid(d, &api).context("Cannot open USB control interface")?;
    if super::sound::wired::registered(pid) || v2::supported(pid) {
        let opened = device.get_device_info()?;
        ensure!(
            opened.path() == d.path()
                && same_device(&opened)
                && collection_present(pid, (opened.usage_page(), opened.usage()), || {
                    Ok(hidapi::HidApi::new()?
                        .device_list()
                        .any(|entry| entry.path() == d.path() && matches(entry)))
                })?,
            "The USB audio device changed. Refresh the device list."
        );
    }
    Ok(device)
}

pub(super) fn open(pid: u16, layout: Layout) -> Result<Box<dyn Transport>> {
    if let Protocol::Modern(model) = layout.protocol {
        return modern::open(pid, model);
    }
    #[cfg(target_os = "macos")]
    let device = if pid == 0xf66 || v2::supported(pid) {
        crate::mac::Audio::open_usage(pid, layout.interface, (12, 1))?
    } else {
        crate::mac::Audio::open(pid, layout.interface)?
    };
    #[cfg(not(target_os = "macos"))]
    let device = open_usb(pid, layout.interface)?;
    Ok(Box::new(Feature { layout, device }))
}

impl Feature {
    fn transmit(&self, wire: &[u8; 91]) -> Result<()> {
        let bytes = &wire[..self.layout.size];
        #[cfg(target_os = "macos")]
        self.device.send(bytes)?;
        #[cfg(not(target_os = "macos"))]
        self.device.send_feature_report(bytes)?;
        if matches!(self.layout.protocol, Protocol::Marci) {
            std::thread::sleep(std::time::Duration::from_millis(40));
        } else if blackshark_v3_x(self.layout.pid) && matches!(wire[7..9], [7, 0x80 | 0x84]) {
            // Early battery reads can still contain the previous value or
            // 0xff with BUSY. Give the receiver time to fetch the new one.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(())
    }
}

fn marci_active(reply: &[u8; 90]) -> bool {
    reply[..5] == [2, 31, 0, 0, 0]
        && reply[6..8] == [0, 0xbf]
        && reply[8..88]
            .get(..usize::from(reply[5]))
            .is_some_and(single_chair)
}

fn single_chair(payload: &[u8]) -> bool {
    // getMultipleDeviceWirelessConnectionStatusV2 returns a count,
    // then triples of connection state and big-endian product ID.
    matches!(payload, [1, 1, hi, lo, ..] if (*hi, *lo) != (0, 0))
}

impl Transport for Feature {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        let wire = self.layout.encode(packet)?;
        if matches!(self.layout.protocol, Protocol::Marci) && packet[7] < 128 {
            let mut query = [0; 90];
            query[1] = 31;
            query[5..8].copy_from_slice(&[80, 0, 0xbf]);
            self.transmit(&self.layout.encode(&query)?)?;
            ensure!(marci_active(&self.recv()?), "No single connected chair");
        }
        self.transmit(&wire)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.layout.receive(|bytes| {
            #[cfg(target_os = "macos")]
            let n = self.device.recv_feature(bytes)?;
            #[cfg(not(target_os = "macos"))]
            let n = self.device.get_feature_report(bytes)?;
            Ok(n)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn only_linux_accepts_another_first_collection_after_a_successful_recheck() -> Result<()> {
        for pid in [0x520, 0x560, 0x55a, 0x55c, 0x55e] {
            assert!(collection_present(pid, (12, 1), || panic!(
                "unnecessary rescan"
            ))?);
            assert!(!collection_present(pid, (11, 1), || Ok(false))?);
            assert_eq!(
                collection_present(pid, (11, 1), || Ok(true))?,
                cfg!(target_os = "linux")
            );
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn tournament_controller_targets_consumer_reports_only() {
        for pid in [
            0x520, 0x521, 0x526, 0x527, 0x533, 0x537, 0x549, 0x554, 0x560, 0x56d,
        ] {
            assert!(control_collection(pid, (0x0c, 1)));
            for usage in [(0x0b, 5), (0x0c, 5), (0x0b, 1), (0xffa0, 1), (0, 0)] {
                assert!(!control_collection(pid, usage));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn blackshark_selects_the_feature_collection_on_each_usb_route() {
        let usages = [(12, 1), (11, 1), (0xff90, 1), (0xff82, 1)];
        for pid in [0x57c, 0x57d, 0xa54, 0xa5b, 0x1021, 0x1022] {
            let matching = usages.into_iter().filter(|&u| control_collection(pid, u));
            assert!(matching.eq([(0xff82, 1)]));
            assert!(!control_collection(pid, (0xff82, 2)));
        }
        assert!(control_collection(0x577, (0xff90, 1)));
        assert!(control_collection(0x5b2, (12, 1)));
        assert!(control_collection(0xf66, (12, 1)));
        assert!(!control_collection(0xf66, (0xff82, 1)));
    }

    #[test]
    fn blackshark_inventory_waits_for_live_power_and_keeps_zero_distinct_from_offline() {
        use crate::{catalog::Session, link::Link};

        struct Receiver {
            wire: [u8; 91],
            online: bool,
            level: u8,
            charge: Option<u8>,
        }
        impl Transport for Receiver {
            fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
                self.wire = layout(0x57d).unwrap().encode(packet)?;
                assert_eq!(&self.wire[..6], &[7, 0, 31, 0, 0, 0]);
                self.wire[1] = 2;
                match self.wire[6..11] {
                    [1, 0, 0xb8, 0, 0] => self.wire[9] = u8::from(self.online),
                    [2, 7, 0x80, 0, 0] if self.online => {
                        // A busy frame may contain stale data from the previous query.
                        self.wire[1] = 1;
                        self.wire[10] = 99;
                    }
                    [2, 7, 0x84, 0, 0] if self.online => {
                        self.wire[10] = self
                            .charge
                            .ok_or_else(|| anyhow::anyhow!("No charging reply"))?;
                    }
                    _ => panic!("Unexpected headset request"),
                }
                Ok(())
            }
            fn recv(&mut self) -> Result<[u8; 90]> {
                self.wire[62] = xor(&self.wire[3..=60]);
                let reply = layout(0x57d).unwrap().decode(&self.wire[..64])?;
                if self.wire[1] == 1 {
                    self.wire[1] = 2;
                    self.wire[10] = self.level;
                }
                Ok(reply)
            }
        }
        let read = |online, level, charge| {
            let link = Link {
                pid: 0x57d,
                io: Box::new(Receiver {
                    wire: [0; 91],
                    online,
                    level,
                    charge,
                }),
            };
            let mut session = Session(Some((link, vec![])), None, None);
            session.battery(0x57d, &Default::default())
        };
        assert_eq!(read(true, 0, Some(1)).unwrap(), (0, true));
        assert_eq!(read(true, 100, Some(5)).unwrap(), (100, true));
        for charge in [None, Some(0), Some(255)] {
            assert_eq!(read(true, 74, charge).unwrap(), (74, false));
        }
        assert!(read(true, 255, Some(1)).is_err());
        assert!(read(false, 85, None).is_err());
    }

    #[test]
    fn headset_frames_reject_other_groups_gain_encodings_and_unused_selectors() {
        let packet = |data: &[u8]| {
            let mut p = [0; 90];
            p[1] = 0x1f;
            p[5..5 + data.len()].copy_from_slice(data);
            p
        };
        for pid in [0x57d, 0x5b2, 0x5b6, 0x5a4] {
            let l = layout(pid).unwrap();
            for req in [
                &[2, 24, 128, 0, 1][..],
                &[4, 24, 0, 0, 1, 0, 1],
                &[2, 24, 143, 0, 0],
                &[12, 24, 1, 0, 1, 129, 6, 134],
            ] {
                assert!(l.encode(&packet(req)).is_ok());
                assert!(layout(0x570).unwrap().encode(&packet(req)).is_err());
            }
            for req in [
                &[2, 24, 128, 1, 1][..],
                &[4, 24, 0, 0, 1, 1, 1],
                &[2, 24, 15, 0, 2],
                &[12, 24, 1, 0, 1, 128],
                &[12, 24, 1, 0, 1, 135],
                &[12, 24, 1, 0, 1, 7],
                &[3, 24, 3, 0, 2, 4],
            ] {
                assert!(l.encode(&packet(req)).is_err());
            }
            assert_eq!(
                l.encode(&packet(&[4, 24, 0, 0, 1, 0, 31])).is_ok(),
                matches!(pid, 0x5b6 | 0x5a4)
            );
        }
    }
    #[test]
    fn marci_accepts_only_its_own_haptic_previews_and_regions() {
        use crate::catalog::freyja::Zone;
        let soma = layout(0xf66).unwrap();
        let other = layout(0x55e).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[5..8].copy_from_slice(&[51, 22, 14]);
        for zone in Zone::ALL {
            p[8..59].copy_from_slice(&zone.frame(0xf66).unwrap());
            assert!(soma.encode(&p).is_ok());
            assert!(other.encode(&p).is_err());
            p[52] = 1;
            assert!(soma.encode(&p).is_err());
            p[8..59].copy_from_slice(&zone.frame(0xf45).unwrap());
            assert!(soma.encode(&p).is_err());
        }
        p[8..].fill(0);
        for (data, allowed) in [
            ([3, 22, 137, 0, 1, 84, 0, 0], true),
            ([5, 22, 9, 0, 0, 126, 0, 35], true),
            ([5, 22, 9, 0, 0, 127, 0, 35], false),
            ([5, 22, 9, 0, 0, 126, 0, 101], false),
            ([3, 22, 137, 0, 1, 84, 0, 1], false),
        ] {
            p[5..13].copy_from_slice(&data);
            assert_eq!(soma.encode(&p).is_ok(), allowed);
            assert!(other.encode(&p).is_err());
        }
    }
    #[test]
    fn speaker_frames_require_the_exact_protocol_and_selector() {
        let packet = |data: &[u8]| {
            let mut p = [0; 90];
            p[1] = 0x1f;
            p[5..5 + data.len()].copy_from_slice(data);
            p
        };
        for pid in [
            0x570, 0x5a2, 0xf66, 0x548, 0x55a, 0x55c, 0x55e, 0x54a, 0x56a, 0x532, 0x5a3,
        ] {
            let l = layout(pid).unwrap();
            for frame in [
                &[2, 8, 0x82, 0, 0][..],
                &[2, 8, 2, 0, 16],
                &[11, 8, 0x84, 0],
                &[11, 8, 4, 0, 60, 196],
            ] {
                assert_eq!(
                    l.encode(&packet(frame)).is_ok(),
                    matches!(pid, 0x570 | 0x5a2 | 0xf66)
                        || (pid == v2::V2 && matches!(frame[2], 0x82 | 0x84))
                );
            }
            let bank = u8::from(pid == 0x548);
            for frame in [[2, 8, 0x87, bank, 0], [2, 8, 7, bank, 7]] {
                assert_eq!(
                    l.encode(&packet(&frame)).is_ok(),
                    matches!(pid, 0x532 | 0x548 | 0x55a | 0x55c | 0x5a3)
                );
            }
            for (op, selector, max) in [(16, 0, 3), (17, 1, 1), (18, 0, 1)] {
                for frame in [[2, 8, op | 128, selector, 0], [2, 8, op, selector, max]] {
                    assert_eq!(l.encode(&packet(&frame)).is_ok(), pid == 0x548);
                }
                for bad in [
                    [2, 8, op | 128, selector, 1],
                    [2, 8, op, selector, max + 1],
                    [2, 8, op, 1 - selector, 1],
                ] {
                    assert!(l.encode(&packet(&bad)).is_err());
                }
            }
            for bad in [
                [11, 8, 4, 0, 195],
                [11, 8, 0x84, 1, 0],
                [2, 8, 2, 0, 4],
                [2, 8, 7, bank, 8],
                [2, 8, 7, 1 - bank, 1],
                [2, 8, 0x87, 1 - bank, 0],
            ] {
                assert!(l.encode(&packet(&bad)).is_err());
            }
        }
    }
    #[test]
    fn chair_receiver_only_forwards_scoped_dimming_and_known_zone_formats() {
        let soma = layout(0xf66).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        for (args, ok) in [
            (&[5, 7, 0x8b][..], true),
            (&[5, 7, 11, 0, 1, 1, 44, 20], true),
            (&[5, 7, 11, 1, 1, 1, 44, 20], false),
            (&[5, 7, 11, 0, 1, 1, 45, 20], false),
            (&[5, 7, 11, 0, 1, 1, 44, 101], false),
            (&[5, 7, 11, 0, 2, 1, 44, 20], false),
            (&[80, 15, 0x80], true),
            (&[80, 15, 0x81, 1], true),
            (&[80, 15, 0x82, 1, 1], true),
            (&[3, 15, 0x84, 1, 1], true),
            (&[3, 15, 4, 1, 1, 66], true),
            (&[3, 15, 4, 1, 0, 66], false),
            (&[3, 15, 4, 2, 1, 66], false),
            (&[9, 15, 2, 1, 1, 1, 0, 0, 1, 22, 33, 44], true),
            (&[9, 15, 2, 1, 1, 1, 0, 0, 2, 22, 33, 44], false),
            (&[255, 15, 2], false),
            (&[80, 15, 3], false),
            (&[80, 15, 0x80, 1], false),
        ] {
            p[5..88].fill(0);
            p[5..5 + args.len()].copy_from_slice(args);
            assert_eq!(soma.encode(&p).is_ok(), ok, "{args:?}");
            assert!(layout(0x55e).unwrap().encode(&p).is_err());
        }
    }
    #[test]
    fn nommo_and_soma_have_distinct_power_selectors_and_timeout_lists() {
        let nommo = layout(0x55e).unwrap();
        let soma = layout(0xf66).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        for (args, n, m) in [
            ([0, 22, 165, 0, 0, 0], false, true),
            ([2, 22, 37, 0, 4, 0], false, true),
            ([2, 22, 37, 1, 7, 0], false, false),
            ([2, 22, 37, 1, 0, 0], false, false),
            ([2, 7, 136, 0, 0, 0], true, false),
            ([3, 7, 136, 0, 0, 0], false, true),
            ([3, 7, 8, 0, 1, 0], false, true),
            ([2, 7, 8, 0, 1, 0], true, false),
            ([2, 7, 8, 1, 1, 0], false, false),
            ([3, 7, 8, 0, 0, 1], false, false),
            ([2, 7, 3, 3, 132, 0], true, false),
            ([2, 7, 3, 4, 176, 0], false, true),
            ([2, 7, 3, 7, 8, 0], true, true),
            ([3, 15, 4, 1, 0, 10], false, false),
        ] {
            p[5..11].copy_from_slice(&args);
            assert_eq!(nommo.encode(&p).is_ok(), n);
            assert_eq!(soma.encode(&p).is_ok(), m);
        }
        p[5..11].copy_from_slice(&[80, 0, 191, 0, 0, 0]);
        assert_eq!(soma.encode(&p).unwrap()[0], 16);
        assert!(nommo.encode(&p).is_err());
        p[0] = 2;
        p[8..12].copy_from_slice(&[1, 1, 15, 102]);
        assert!(marci_active(&p));
        for index in [0, 1, 6, 7, 8, 9] {
            p[index] ^= 1;
            assert!(!marci_active(&p));
            p[index] ^= 1;
        }
    }

    #[test]
    fn microphone_dsp_rejects_unknown_presets_directions_and_adjacent_models() {
        for pid in [0x58e, 0x5a6, 0x56f, 0x56a] {
            let l = layout(pid).unwrap();
            let mut p = [0; 90];
            p[1] = 31;
            for (args, ok) in [
                ([2, 8, 2, 1, 16, 0], true),
                ([2, 8, 2, 1, 10, 0], false),
                ([2, 8, 2, 0, 9, 0], false),
                ([3, 8, 22, 1, 6, 1], true),
                ([3, 8, 22, 1, 6, 2], false),
                ([3, 8, 22, 1, 7, 1], false),
                ([3, 8, 22, 1, 0, 1], false),
                ([2, 8, 30, 1, 101, 0], false),
            ] {
                p[5..11].copy_from_slice(&args);
                assert_eq!(
                    l.encode(&p).is_ok(),
                    (ok && matches!(pid, 0x58e | 0x5a6))
                        || (pid == 0x56f && args == [3, 8, 22, 1, 0, 1]),
                    "{pid:x} / {args:?}"
                );
            }
            p[5..11].copy_from_slice(&[9, 8, 154, 1, 0, 9]);
            assert_eq!(l.encode(&p).is_ok(), matches!(pid, 0x58e | 0x5a6));
            p[9] = 1;
            assert!(l.encode(&p).is_err());
            p[9] = 0;
            p[20] = 1;
            assert!(l.encode(&p).is_err());
        }
    }

    #[test]
    fn seiren_mini_only_allows_mute_with_the_saved_profile() {
        let l = layout(0x56a).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[5..10].copy_from_slice(&[2, 8, 136, 1, 0]);
        let wire = l.encode(&p).unwrap();
        assert_eq!(wire[0], 7);
        assert_eq!(wire[63], xor(&p[..62]));
        for (selector, state, valid) in [(1, 0, true), (1, 1, true), (1, 2, false), (0, 1, false)] {
            p[7..10].copy_from_slice(&[8, selector, state]);
            assert_eq!(l.encode(&p).is_ok(), valid);
        }
    }

    #[test]
    fn kitty_v3_has_brightness_but_no_wireless_or_power_commands() {
        let kitty = layout(0x5b6).unwrap();
        let mut packet = [0; 90];
        packet[1] = 31;
        for args in [[3, 15, 0x84, 1, 0, 0], [3, 15, 4, 1, 0, 120]] {
            packet[5..11].copy_from_slice(&args);
            let wire = kitty.encode(&packet).unwrap();
            assert_eq!(wire[0], 7);
            assert_eq!(&wire[6..12], &args);
            assert_eq!(wire[62], xor(&args));
            assert!(layout(0x57c).unwrap().encode(&packet).is_err());
        }
        for args in [
            [2, 7, 8, 0, 1, 0],
            [3, 15, 4, 0, 0, 20],
            [3, 15, 4, 1, 4, 20],
        ] {
            packet[5..11].copy_from_slice(&args);
            assert!(kitty.encode(&packet).is_err());
        }
    }

    #[test]
    fn kitty_stores_only_valid_cosplay_presets_in_bank_two() {
        let kitty = layout(0x5b6).unwrap();
        let mut p = [0; 90];
        p[1] = 31;
        p[5..10].copy_from_slice(&[80, 15, 0x82, 2, 0]);
        assert!(kitty.encode(&p).is_ok());
        p[5..17].copy_from_slice(&[9, 15, 2, 2, 0, 1, 0, 0, 1, 12, 13, 14]);
        let wire = kitty.encode(&p).unwrap();
        assert_eq!(&wire[6..18], &p[5..17]);
        assert!(layout(0x57c).unwrap().encode(&p).is_err());
        for (idx, n) in [
            (8, 1),
            (8, 0),
            (9, 1),
            (10, 0),
            (10, 4),
            (11, 1),
            (12, 2),
            (13, 2),
            (17, 1),
        ] {
            let mut bad = p;
            bad[idx] = n;
            assert!(kitty.encode(&bad).is_err(), "byte {idx}");
        }
    }

    #[test]
    fn valkyrie_has_its_own_64_byte_report_and_command_list() {
        let headset = layout(0x57c).unwrap();
        let mut packet = [0; 90];
        packet[..10].copy_from_slice(&[0, 31, 0, 0, 0, 2, 24, 5, 1, 1]);
        let mut wire = headset.encode(&packet).unwrap();
        assert_eq!(&wire[..11], &[7, 0, 31, 0, 0, 0, 2, 24, 5, 1, 1]);
        assert_eq!(&wire[62..64], &[31, 0]);
        wire[1] = 2;
        let reply = headset.decode(&wire[..64]).unwrap();
        assert_eq!(&reply[5..10], &[2, 24, 5, 1, 1]);
        assert_eq!(reply[88], 31);
        assert!(headset.decode(&wire[..65]).is_err());
        wire[62] ^= 1;
        assert!(headset.decode(&wire[..64]).is_err());
        assert!(layout(0x570).unwrap().encode(&packet).is_err());
        for invalid in [
            [24, 5, 0, 1],
            [24, 5, 1, 2],
            [7, 8, 1, 1],
            [7, 3, 1, 44],
            [15, 4, 1, 0],
        ] {
            packet[6..10].copy_from_slice(&invalid);
            assert!(headset.encode(&packet).is_err());
        }
    }

    #[test]
    fn numbered_frames_have_transport_specific_checksums_and_sizes() {
        let mut packet = [0; 90];
        packet[..11].copy_from_slice(&[0, 31, 0, 0, 0, 3, 15, 4, 1, 0, 77]);
        for (pid, id, size, checksum) in [
            (0x532, 8, 65, 0x44),
            (0x548, 8, 65, 0x44),
            (0x5a3, 8, 64, 0x44),
            (0x54a, 7, 91, 0x44),
            (0x55a, 7, 91, 0x44),
            (0x55c, 7, 91, 0x44),
            (0x56f, 7, 65, 0x5b),
        ] {
            let l = layout(pid).unwrap();
            let mut wire = l.encode(&packet).unwrap();
            assert_eq!(&wire[..12], &[id, 0, 31, 0, 0, 0, 3, 15, 4, 1, 0, 77]);
            assert_eq!(wire[size - 2], checksum);
            let bytes = &mut wire[..size];
            assert!(l.decode(&bytes[1..]).is_err());
            bytes[1] = 2;
            if pid == 0x56f {
                bytes[size - 2] ^= 2;
            }
            let reply = l.decode(bytes).unwrap();
            assert_eq!(reply[0], 2);
            assert_eq!(reply[88], 3 ^ 15 ^ 4 ^ 1 ^ 77);
            bytes[11] ^= 1;
            assert!(l.decode(bytes).is_err());
            bytes[11] ^= 1;
            bytes[0] = 0;
            assert!(l.decode(bytes).is_err());
        }
    }

    #[test]
    fn speaker_polls_only_empty_reads_and_never_pads_partial_data() {
        let l = layout(0x548).unwrap();
        let mut calls = 0;
        let response = l.receive(|bytes| {
            calls += 1;
            assert_eq!(bytes[0], 8);
            if calls == 1 {
                bytes.fill(0xff);
                return Ok(0);
            }
            bytes[1..11].copy_from_slice(&[2, 31, 0, 0, 0, 2, 8, 0x91, 1, 1]);
            bytes[63] = 2 ^ 8 ^ 0x91;
            Ok(64)
        });
        assert_eq!(response.unwrap()[9], 1);
        assert_eq!(calls, 2);
        for size in [9, 63, 66] {
            let mut calls = 0;
            assert!(
                l.receive(|_| {
                    calls += 1;
                    Ok(size)
                })
                .is_err()
            );
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn leviathan_controls_accept_complete_bodies_and_require_the_wire_checksum() {
        let l = layout(0x548).unwrap();
        for (op, bank, value) in [
            (0x87, 1, 4), // Subwoofer
            (0x91, 1, 1), // Output
            (0x8a, 0, 4), // Input
            (0x90, 0, 3), // Spatial mode
            (0x92, 0, 1), // Night mode
        ] {
            let mut wire = [0; 65];
            wire[..11].copy_from_slice(&[8, 2, 31, 0, 0, 0, 2, 8, op, bank, value]);
            wire[63] = 2 ^ 8 ^ op ^ bank ^ value;
            let full = l.decode(&wire).unwrap();
            assert_eq!(&full[8..10], &[bank, value]);
            assert_eq!(l.decode(&wire[1..]).unwrap(), full);
            assert_eq!(l.decode(&wire[..64]).unwrap(), full);
            assert!(l.decode(&wire[..63]).is_err());
            assert!(l.decode(&wire[1..64]).is_err());
            wire[0] = 7;
            assert!(l.decode(&wire[..64]).is_err());
            wire[0] = 8;
            wire[10] ^= 1;
            assert!(l.decode(&wire[1..]).is_err());
            assert!(l.decode(&wire[..64]).is_err());
            wire[10] ^= 1;
            wire[2] = 0;
            assert!(l.decode(&wire[1..]).is_err());
        }
    }

    #[test]
    fn nommo_pro_can_include_the_transaction_byte_in_replies_only() {
        let l = layout(0x55a).unwrap();
        let mut query = [0; 90];
        query[..8].copy_from_slice(&[0, 31, 0, 0, 0, 2, 8, 0x87]);
        let mut wire = l.encode(&query).unwrap();
        assert_eq!(wire[89], 2 ^ 8 ^ 0x87);
        wire[1] = 2;
        wire[10] = 4;
        wire[89] ^= 4;
        let canonical = l.decode(&wire).unwrap();
        assert_eq!(canonical[88], 2 ^ 8 ^ 0x87 ^ 4);
        wire[89] ^= 31;
        assert_eq!(l.decode(&wire).unwrap(), canonical);
        assert_eq!(l.decode(&wire[1..]).unwrap(), canonical);
        assert!(layout(0x54a).unwrap().decode(&wire).is_err());
        wire[10] ^= 1;
        assert!(l.decode(&wire).is_err());
    }

    #[test]
    fn short_reports_never_truncate_writes_or_accept_oversized_replies() {
        let mut packet = [0; 90];
        packet[..8].copy_from_slice(&[0, 31, 0, 0, 0, 80, 15, 0x80]);
        let l = layout(0x532).unwrap();
        let wire = l.encode(&packet).unwrap();
        assert!(l.decode(&wire[..65]).is_err());
        packet[7] = 4;
        assert!(l.encode(&packet).is_err());
        packet[5] = 3;
        packet[62] = 1;
        assert!(l.encode(&packet).is_err());
        packet[62] = 0;
        let clio = layout(0x570).unwrap();
        assert!(clio.encode(&packet).is_err());
        packet[5..8].copy_from_slice(&[2, 7, 0x80]);
        assert!(clio.encode(&packet).is_ok());
        assert!(l.encode(&packet).is_err());
        assert!(layout(0x55e).unwrap().encode(&packet).is_err());
        for id in [0x570, 0x5a2] {
            let clio = layout(id).unwrap();
            for (cmd, ok) in [
                ([3, 7, 8, 0, 1, 0], true),
                ([3, 7, 8, 1, 1, 0], false),
                ([2, 7, 3, 3, 132, 0], true),
                ([2, 7, 3, 0, 1, 0], false),
            ] {
                packet[5..11].copy_from_slice(&cmd);
                assert_eq!(clio.encode(&packet).is_ok(), ok);
            }
        }
    }
}

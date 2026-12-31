//! Corsair HS80 MAX USB receiver, read-only presence for automatic audio.
//! Protocol references: BrokeSkill/hs80-max-control (battery GET, Windows
//! interface), ToastKiste21/corsair-hs80-max-re/docs/bragi_protocol.md
//! (dongle subdevice bitmap, report IDs). No Corsair assets or firmware code.
use super::automatic::Availability;

const VID_PID: &str = "VID_1B1C&PID_0A97";

pub(super) fn adapter(id: &str) -> bool {
    let uppercase = id.to_ascii_uppercase();
    let Some((hardware, instance)) = uppercase
        .split_once('\\')
        .and_then(|(bus, rest)| (bus == "USB").then_some(rest)?.split_once('\\'))
    else {
        return false;
    };
    !instance.is_empty()
        && !instance.contains('\\')
        && (hardware == VID_PID
            || hardware.strip_prefix(VID_PID).is_some_and(|suffix| {
                suffix
                    .strip_prefix("&MI_")
                    .is_some_and(|mi| mi.len() == 2 && mi.bytes().all(|b| b.is_ascii_hexdigit()))
            }))
}

fn control_path(path: &str) -> bool {
    let Some(hardware) = path.split('#').nth(1) else {
        return false;
    };
    let has = |token: &str| {
        hardware
            .split('&')
            .any(|field| field.eq_ignore_ascii_case(token))
    };
    has("mi_04") && has("col01")
}

fn request(child: u8, property: u8) -> [u8; 64] {
    let mut packet = [0; 64];
    packet[..4].copy_from_slice(&[2, 8 | child, 2, property]);
    packet
}

fn value(reply: &[u8], child: u8) -> Option<&[u8]> {
    // Successful GET for this child, not an asynchronous notification or NAK.
    (reply.len() == 64 && reply[..4] == [1, child, 2, 0]).then(|| &reply[4..])
}

fn bitmap(reply: &[u8]) -> Option<bool> {
    let payload = value(reply, 0)?;
    // Only the documented root and headset bits are recognized. Nonzero
    // unrecognized bits or data are not evidence of an offline headset.
    (payload[0] <= 3 && payload[1..].iter().all(|&b| b == 0)).then_some(payload[0] & 2 != 0)
}

fn battery(reply: &[u8]) -> Option<u16> {
    let payload = value(reply, 1)?;
    let raw = u16::from_le_bytes([payload[0], payload[1]]);
    (raw <= 1000).then_some(raw)
}

fn status(mut get: impl FnMut([u8; 64]) -> Option<[u8; 64]>) -> Availability {
    // Verify the exact receiver responds, then read the documented child
    // presence bit. A positive bitmap is additionally verified by live
    // battery data; no timeout, NAK or malformed reply means "offline".
    let Some(id) = get(request(0, 0x12)) else {
        return Availability::Unknown;
    };
    if value(&id, 0).is_none_or(|v| v[..2] != [0x97, 0x0a]) {
        return Availability::Unknown;
    }
    match get(request(0, 0x36)).as_ref().and_then(|r| bitmap(r)) {
        Some(false) => Availability::Offline,
        Some(true)
            if get(request(1, 0x0f))
                .as_ref()
                .and_then(|r| battery(r))
                .is_some() =>
        {
            Availability::Ready
        }
        _ => Availability::Unknown,
    }
}

use super::Key;
use std::collections::BTreeSet;

fn unverified(endpoints: &[(String, Option<[u8; 16]>)]) -> super::automatic::Headsets {
    endpoints
        .iter()
        .map(|(id, _)| (super::key(id), Availability::Unknown))
        .collect()
}

fn requested_containers<'a>(
    endpoints: &'a [(String, Option<[u8; 16]>)],
    requested: &'a BTreeSet<Key>,
) -> impl Iterator<Item = (Key, [u8; 16])> + 'a {
    endpoints.iter().filter_map(|(id, container)| {
        let key = super::key(id);
        requested.contains(&key).then_some((key, (*container)?))
    })
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::catalog::devnode::interface_container;
    use hidapi::{DeviceInfo, HidApi, HidDevice};
    use std::{collections::BTreeMap, sync::Mutex, time::Duration};

    static PROBE: Mutex<()> = Mutex::new(());

    fn control(d: &DeviceInfo) -> bool {
        d.vendor_id() == 0x1b1c
            && d.product_id() == 0x0a97
            && d.usage_page() == 0xff42
            && matches!(d.interface_number(), -1 | 4)
            && d.path().to_str().is_ok_and(control_path)
    }

    fn exchange(
        device: &HidDevice,
        packet: [u8; 64],
        current: &impl Fn() -> bool,
    ) -> Option<[u8; 64]> {
        // Each GET uses the same command byte, so disallow stale queued
        // responses before sending. Bound draining and the receive budget.
        // Leave the device time to settle *before* the last drain. A GET
        // reply echoes only child and command, never the property number.
        std::thread::sleep(Duration::from_millis(50));
        let mut reply = [0; 64];
        let mut drained = false;
        for _ in 0..8 {
            if device.read_timeout(&mut reply, 0).ok()? == 0 {
                drained = true;
                break;
            }
        }
        if !drained {
            return None;
        }
        if !current() || device.write(&packet).ok()? != packet.len() {
            return None;
        }
        let child = packet[1] & 7;
        let deadline = std::time::Instant::now() + Duration::from_millis(150);
        for _ in 0..6 {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if !current() || left.is_zero() {
                return None;
            }
            let n = device
                .read_timeout(&mut reply, left.as_millis() as i32)
                .ok()?;
            if n == 0 {
                return None;
            }
            if value(&reply[..n], child).is_some() {
                return Some(reply);
            }
            if reply[0] != 3 {
                // Unexpected response / NAK; never retry the same command
                // as a different property.
                return None;
            }
        }
        None
    }

    fn probe(api: &HidApi, container: [u8; 16], current: &impl Fn() -> bool) -> Availability {
        let mut candidates = api.device_list().filter(|d| {
            control(d)
                && d.path()
                    .to_str()
                    .ok()
                    .and_then(|path| interface_container(path).ok())
                    == Some(container)
        });
        let Some(info) = candidates.next() else {
            return Availability::Unknown;
        };
        if candidates.next().is_some() {
            return Availability::Unknown;
        }
        let Ok(device) = info.open_device(api) else {
            return Availability::Unknown;
        };
        if info
            .path()
            .to_str()
            .ok()
            .and_then(|p| interface_container(p).ok())
            != Some(container)
        {
            return Availability::Unknown;
        }
        status(|packet| exchange(&device, packet, current))
    }

    pub(in crate::catalog::levels::outputs) fn statuses(
        endpoints: super::super::automatic::HeadsetAdapters,
        requested: &std::collections::BTreeSet<super::super::Key>,
        current: &impl Fn() -> bool,
    ) -> super::super::automatic::Headsets {
        let mut out = super::unverified(&endpoints);
        // Opening the picker, or enabling an unrelated endpoint, must
        // never open a HID collection, even for a recognized receiver.
        let mut targets = super::requested_containers(&endpoints, requested).peekable();
        if targets.peek().is_none() || crate::TEST_SUPPORT || !current() {
            return out;
        }
        let Ok(_guard) = PROBE.lock() else { return out };
        if !current() {
            return out;
        }
        let Ok(api) = HidApi::new() else { return out };
        let mut cache = BTreeMap::new();
        for (key, container) in targets {
            if !current() {
                break;
            }
            let state = *cache
                .entry(container)
                .or_insert_with(|| probe(&api, container, current));
            out.insert(key, state);
        }
        out
    }
}
#[cfg(windows)]
pub(super) use windows::statuses;

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(child: u8, bytes: &[u8]) -> [u8; 64] {
        let mut frame = [0; 64];
        frame[..4].copy_from_slice(&[1, child, 2, 0]);
        frame[4..4 + bytes.len()].copy_from_slice(bytes);
        frame
    }

    #[test]
    fn no_unselected_or_unresolved_receiver_is_probed() {
        use super::super::key;
        let endpoints = vec![
            ("a".to_owned(), Some([1; 16])),
            ("b".to_owned(), Some([2; 16])),
            ("c".to_owned(), None),
        ];
        assert_eq!(unverified(&endpoints).len(), 3);
        assert!(
            requested_containers(&endpoints, &BTreeSet::new())
                .next()
                .is_none()
        );
        let requested = BTreeSet::from([key("b"), key("c"), key("unrelated")]);
        assert_eq!(
            requested_containers(&endpoints, &requested).collect::<Vec<_>>(),
            [(key("b"), [2; 16])]
        );
        assert!(control_path(
            r"\\?\hid#vid_1b1c&pid_0a97&mi_04&col01#instance"
        ));
        for invalid in [
            "hid#mi_040&col01#id",
            "hid#mi_04&col010#id",
            "hid#mi_04#x&col01",
        ] {
            assert!(!control_path(invalid));
        }
    }

    #[test]
    fn hs80_automatic_matches_only_exact_usb_adapter() {
        assert!(adapter(r"USB\VID_1B1C&PID_0A97&MI_00\123"));
        assert!(adapter(r"usb\vid_1b1c&pid_0a97\123"));
        for id in [
            r"USB\VID_1532&PID_0A97\123",
            r"USB\VID_1B1C&PID_0A96\123",
            r"USB\VID_1B1C&PID_0A970\123",
            r"USB\VID_1B1C&PID_0A97&MI_XX\123",
            r"BTH\VID_1B1C&PID_0A97\123",
        ] {
            assert!(!adapter(id));
        }
    }

    #[test]
    fn hs80_automatic_status_needs_receiver_and_child_evidence() {
        for (bits, expected) in [
            (0, Availability::Offline),
            (1, Availability::Offline),
            (2, Availability::Ready),
            (3, Availability::Ready),
            (4, Availability::Unknown),
        ] {
            let mut calls = Vec::new();
            let found = status(|p| {
                calls.push(p[..4].to_vec());
                match p[3] {
                    0x12 => Some(reply(0, &[0x97, 0x0a])),
                    0x36 => Some(reply(0, &[bits])),
                    0x0f => Some(reply(1, &[0xf4, 1])),
                    _ => panic!("unexpected command"),
                }
            });
            assert_eq!(found, expected);
            assert_eq!(calls[0], [2, 8, 2, 0x12]);
            assert_eq!(calls[1], [2, 8, 2, 0x36]);
            if expected == Availability::Ready {
                assert_eq!(calls[2], [2, 9, 2, 0x0f]);
            } else {
                assert_eq!(calls.len(), 2);
            }
        }
        assert_eq!(status(|_| None), Availability::Unknown);
        assert_eq!(
            status(|_| Some(reply(0, &[0x96, 0x0a]))),
            Availability::Unknown
        );
        assert_eq!(
            status(|p| match p[3] {
                0x12 => Some(reply(0, &[0x97, 0x0a])),
                0x36 => Some(reply(0, &[2])),
                _ => None,
            }),
            Availability::Unknown
        );
        assert_eq!(battery(&reply(1, &[0xe9, 3])), None);
        let mut invalid = reply(0, &[0]);
        invalid[0] = 3;
        assert_eq!(bitmap(&invalid), None);
        invalid[0] = 1;
        invalid[3] = 1;
        assert_eq!(bitmap(&invalid), None);
        assert_eq!(bitmap(&[1, 0, 2, 0, 0]), None);
    }
}

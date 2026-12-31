//! The 2025 Battery Saver check uses installed BIOS, embedded-controller
//! and, where required, video firmware. The HID version is independent.
//! Never persist a positive result or infer one from an update offer.
use super::{super::panel, sensors};

pub(super) const BLOCKED: &str =
    "Battery Saver is unavailable. Check the laptop model and installed firmware.";

pub(super) fn required(pid: u16) -> bool {
    matches!(pid, 0x02c5..=0x02c7)
}

// Synapse onBatteryBatterySaver.config, products 709, 710 and 711.
// The BIOS and EC fields are decimal. NVIDIA VBIOS fields are hex bytes.
fn eligible(
    pid: u16,
    labels: impl IntoIterator<Item = String>,
    system: Option<([u8; 2], [u8; 2])>,
    graphics: impl FnOnce() -> Option<(u32, String)>,
) -> bool {
    let (model, min_bios, min_ec) = match pid {
        0x02c5 => (b"0530", [1, 6], [1, 3]),
        0x02c6 => (b"0528", [2, 2], [1, 9]),
        0x02c7 => (b"0529", [4, 1], [1, 6]),
        _ => return false,
    };
    let Some((bios, ec)) = system else {
        return false;
    };
    if bios.contains(&255) || ec.contains(&255) || bios < min_bios || ec < min_ec {
        return false;
    }
    let mut matched = false;
    for label in labels {
        for id in label.as_bytes().windows(9) {
            if id[..5].eq_ignore_ascii_case(b"RZ09-") {
                if &id[5..] != model {
                    return false;
                }
                matched = true;
            }
        }
    }
    if !matched || pid == 0x02c5 {
        return matched;
    }
    let Some((id, version)) = graphics() else {
        return false;
    };
    // Laptop PCI IDs only. A label containing "5070" is ambiguous with
    // the Ti. An unmatched GPU never inherits a zero version floor.
    let floor = match (pid, id) {
        (0x02c6, 0x2c19 | 0x2c59) => [0x98, 3, 0x5c, 0x40, 0x16],
        (0x02c6, 0x2c18 | 0x2c58) => [0x98, 3, 0x5c, 0x40, 0x15],
        (0x02c7, 0x2d18 | 0x2d58) => [0x98, 5, 0x31, 0x00, 0x50],
        (0x02c7, 0x2c19 | 0x2c59) => [0x98, 3, 0x5c, 0x40, 0x26],
        (0x02c7, 0x2c18 | 0x2c58) => [0x98, 3, 0x5c, 0x40, 0x25],
        _ => return false,
    };
    version_bytes(&version, 16).is_some_and(|v| v >= floor)
}

fn version_bytes<const N: usize>(text: &str, radix: u32) -> Option<[u8; N]> {
    let mut parts = text.trim().split('.');
    let mut value = [0; N];
    for byte in &mut value {
        let part = parts.next()?;
        if part.len() > 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(part, radix).ok()?;
    }
    (parts.next().is_none() && value != [0xff; N]).then_some(value)
}

#[cfg(target_os = "linux")]
fn system() -> Option<([u8; 2], [u8; 2])> {
    let root = std::path::Path::new("/sys/class/dmi/id");
    let read = |field: &str| version_bytes(&std::fs::read_to_string(root.join(field)).ok()?, 10);
    Some((read("bios_version")?, read("ec_firmware_release")?))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system() -> Option<([u8; 2], [u8; 2])> {
    None
}

#[cfg(windows)]
fn system() -> Option<([u8; 2], [u8; 2])> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemFirmwareTable, RSMB};
    // SAFETY: the first call only requests a length. The second receives
    // exactly that many writable bytes. Reject changes between the calls.
    unsafe {
        let size = GetSystemFirmwareTable(RSMB, 0, std::ptr::null_mut(), 0);
        if !(8..=4 * 1024 * 1024).contains(&size) {
            return None;
        }
        let mut data = vec![0; size as usize];
        if GetSystemFirmwareTable(RSMB, 0, data.as_mut_ptr(), size) != size {
            return None;
        }
        let len = u32::from_le_bytes(data[4..8].try_into().ok()?);
        if len != size - 8 {
            return None;
        }
        bios_record(&data[8..])
    }
}

// SMBIOS type 0, version string index at 05h and EC major/minor at
// 16h/17h. Skip unrelated records without decoding serials or UUIDs.
#[cfg(any(windows, test))]
fn bios_record(mut data: &[u8]) -> Option<([u8; 2], [u8; 2])> {
    while let [kind, size @ 4..=255, ..] = data {
        let fields = data.get(..usize::from(*size))?;
        let strings = &data[fields.len()..];
        let end = strings.windows(2).position(|s| s == [0, 0])?;
        match *kind {
            0 => {
                let ec = fields.get(0x16..=0x17)?.try_into().ok()?;
                let index = usize::from(fields[5].checked_sub(1)?);
                let value = strings[..end].split(|b| *b == 0).nth(index)?;
                return Some((version_bytes(std::str::from_utf8(value).ok()?, 10)?, ec));
            }
            127 => break,
            _ => data = &strings[end + 2..],
        }
    }
    None
}

#[cfg(test)]
std::thread_local! {
    pub(super) static SIMULATED: std::cell::Cell<Option<u16>> = const { std::cell::Cell::new(None) };
}

pub(super) fn verified(pid: u16) -> bool {
    if !required(pid) {
        return false;
    }
    #[cfg(test)]
    if SIMULATED.get() == Some(pid) {
        return true;
    }
    !crate::TEST_SUPPORT
        && eligible(
            pid,
            panel::model_labels().chain(panel::system_sku()),
            system(),
            sensors::video_bios,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bios_parser_requires_complete_firmware_fields_and_the_named_string() {
        let mut data = vec![0; 24];
        data[1] = 24;
        data[5] = 2;
        data[22..24].copy_from_slice(&[1, 9]);
        data.extend_from_slice(b"TEST\x002.02\x00\x00");
        assert_eq!(bios_record(&data), Some(([2, 2], [1, 9])));
        for n in 0..data.len() {
            assert_eq!(bios_record(&data[..n]), None);
        }
        data[5] = 0;
        assert_eq!(bios_record(&data), None);
        data[5] = 3;
        assert_eq!(bios_record(&data), None);
        data[1] = 23;
        assert_eq!(bios_record(&data), None);
    }

    #[test]
    fn applies_each_component_floor_on_only_the_matching_board_and_gpu() {
        for (pid, model, bios, ec, gpu, vbios, old) in [
            (0x02c5, "0530", [1, 6], [1, 3], 0, "", ""),
            (
                0x02c6,
                "0528",
                [2, 2],
                [1, 9],
                0x2c19,
                "98.03.5C.40.16",
                "98.03.5C.40.15",
            ),
            (
                0x02c6,
                "0528",
                [2, 2],
                [1, 9],
                0x2c58,
                "98.3.5c.40.15",
                "98.03.5c.40.14",
            ),
            (
                0x02c7,
                "0529",
                [4, 1],
                [1, 6],
                0x2d18,
                "98.5.31.00.50",
                "98.05.31.00.4f",
            ),
            (
                0x02c7,
                "0529",
                [4, 1],
                [1, 6],
                0x2c59,
                "98.03.5C.40.26",
                "98.03.5c.40.25",
            ),
            (
                0x02c7,
                "0529",
                [4, 1],
                [1, 6],
                0x2c18,
                "98.3.5c.40.25",
                "98.03.5c.40.24",
            ),
        ] {
            let board = format!("Blade RZ09-{model}X");
            let video = || (gpu != 0).then(|| (gpu, vbios.into()));
            let check = |b, e| eligible(pid, [board.clone()], Some((b, e)), video);
            assert!(check(bios, ec));
            assert!(!check([bios[0], bios[1] - 1], ec));
            assert!(!check(bios, [ec[0], ec[1] - 1]));
            assert!(!check(bios, [255, 255]));
            let sys = Some((bios, ec));
            assert!(!eligible(pid, [board.clone()], None, video));
            assert!(!eligible(pid, ["Generic".into()], sys, video));
            assert!(!eligible(
                pid,
                [board.clone(), "RZ09-0483".into()],
                sys,
                video
            ));
            if gpu != 0 {
                let suitable =
                    |id, s: &str| eligible(pid, [board.clone()], sys, || Some((id, s.into())));
                assert!(!eligible(pid, [board.clone()], sys, || None));
                assert!(!suitable(0x2f18, vbios));
                for malformed in [
                    old,
                    "",
                    "98.3.5c.40",
                    "FF.FF.FF.FF.FF",
                    "98.3.5c.40.27.1",
                    "99.3.5g.40.26",
                ] {
                    assert!(!suitable(gpu, malformed));
                }
            }
        }
    }
}

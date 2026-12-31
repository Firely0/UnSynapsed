//! Device key mapping (DKM) snapshots. The same code can name different keys on
//! different models. These codes are never addresses for onboard writes.

// The legacy mice and lighting accessories can share interface zero with
// configuration traffic. Still require the exact DKM input descriptor.
pub(crate) fn input_interface(pid: u16, interface: i32) -> bool {
    if let Some(expected) = tap_interface(pid) {
        return interface == expected;
    }
    if crate::catalog::switchblade::supported(pid) {
        return interface == 1;
    }
    interface != 0
        || crate::catalog::levels::outputs::supported(pid)
        || matches!(pid, 0x0046 | 0x005c | 0x0f59 | 0x0f5c)
}

pub(super) fn tap_interface(pid: u16) -> Option<i32> {
    match pid {
        0x056a => Some(2),
        0x056f | 0x058e | 0x05a6 => Some(3),
        _ => None,
    }
}

pub fn code(model: u16, id: &str) -> Option<u8> {
    if crate::catalog::switchblade::supported(model) {
        // The dynamic LCD keys emit 04 50 through 04 59 on the secondary
        // HID interface. The same bytes are media keys on other products.
        return crate::catalog::switchblade::LAYOUT
            .buttons
            .iter()
            .position(|button| button.id == id)
            .map(|i| 0x50 + i as u8);
    }
    match (model, id) {
        (0x0046 | 0x005c, "DKM_M_01") => Some(0x20),
        (0x0046 | 0x005c, "DKM_M_02") => Some(0x21),
        // The tilt directions have the opposite order from their IDs.
        (0x0046, "DKM_M_03") => Some(0x23),
        (0x0046, "DKM_M_04") => Some(0x22),
        // On the dock, the unavailable long-press action shares the same
        // raw code. Only the editable layout entry can own this button.
        (0x0f59, "DKM_5C") | (0x0f5c, "CYCLE_CHROMA_EFFECT") => Some(0x5c),
        (0x02c5..=0x02c7 | 0x02e0 | 0x02e1, "DKM_D2") => Some(0xd2),
        (0x02c6 | 0x02c7 | 0x02e0 | 0x02e1, "DKM_03") => Some(3),
        (0x02c6 | 0x02c7 | 0x02e0 | 0x02e1, "DKM_D3" | "DKM_D4") => {
            u8::from_str_radix(&id[4..], 16).ok()
        }
        (
            0x02c7 | 0x02e1,
            "DKM_D5" | "DKM_D6" | "DKM_D7" | "DKM_D8" | "DKM_D9" | "DKM_DA" | "DKM_DB" | "DKM_DC"
            | "DKM_DD",
        ) => u8::from_str_radix(&id[4..], 16).ok(),
        (0x02c7 | 0x02e1, "DKM_M_01" | "DKM_M_02" | "DKM_M_03" | "DKM_M_04") => {
            Some(0x24 + (id.as_bytes()[7] - b'1'))
        }
        (
            0x0203 | 0x0221 | 0x0293,
            "DKM_M_01" | "DKM_M_02" | "DKM_M_03" | "DKM_M_04" | "DKM_M_05",
        ) => Some(0x20 + id.as_bytes()[7] - b'1'),
        (0x0287 | 0x0293, "DKM_M_06") => Some(0x25),
        // BlackWidow Elite excludes all four media switches from firmware
        // mappings. Other BlackWidows can store them as keyboard switches.
        (0x0228 | 0x025d | 0x025e, "DKM_KBMK_01") => Some(0x54),
        (0x0228 | 0x025d | 0x025e, "DKM_KBMK_02") => Some(0x55),
        (0x0228 | 0x025d | 0x025e, "DKM_KBMK_03") => Some(0x53),
        (0x025e, "DKM_52")
        | (
            0x0228 | 0x025d | 0x028f | 0x0292 | 0x0295 | 0x0298 | 0x02a1 | 0x02a5 | 0x02f0,
            "DKM_KBMK_04",
        ) => Some(0x52),
        (0x025e | 0x028f | 0x02a1 | 0x02a3, "DKM_KBMK_05") => Some(0x50),
        (0x025e | 0x028f | 0x02a1 | 0x02a3, "DKM_KBMK_06") => Some(0x51),
        (0x02cc | 0x02d4, "DKM_D2") => Some(0xf6),
        (0x02c4 | 0x02cc | 0x02d4, "DKM_SB_247") | (0x02cd, "DKM_F7") => Some(0xf7),
        (0x02c4, "DKM_SB_251") => Some(0xfb),
        _ => None,
    }
}

/// The ordinary consumer report can identify a control during the initial
/// test. Seeing it during replacement means the action would run twice.
pub(super) fn media(code: u8) -> Option<i8> {
    match code {
        0x50 => Some(-1),
        0x51 => Some(1),
        0x52..=0x55 => Some((code - 0x50) as i8),
        _ => None,
    }
}

const DKM: u32 = 4;

fn snapshot_len(bytes: u32) -> bool {
    matches!(bytes, 15 | 21 | 47)
}

pub(crate) fn accepts_descriptor(desc: &[u8]) -> bool {
    accepts_snapshot(desc, DKM, snapshot_len)
}

/// Both legacy mouse bundles consume the array after report ID 4. Its
/// width belongs to the mouse's HID descriptor, not to a keyboard layout.
/// Only the explicitly mapped Razer buttons on these two models use it.
pub(super) struct MouseKeys(usize);

pub(super) fn legacy_mouse(pid: u16) -> bool {
    matches!(pid, 0x0046 | 0x005c)
}

pub(super) fn special_width(pid: u16, desc: &[u8]) -> Option<usize> {
    let mut count = 0;
    private_report(
        desc,
        DKM,
        |n| {
            count = n;
            snapshot_len(n) || (legacy_mouse(pid) && (1..=63).contains(&n))
        },
        false,
    )
    .then_some(count as usize)
}

impl MouseKeys {
    pub(super) fn simultaneous(&self) -> bool {
        self.0 >= 2
    }

    pub(super) fn layout(pid: u16, desc: &[u8]) -> Option<Self> {
        if !legacy_mouse(pid) {
            return None;
        }
        special_width(pid, desc).map(Self)
    }

    pub(super) fn decode<'a>(&self, report: &'a [u8]) -> Option<&'a [u8]> {
        self.payload(report, cfg!(windows))
    }

    fn payload<'a>(&self, report: &'a [u8], windows: bool) -> Option<&'a [u8]> {
        let (&id, data) = report.split_first()?;
        if u32::from(id) != DKM {
            return None;
        }
        let (keys, tail) = data.split_at_checked(self.0)?;
        // Windows can return the collection's full input buffer. The
        // legacy mice use a 16-byte keyboard endpoint. Only read keys
        // inside the declared array, never extra usages in its padding.
        (tail.is_empty() || (windows && report.len() == 16 && tail.iter().all(|&b| b == 0)))
            .then_some(keys)
    }
}

// Windows exposes the Generic Desktop / Undefined collection separately.
// Linux can return the entire interface, including unrelated collections.
// Check the owner and layout of the report, not just its ID somewhere in it.
pub(super) fn accepts_snapshot(desc: &[u8], report_id: u32, valid_len: fn(u32) -> bool) -> bool {
    private_report(desc, report_id, valid_len, false)
}

pub(super) fn private_report(
    mut desc: &[u8],
    report_id: u32,
    mut valid_len: impl FnMut(u32) -> bool,
    allow_vendor_page: bool,
) -> bool {
    let (mut page, mut usage) = (0, None);
    let mut multiple = false;
    let (mut id, mut bits, mut count) = (0, 0, 0);
    let mut depth = 0usize;
    let mut vendor_collection = false;
    let mut vendor_page = None;
    let mut found = false;
    while let Some((&tag, rest)) = desc.split_first() {
        let size = [0, 1, 2, 4][usize::from(tag & 3)];
        let Some((data, next)) = rest.split_at_checked(size) else {
            return false;
        };
        desc = next;
        let mut buf = [0; 4];
        buf[..size].copy_from_slice(data);
        let value = u32::from_le_bytes(buf);
        match tag {
            0x05..=0x07 => page = value,
            0x09..=0x0b => {
                multiple |= usage.is_some();
                usage = Some(if size == 4 {
                    (value >> 16, value & 0xffff)
                } else {
                    (page, value)
                });
            }
            0x19..=0x1b | 0x29..=0x2b => multiple = true,
            0x75..=0x77 => bits = value,
            0x85 => id = value,
            0x95..=0x97 => count = value,
            0xa1 => {
                if depth == 0 {
                    vendor_collection = value == 1 && !multiple && usage == Some((1, 0));
                    vendor_page = usage
                        .filter(|&(page, _)| {
                            allow_vendor_page
                                && value == 1
                                && !multiple
                                && (0xff00..=0xffff).contains(&page)
                        })
                        .map(|(page, _)| page);
                }
                depth += 1;
            }
            0xc0 if depth != 0 => depth -= 1,
            0x81..=0x83 if id == report_id => {
                let private = (vendor_collection && usage == Some((1, 3)) && value == 0)
                    || vendor_page.is_some_and(|p| {
                        usage.is_some_and(|(u, _)| u == p) && matches!(value, 0 | 2)
                    });
                if found || !private || depth != 1 || multiple || bits != 8 || !valid_len(count) {
                    return false;
                }
                found = true;
            }
            // None of these layouts require global push/pop or long items.
            0xa4 | 0xb4 | 0xfe | 0xc0 => return false,
            _ => (),
        }
        if tag & 0x0c == 0 {
            usage = None; // Local items apply only to the next main item.
            multiple = false;
        }
    }
    found && depth == 0
}

// Zero padding denotes empty positions. An all-zero payload is a release,
// while a different report must leave the previous snapshot intact.
pub fn decode(report: &[u8]) -> Option<&[u8]> {
    let (&id, keys) = report.split_first()?;
    (u32::from(id) == DKM && snapshot_len(keys.len().try_into().ok()?)).then_some(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [u8; 22] = [
        5, 1, 9, 0, 0xa1, 1, 0x85, 4, 9, 3, 0x15, 0, 0x26, 255, 0, 0x75, 8, 0x95, 21, 0x81, 0, 0xc0,
    ];

    #[test]
    fn legacy_mouse_snapshots_use_only_their_declared_private_array() {
        for pid in [0x005c, 0x0046] {
            for n in [1, 3, 7, 15, 21, 47, 63] {
                let mut desc = KEYS;
                desc[18] = n;
                let layout = MouseKeys::layout(pid, &desc).unwrap();
                assert_eq!(layout.simultaneous(), n > 1);
                let mut report = vec![0; n as usize + 1];
                report[0] = 4;
                report[1] = 0x21;
                assert_eq!(layout.decode(&report), Some(&report[1..]));
                assert_eq!(layout.decode(&report[1..]), None);
                assert_eq!(layout.decode(&report[..n as usize]), None);
                report.push(0);
                assert_eq!(layout.decode(&report), None);
            }
            for (index, byte) in [
                (3, 6),
                (3, 2),
                (7, 1),
                (7, 5),
                (9, 4),
                (18, 0),
                (18, 64),
                (20, 2),
            ] {
                let mut invalid = KEYS;
                invalid[index] = byte;
                assert!(MouseKeys::layout(pid, &invalid).is_none());
            }
            assert!(MouseKeys::layout(pid, &[KEYS, KEYS].concat()).is_none());
        }
        assert!(MouseKeys::layout(0x0228, &KEYS).is_none());
        assert!(MouseKeys::layout(0x0099, &KEYS).is_none());
    }

    #[test]
    fn windows_legacy_mouse_padding_must_be_empty_and_outside_the_private_array() {
        for pid in [0x0046, 0x005c] {
            let mut desc = KEYS;
            desc[18] = 7;
            let layout = MouseKeys::layout(pid, &desc).unwrap();
            let mut report = [0; 16];
            report[0] = 4;
            for key in [0x20, 0x21, 0] {
                report[1] = key;
                assert_eq!(layout.payload(&report, true), Some(&report[1..8]));
                assert_eq!(layout.payload(&report, false), None);
                assert_eq!(layout.payload(&report[..15], true), None);
            }
            report[8] = 0x20;
            assert_eq!(layout.payload(&report, true), None);
            report[8] = 0;
            report[0] = 1;
            assert_eq!(layout.payload(&report, true), None);
            desc[18] = 21;
            let wide = MouseKeys::layout(pid, &desc).unwrap();
            report[0] = 4;
            assert_eq!(wide.payload(&report, true), None);
        }
    }

    #[test]
    fn only_the_expected_input_array_can_supply_keys() {
        let mut keyboard = KEYS;
        keyboard[3] = 6;
        keyboard[7] = 1;
        let mut notifications = KEYS;
        notifications[7] = 5;
        for count in [15, 21, 47] {
            let mut dkm = KEYS;
            dkm[18] = count;
            assert!(accepts_descriptor(&dkm));
            assert!(accepts_descriptor(&[keyboard, dkm, notifications].concat()));
        }
        for (position, value) in [
            (3, 2),    // Mouse
            (3, 6),    // Keyboard
            (7, 8),    // Secondary device
            (9, 0x38), // Wheel
            (16, 1),
            (18, 0),
            (18, 20),
            (19, 0x91),
            (19, 0xb1),
            (20, 2),
        ] {
            let mut invalid = KEYS;
            invalid[position] = value;
            assert!(!accepts_descriptor(&invalid));
        }
        assert!(!accepts_descriptor(&[KEYS, KEYS].concat()));
        assert!(!accepts_descriptor(
            &[&KEYS[..8], &[9, 1], &KEYS[8..]].concat()
        ));
        assert!(!accepts_descriptor(&KEYS[..21]));
        assert!(!accepts_descriptor(&[KEYS.as_slice(), &[0x26, 0]].concat()));
    }

    #[test]
    fn distinguish_key_state_from_absent_or_malformed_reports() {
        let mut report = [0; 48];
        report[0] = 4;
        for len in 0..=report.len() {
            assert_eq!(
                decode(&report[..len]).is_some(),
                matches!(len, 16 | 22 | 48)
            );
        }
        report[1..3].copy_from_slice(&[1, 0x25]);
        assert_eq!(decode(&report), Some(&report[1..]));
        for id in [0, 1, 2, 3, 5, 8, 9] {
            report[0] = id;
            assert_eq!(decode(&report), None);
        }
    }

    #[test]
    fn shared_codes_do_not_make_fixed_controls_assignable() {
        assert_eq!(code(0x02cc, "DKM_D2"), Some(246));
        assert_eq!(code(0x02f0, "DKM_KB_XBOX"), None);
        assert_eq!(code(0x02cd, "DKM_F7"), Some(247));
        assert_eq!(code(0x02cd, "DKM_SB_247"), None);
        assert_eq!(code(0x02cc, "KEY_FN"), None);
        assert_eq!(code(0x02c4, "DKM_SB_65"), None);
    }
}

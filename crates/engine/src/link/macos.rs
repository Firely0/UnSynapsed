//! Decisions shared by IOHID and hardware-free tests. No device I/O here.
use crate::catalog::units::Unit;
use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Open,
    Seize,
    Send,
    Receive,
}

// <https://github.com/apple-oss-distributions/xnu/blob/main/iokit/IOKit/IOReturn.h>
// <https://github.com/apple-oss-distributions/IOHIDFamily/blob/main/IOHIDFamily/IOHIDLibUserClient.cpp>
// IOHIDLibUserClient::open can refuse keyboard seizure independently of
// permission to observe events. Never retry a seizure in shared mode.
pub(crate) fn check(
    status: i32,
    operation: Operation,
    can_listen: impl FnOnce() -> bool,
) -> Result<()> {
    let code = status as u32;
    let action = match operation {
        Operation::Open | Operation::Seize => "Cannot open HID device",
        Operation::Send => "IOHID feature request failed",
        Operation::Receive => "IOHID feature read failed",
    };
    let hint = match code {
        0 => return Ok(()),
        0xe000_02c1 | 0xe000_02e2 => {
            if operation == Operation::Seize {
                "macOS refused exclusive input access. The original controls remain active."
            } else if can_listen() {
                "macOS denied device access. Run without sudo and reconnect the device."
            } else {
                "macOS denied device access. Run without sudo and check Input Monitoring in Settings → Devices."
            }
        }
        0xe000_02c5 | 0xe000_02d5 => "Device is busy. Close other device controllers and retry.",
        0xe000_02c0 | 0xe000_02d7 | 0xe000_02d9 | 0xe000_02ed => {
            "Device unavailable. Reconnect it and refresh."
        }
        _ => bail!("{action}: IOHID 0x{code:08X}"),
    };
    bail!("{action}: IOHID 0x{code:08X}: {hint}")
}

/// IOHID may expose more than one collection on a USB interface. Never
/// infer a route from a size alone. Require a single unnumbered feature
/// field with the expected layout and reject unhandled HID global state.
pub(crate) fn feature(mut bytes: &[u8], required: Option<(u16, u16)>) -> bool {
    let mut size = 0;
    let mut count = 0;
    let mut depth = 0u32;
    let mut found = false;
    let mut page = None;
    let mut usage = None;
    let mut app = None;
    while let Some((&tag, rest)) = bytes.split_first() {
        let n = [0, 1, 2, 4][usize::from(tag & 3)];
        let Some(item) = rest.get(..n) else {
            return false;
        };
        bytes = &rest[n..];
        let value = item.iter().rev().fold(0u32, |v, b| v << 8 | u32::from(*b));
        match tag {
            0x05 | 0x06 => page = Some(value as u16),
            0x09 | 0x0a => usage = page.map(|p| (p, value as u16)),
            0x0b => usage = Some(((value >> 16) as u16, value as u16)),
            0x75..=0x77 => size = value,
            0x95..=0x97 => count = value,
            0xa1 if depth > 0 || value == 1 => {
                if depth == 0 {
                    app = usage;
                }
                depth += 1;
            }
            0xc0 if depth > 0 => depth -= 1,
            0xb1..=0xb3
                if depth > 0
                    && !found
                    && size == 8
                    && count == 90
                    && (required.is_none() || app == required) =>
            {
                found = true
            }
            // Input, Output, local items and other ordinary globals.
            0x81..=0x83 | 0x91..=0x93 if depth > 0 => {}
            _ if tag & 0x0c == 8 || (tag & 0x0c == 4 && tag < 0x70) => {}
            // Includes long items, report IDs, push/pop and malformed items.
            _ => return false,
        }
        if tag & 0x0c == 0 {
            usage = None;
        }
    }
    found && depth == 0
}

/// This tie-breaker only applies *after* an exact VID, PID and USB
/// interface match. A duplicate receiver, a replug, unknown report
/// sizes or another potential control must remain ambiguous.
pub(crate) fn unique_feature(
    pid: u16,
    candidates: impl Iterator<Item = (Option<Unit>, i32)>,
) -> Option<usize> {
    let mut unit = None;
    let mut choice = None;
    for (i, (physical, max)) in candidates.enumerate() {
        let physical = physical?;
        if physical.pid != pid || physical.bluetooth || unit.is_some_and(|u| u != physical) {
            return None;
        }
        unit = Some(physical);
        match max {
            90 if choice.is_none() => choice = Some(i),
            0..=89 => {}
            _ => return None,
        }
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_hid_calls_retain_the_code_and_only_check_monitoring_when_relevant() {
        use Operation::*;
        for action in [Open, Seize, Send, Receive] {
            check(0, action, || panic!()).unwrap();
            for (status, hint) in [
                (0xe000_02c5u32, "busy"),
                (0xe000_02d5, "busy"),
                (0xe000_02d7, "Reconnect"),
                (0xe000_02d9, "Reconnect"),
                (0xe000_02bc, "IOHID"),
            ] {
                let error = check(status as i32, action, || panic!())
                    .unwrap_err()
                    .to_string();
                assert!(error.contains(hint) && error.contains(&format!("0x{status:08X}")));
                assert!(!error.contains("Input Monitoring"));
            }
            for status in [0xe000_02c1u32, 0xe000_02e2] {
                for granted in [true, false] {
                    let error = check(status as i32, action, || {
                        assert_ne!(action, Seize);
                        granted
                    })
                    .unwrap_err()
                    .to_string();
                    assert!(error.contains(&format!("IOHID 0x{status:08X}")));
                    assert_eq!(error.contains("exclusive"), action == Seize);
                    assert_eq!(
                        error.contains("Input Monitoring"),
                        action != Seize && !granted
                    );
                    assert_eq!(error.contains("feature request"), action == Send);
                    assert_eq!(error.contains("feature read"), action == Receive);
                }
            }
        }
    }

    #[test]
    fn only_the_unnumbered_control_feature_can_resolve_ambiguous_collections() {
        // Consumer application descriptor, also used by catalog::units::feature.
        let field = [
            5, 12, 9, 1, 0xa1, 1, 6, 0, 0xff, 9, 2, 0x15, 0, 0x25, 1, 0x75, 8, 0x95, 90, 0xb1, 1,
            0xc0,
        ];
        assert!(feature(&field, None));
        assert!(feature(&field, Some((12, 1))));
        assert!(!feature(&field, Some((1, 3))));
        let compound = [&[5, 1, 9, 3, 0xa1, 1, 0xc0][..], &field].concat();
        assert!(feature(&compound, Some((12, 1))));
        assert!(!feature(&compound, Some((1, 3))));
        for i in 0..field.len() {
            assert!(!feature(&field[..i], None));
        }
        for (pos, value) in [(5, 0), (16, 7), (18, 89), (19, 0x81)] {
            let mut other = field;
            other[pos] = value;
            assert!(!feature(&other, None));
        }
        for extra in [&[0x85, 1][..], &[0xb1, 0], &[0xa4], &[0xfe, 2, 0]] {
            assert!(!feature(
                &[&field[..19], extra, &field[19..]].concat(),
                None
            ));
        }
        assert!(!feature(&[field, field].concat(), None));
    }

    #[test]
    fn never_use_a_feature_size_to_choose_between_attachments() {
        for pid in [0x025a, 0x025c, 0x0244] {
            let a = Some(Unit::new(pid, b"main", 1));
            let select = |other, max| unique_feature(pid, [(other, max), (a, 90)].into_iter());
            assert_eq!(select(a, 0), Some(1));
            assert_eq!(select(a, 16), Some(1));
            for other in [
                None,
                Some(Unit::new(pid, b"main", 2)),
                Some(Unit::new(pid, b"other", 1)),
                Some(Unit::paired(pid, b"main")),
                Some(Unit::new(0x025b, b"main", 1)),
            ] {
                assert_eq!(select(other, 0), None);
            }
            for max in [-1, 90, 91] {
                assert_eq!(select(a, max), None);
            }
        }
    }
}

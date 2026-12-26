//! IOHID formats for isolated keypad interfaces.
//! Reject other layouts and unknown positions instead of accepting ordinary
//! keyboard or pointer input. Linux uses the corresponding evdev frames.
use super::{DIRECTIONS, FIRST_DIRECTION, Snapshot};
use crate::catalog::onboard::keypad;
use anyhow::{Context, Result, ensure};

fn extended_bytes(pid: u16) -> usize {
    if pid == 0x244 { 24 } else { 16 }
}

pub(in crate::catalog::onboard::local::replacement) fn accepts(
    pid: u16,
    interface: usize,
    desc: &[u8],
) -> bool {
    if !keypad::supported(pid) {
        return false;
    }
    if keypad::side(pid) {
        return side_bytes(interface, desc).is_some();
    }
    match interface {
        0 => {
            desc.len() == 61
                && desc.starts_with(&[5, 1, 9, 6, 0xa1, 1, 5, 7, 0x19, 0xe0, 0x29, 0xe7])
                && desc
                    .windows(6)
                    .any(|data| data == [0x75, 8, 0x95, 6, 0x81, 0])
        }
        1 => {
            desc.len() == if pid == 0x244 { 186 } else { 159 }
                && desc.starts_with(&[5, 1, 9, 6, 0xa1, 1, 0x85, 1, 5, 7, 0x19, 0xe0, 0x29, 0xe7])
                && desc
                    .windows(6)
                    .any(|data| data == [0x75, 8, 0x95, (extended_bytes(pid) - 2) as u8, 0x81, 0])
        }
        2 => {
            desc.len() == 94
                && desc.starts_with(&[5, 1, 9, 2, 0xa1, 1, 9, 1, 0xa1, 0])
                && desc
                    .windows(6)
                    .any(|data| data == [0x75, 8, 0x95, 1, 0x81, 6])
                && desc.windows(4).any(|data| data == [5, 1, 9, 0x38])
        }
        _ => false,
    }
}

// Only a page 7 array of 8-bit usages. Match the first collection and
// the report ID. Never interpret another collection as a side button.
fn side_bytes(interface: usize, desc: &[u8]) -> Option<usize> {
    let rest = desc.strip_prefix(&[5, 1, 9, 6, 0xa1, 1])?;
    let rest = match interface {
        0 => rest,
        1 => rest.strip_prefix(&[0x85, 1])?,
        _ => return None,
    };
    if !rest.starts_with(&[5, 7, 0x19, 0xe0, 0x29, 0xe7]) {
        return None;
    }
    let first = &rest[..rest.iter().position(|&b| b == 0xc0)?];
    if first.contains(&0x85) {
        return None;
    }
    let mut sizes = first.windows(6).filter_map(|w| match w {
        [0x75, 8, 0x95, n, 0x81, 0] | [0x95, n, 0x75, 8, 0x81, 0] => Some(*n as usize),
        _ => None,
    });
    let n = sizes.next()?;
    if sizes.next().is_some() {
        return None;
    }
    match (interface, n) {
        (0, 6) | (1, 6..=22) => Some(n + 2),
        _ => None,
    }
}

pub(in crate::catalog::onboard::local::replacement) fn packet_len(
    pid: u16,
    source: usize,
    desc: &[u8],
) -> Option<usize> {
    if keypad::side(pid) {
        return side_bytes(source, desc);
    }
    accepts(pid, source, desc).then_some(if source == 1 { extended_bytes(pid) } else { 8 })
}

fn position(pid: u16, usage: u8) -> Option<u8> {
    keypad::switches(pid)
        .iter()
        .position(|&(_, key, _)| key == usage)
        .map(|i| i as u8)
        .or_else(|| {
            if keypad::side(pid) {
                return None;
            }
            DIRECTIONS
                .iter()
                .position(|&k| k == usage)
                .map(|i| i as u8 + FIRST_DIRECTION)
        })
}

pub(in crate::catalog::onboard::local::replacement) fn decode(
    pid: u16,
    interface: usize,
    report: &[u8],
) -> Result<Snapshot> {
    ensure!(keypad::supported(pid), "Not a supported USB keypad");
    let extended = if keypad::side(pid) {
        (8..=24).contains(&report.len())
    } else {
        report.len() == extended_bytes(pid)
    };
    let (modifiers, positions) = match (interface, report) {
        (0, [m, 0, rest @ ..]) if report.len() == 8 => (*m, rest),
        (1, [1, m, rest @ ..]) if extended => (*m, rest),
        (2, [button, _, _, steps, 0, 0, 0, 0]) if !keypad::side(pid) && button & !4 == 0 => {
            return Ok(Snapshot {
                held: u32::from(button & 4 != 0) << keypad::CLICK,
                steps: i16::from(*steps as i8),
            });
        }
        _ => anyhow::bail!("Unexpected keypad interface or packet length"),
    };
    ensure!(modifiers & !0x06 == 0, "Unrecognized keypad modifiers");
    let mut held = 0u32;
    for key in positions.iter().copied().filter(|&k| k != 0).chain(
        [225u8, 226]
            .into_iter()
            .filter(|k| modifiers & (1 << (*k - 224)) != 0),
    ) {
        let bit = 1u32 << position(pid, key).context("Unrecognized keypad position or rollover")?;
        ensure!(held & bit == 0, "Ambiguous keypad frame");
        held |= bit;
    }
    Ok(Snapshot { held, steps: 0 })
}

/// Poll one packet per interface per round. Draining the entire boot
/// queue before the extended queue can turn a mirrored tap into two.
pub(in crate::catalog::onboard::local::replacement) fn drain<D>(
    pid: u16,
    inputs: &[(usize, usize, D)],
    mut read: impl FnMut(&D, &mut [u8; 256]) -> Result<usize>,
    mut update: impl FnMut(usize, Snapshot) -> Result<()>,
) -> Result<()> {
    let mut buf = [0; 256];
    for _ in 0..32 {
        let mut any = false;
        for (source, len, device) in inputs {
            let n = read(device, &mut buf)?;
            if n == 0 {
                continue;
            }
            ensure!(
                n == *len && n <= buf.len(),
                "Keypad report does not match its USB descriptor"
            );
            update(*source, decode(pid, *source, &buf[..n])?)?;
            any = true;
        }
        if !any {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_pads_accept_only_the_descriptor_matching_the_button_source() -> Result<()> {
        for (pid, n) in [(0x50, 7), (0x53, 12)] {
            for source in [0, 1] {
                let mut d = vec![5, 1, 9, 6, 0xa1, 1];
                if source == 1 {
                    d.extend([0x85, 1])
                }
                let count = if source == 1 { 14 } else { 6 };
                d.extend([
                    5, 7, 0x19, 0xe0, 0x29, 0xe7, 0x75, 8, 0x95, count, 0x81, 0, 0xc0,
                ]);
                assert_eq!(packet_len(pid, source, &d), Some(usize::from(count) + 2));
                assert_eq!(packet_len(pid, 1 - source, &d), None);
                assert!(!accepts(pid, 2, &d));
                let mut report = vec![0; usize::from(count) + 2];
                report[0] = source as u8;
                for (i, k) in [30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46]
                    .into_iter()
                    .enumerate()
                {
                    report[2] = k;
                    if i < n {
                        assert_eq!(decode(pid, source, &report)?.held, 1 << i)
                    } else {
                        assert!(decode(pid, source, &report).is_err());
                    }
                }
                report[2] = 0x50;
                assert!(decode(pid, source, &report).is_err());
                assert!(decode(pid, 2, &[0; 8]).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn both_keypad_report_formats_agree_and_reject_unrelated_devices() -> Result<()> {
        for pid in [0x22b, 0x244] {
            for (i, &(_, usage, _)) in keypad::KEYS.iter().enumerate() {
                let mut boot = [0u8; 8];
                let mut ext = vec![0u8; extended_bytes(pid)];
                ext[0] = 1;
                if usage >= 224 {
                    boot[0] = 1 << (usage - 224);
                    ext[1] = boot[0];
                } else {
                    boot[2] = usage;
                    ext[2] = usage;
                }
                assert_eq!(decode(pid, 0, &boot)?.held, 1 << i);
                assert_eq!(decode(pid, 1, &ext)?.held, 1 << i);
                assert!(decode(pid, 0, &ext).is_err());
                assert!(decode(0x203, 0, &boot).is_err());
            }
            let b = [0, 0, 0x50, 0x52, 0, 0, 0, 0];
            assert_eq!(decode(pid, 0, &b)?.held, 5 << FIRST_DIRECTION);
            assert!(decode(pid, 0, &[0, 0, 1, 0, 0, 0, 0, 0]).is_err());
            assert!(decode(pid, 0, &[0, 0, 5, 0, 0, 0, 0, 0]).is_err());
            assert!(decode(pid, 2, &[0, 0, 0, 0, 1, 0, 0, 0]).is_err());
            let m = decode(pid, 2, &[4, 0, 0, 255, 0, 0, 0, 0])?;
            assert_eq!((m.held, m.steps), (1 << keypad::CLICK, -1));
        }
        Ok(())
    }

    #[test]
    fn verify_expected_collections_before_seizure() {
        for pid in [0x22b, 0x244] {
            let mut boot = vec![
                5, 1, 9, 6, 0xa1, 1, 5, 7, 0x19, 0xe0, 0x29, 0xe7, 0x75, 8, 0x95, 6, 0x81, 0,
            ];
            boot.resize(61, 0);
            let mut ext = vec![
                5,
                1,
                9,
                6,
                0xa1,
                1,
                0x85,
                1,
                5,
                7,
                0x19,
                0xe0,
                0x29,
                0xe7,
                0x75,
                8,
                0x95,
                (extended_bytes(pid) - 2) as u8,
                0x81,
                0,
            ];
            ext.resize(if pid == 0x244 { 186 } else { 159 }, 0);
            let mut wheel = vec![
                5, 1, 9, 2, 0xa1, 1, 9, 1, 0xa1, 0, 5, 1, 9, 0x38, 0x75, 8, 0x95, 1, 0x81, 6,
            ];
            wheel.resize(94, 0);
            for (i, d) in [&boot, &ext, &wheel].into_iter().enumerate() {
                assert!(accepts(pid, i, d));
                assert!(!accepts(0x2eb, i, d));
                assert!(!accepts(pid, (i + 1) % 3, d));
                assert!(!accepts(pid, i, &d[1..]));
            }
        }
    }
}

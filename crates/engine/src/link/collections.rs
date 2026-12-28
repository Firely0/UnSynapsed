//! Control collection selection shared by IOHID and Windows HID.
//! Inspect only descriptors from the already matched USB interface.
use crate::catalog::units::Unit;

/// A USB device may expose more than one collection on a USB interface. Never
/// infer a route from a size alone. Require a single unnumbered feature
/// field with the expected layout and reject unhandled HID global state.
pub(crate) fn feature_bytes(mut bytes: &[u8], required: Option<(u16, u16)>) -> Option<i32> {
    let mut size = 0;
    let mut count = 0;
    let mut depth = 0u32;
    let mut found = false;
    let mut input = false;
    let mut page = None;
    let mut usage = None;
    let mut app = None;
    while let Some((&tag, rest)) = bytes.split_first() {
        let n = [0, 1, 2, 4][usize::from(tag & 3)];
        let item = rest.get(..n)?;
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
            0x81..=0x83 if depth > 0 => {
                input |= (required.is_none() || app == required) && size > 0 && count > 0;
            }
            0x91..=0x93 if depth > 0 => {}
            _ if tag & 0x0c == 8 || (tag & 0x0c == 4 && tag < 0x70) => {}
            // Includes long items, report IDs, push/pop and malformed items.
            _ => return None,
        }
        if tag & 0x0c == 0 {
            usage = None;
        }
    }
    match (depth, found, input) {
        (0, true, _) => Some(90),
        (0, false, true) => Some(0),
        _ => None,
    }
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

/// Windows sometimes exposes both the feature carrier and a plain
/// pointer with the same VID, PID, interface and usage. HIDAPI obtains
/// the descriptor from preparsed data on the open handle. Send no
/// requests while resolving a tie. Return the very same verified handle.
#[cfg(windows)]
pub(super) fn receiver(
    api: &hidapi::HidApi,
    pid: u16,
    choices: [&hidapi::DeviceInfo; 2],
) -> anyhow::Result<Box<dyn super::Transport>> {
    use crate::catalog::units;
    use anyhow::{Context, ensure};
    const ERROR: &str = "Ambiguous USB receiver control collections";
    let mouse = (1, 2);
    ensure!(choices[0].path() != choices[1].path(), ERROR);
    let unit = units::unique_usb(pid)?;
    let device = units::Scope::Device(unit).run(|| -> anyhow::Result<_> {
        let mut handles = Vec::with_capacity(2);
        let mut lengths = Vec::with_capacity(2);
        for d in choices {
            ensure!(
                matches!(d.bus_type(), hidapi::BusType::Usb)
                    && (d.usage_page(), d.usage()) == mouse
                    && units::hid(d),
                ERROR
            );
            let device = units::open_hid(d, api)?;
            let opened = device.get_device_info()?;
            ensure!(
                opened.path() == d.path()
                    && opened.vendor_id() == 0x1532
                    && opened.product_id() == pid
                    && opened.interface_number() == d.interface_number()
                    && matches!(opened.bus_type(), hidapi::BusType::Usb)
                    && (opened.usage_page(), opened.usage()) == mouse
                    && units::hid(&opened),
                ERROR
            );
            let mut data = vec![0; hidapi::MAX_REPORT_DESCRIPTOR_SIZE];
            let n = device.get_report_descriptor(&mut data)?;
            ensure!(n < data.len(), ERROR);
            lengths.push((
                Some(unit),
                feature_bytes(&data[..n], Some(mouse)).context(ERROR)?,
            ));
            handles.push(device);
        }
        let index = unique_feature(pid, lengths.into_iter()).context(ERROR)?;
        Ok(handles.swap_remove(index))
    })?;
    ensure!(units::unique_usb(pid)? == unit, ERROR);
    Ok(Box::new(device))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(bytes: &[u8], required: Option<(u16, u16)>) -> bool {
        feature_bytes(bytes, required) == Some(90)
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
    fn a_pointer_can_carry_the_feature_but_an_input_only_pointer_cannot() {
        // Basilisk V3 Pro 00AB, two Mouse collections, 91 and 0 including
        // the Windows prefix. github.com/Gabrielfch/taskbar-battery-widget/issues/1
        let mouse = Some((1, 2));
        let data = [
            5, 1, 9, 2, 0xa1, 1, 9, 1, 0xa1, 0, 0x75, 8, 0x95, 4, 0x81, 2, 0xc0,
        ];
        let pointer = [&data[..], &[0xc0]].concat();
        let ctrl = [&data[..], &[6, 0, 255, 9, 2, 0x95, 90, 0xb1, 2, 0xc0]].concat();
        let unit = Some(Unit::new(0xab, b"usb", 1));
        let select = |a: &[u8], b: &[u8]| {
            unique_feature(
                0xab,
                [a, b]
                    .into_iter()
                    .map(|d| (unit, feature_bytes(d, mouse).unwrap_or(-1))),
            )
        };
        assert_eq!(select(&ctrl, &pointer), Some(0));
        assert_eq!(select(&pointer, &ctrl), Some(1));
        assert_eq!(select(&ctrl, &ctrl), None);
        assert_eq!(select(&pointer, &pointer), None);
        assert_eq!(feature_bytes(&ctrl, Some((0x59, 1))), None);
        for i in 0..pointer.len() {
            assert_eq!(select(&ctrl, &pointer[..i]), None);
        }
        for extra in [&[0x85, 1][..], &[0x95, 50, 0xb1, 2], &[0xa4], &[0xb1, 0]] {
            let other = [&data[..], extra, &[0xc0]].concat();
            assert_eq!(select(&ctrl, &other), None);
        }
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

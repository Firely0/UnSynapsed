//! Linux DKM input for the wired DeathAdder Elite and Mamba TE. Both have
//! an 8-byte mouse endpoint and a 16-byte keyboard-protocol endpoint on
//! interface 1. OpenRazer's razer_raw_event default case rewrites the latter's
//! report 04 to keyboard report 01 before hidraw sees it.
//! <https://github.com/openrazer/openrazer/blob/master/driver/razermouse_driver.c#L6475-L6530>
//! Never consume ordinary keyboard reports as a substitute.
use super::{linux_input, reports};
use crate::catalog::units::{self, Unit};
use anyhow::{Result, ensure};
use hidapi::{HidApi, HidDevice};

const DRIVER: &str = "OpenRazer converts the DPI buttons to function keys. Local playback needs the original button reports.";
const DENIED: &str = "Linux denied access to the DPI buttons. Open Settings > Devices > Linux device permissions and expand DPI button access.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Regular,
    Converted,
    Denied,
    Unavailable,
}

impl Access {
    fn warning(self) -> Option<&'static str> {
        match self {
            Self::Regular => None,
            Self::Converted => Some(DRIVER),
            Self::Denied => Some(DENIED),
            Self::Unavailable => Some(
                "Linux denied access to this mouse’s button reports. Check USB input permissions.",
            ),
        }
    }
}

fn classify(
    pid: u16,
    descriptor: &[u8],
    interface: i32,
    layout: Option<[u8; 3]>,
    driver: Option<&str>,
    denied: bool,
) -> Option<Access> {
    if !reports::legacy_mouse(pid) {
        return None;
    }
    let width = reports::special_width(pid, descriptor)?;
    // A different report width can still work with existing permissions.
    // Offer new permissions only for the confirmed 16-byte USB layout.
    Some(match (width, interface, layout, driver) {
        (15, _, Some([3, _, 1]), Some("razermouse")) => Access::Converted,
        (15, 1, Some([3, 0, 1]), Some("hid-generic")) if denied => Access::Denied,
        _ if denied => Access::Unavailable,
        _ => Access::Regular,
    })
}

fn status(unit: Unit) -> Option<Access> {
    if crate::TEST_SUPPORT || unit.bluetooth || !reports::legacy_mouse(unit.pid) {
        return None;
    }
    units::Scope::Device(unit).run(|| {
        let api = HidApi::new().ok()?;
        Some(
            linux_input::source(&api, unit.pid, classify)
                .ok()??
                .1
                .access,
        )
    })
}

pub(super) fn warning(unit: Unit) -> Option<&'static str> {
    status(unit)?.warning()
}

pub(crate) fn permission_check(unit: Unit) -> Option<impl FnOnce() -> bool> {
    (!crate::TEST_SUPPORT && !unit.bluetooth && reports::legacy_mouse(unit.pid))
        .then_some(move || status(unit) == Some(Access::Denied))
}

pub(super) fn open(pid: u16) -> Result<Vec<(HidDevice, Vec<u8>)>> {
    let unit = units::unique_usb(pid)?;
    let devices = units::Scope::Device(unit).run(|| -> Result<_> {
        let api = HidApi::new()?;
        let Some((d, input)) = linux_input::source(&api, pid, classify)? else {
            return Ok(Vec::new());
        };
        if let Some(warning) = input.access.warning() {
            anyhow::bail!(warning);
        }
        let device = linux_input::open(&api, d, &input, classify)?;
        Ok(vec![(device, input.descriptor)])
    })?;
    ensure!(units::unique_usb(pid)? == unit, "Input connection changed");
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Private Desktop/Undefined, report 04, usage 03, 15 byte array.
    const KEYS: [u8; 17] = [
        5, 1, 9, 0, 0xa1, 1, 0x85, 4, 9, 3, 0x75, 8, 0x95, 15, 0x81, 0, 0xc0,
    ];

    #[test]
    fn dpi_permission_requires_the_specific_generic_mouse_endpoint() {
        let layout = Some([3, 0, 1]);
        let generic = Some("hid-generic");
        for pid in [0x005c, 0x0046] {
            assert_eq!(
                classify(pid, &KEYS, 1, layout, generic, true),
                Some(Access::Denied)
            );
            assert_eq!(
                classify(pid, &KEYS, 1, layout, generic, false),
                Some(Access::Regular)
            );
            for denied in [true, false] {
                let state = classify(pid, &KEYS, 1, layout, Some("razermouse"), denied).unwrap();
                assert_eq!(state.warning(), Some(DRIVER));
            }
            for (index, shape, driver) in [
                (0, layout, generic),
                (2, layout, generic),
                (1, None, generic),
                (1, Some([3, 1, 1]), generic),
                (1, Some([3, 0, 2]), generic),
                (1, layout, None),
                (1, layout, Some("unknown")),
            ] {
                assert_eq!(
                    classify(pid, &KEYS, index, shape, driver, true),
                    Some(Access::Unavailable)
                );
            }
            let mut short = KEYS;
            short[13] = 7;
            assert_eq!(
                classify(pid, &short, 1, layout, generic, true),
                Some(Access::Unavailable)
            );
            assert_eq!(
                classify(pid, &short, 1, layout, generic, false),
                Some(Access::Regular)
            );
            for (i, value) in [(3, 6), (7, 1), (7, 5), (9, 6), (13, 0)] {
                let mut other = KEYS;
                other[i] = value;
                assert_eq!(classify(pid, &other, 1, layout, generic, true), None);
            }
            let mut keyboard = [0; 16];
            keyboard[0] = 1;
            keyboard[2] = 0x68;
            assert_eq!(
                reports::MouseKeys::layout(pid, &KEYS)
                    .unwrap()
                    .decode(&keyboard),
                None
            );
        }
        for pid in [0x0228, 0x0072, 0x00a7, 0xffff] {
            assert_eq!(classify(pid, &KEYS, 1, layout, generic, true), None);
        }
    }
}

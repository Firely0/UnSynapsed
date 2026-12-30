//! Mouse settings and the private button array can be on different nodes.
//! Only an explicit check or an existing link can offer the optional rule.
use super::super::{linux_input, reports};
use super::Problem;
use crate::catalog::units::access::MouseButtons;
use hidapi::{HidApi, HidDevice};

#[derive(PartialEq, Eq, Debug)]
enum Access {
    Read,
    MayConvert,
    Denied(Option<MouseButtons>),
}

fn classify(
    pid: u16,
    descriptor: &[u8],
    interface: i32,
    layout: Option<[u8; 3]>,
    driver: Option<&str>,
    denied: bool,
) -> Option<Access> {
    if !(super::supported_mouse(pid) || super::shared_receiver(pid))
        || interface <= 0
        || !reports::accepts_snapshot(descriptor, 4, |n| n == 15)
    {
        return None;
    }
    if denied {
        let rule = layout
            .filter(|_| driver == Some("hid-generic"))
            .and_then(|shape| MouseButtons::for_hypershift(pid, interface, shape));
        return Some(Access::Denied(rule));
    }
    // Some versions of razermouse rewrite report 04 before hidraw.
    // A readable original is still valid. Never fall back to report 01.
    Some(
        if driver == Some("razermouse") && matches!(layout, Some([3, _, 1])) {
            Access::MayConvert
        } else {
            Access::Read
        },
    )
}

pub(in super::super) fn open(pid: u16) -> Result<(HidDevice, Option<Problem>), Problem> {
    let api = HidApi::new().map_err(|_| Problem::Open)?;
    let (d, input) = linux_input::source(&api, pid, classify)
        .map_err(|_| Problem::Open)?
        .ok_or(Problem::Open)?;
    let hint = match input.access {
        Access::Denied(rule) => return Err(Problem::Denied(rule)),
        Access::Read => None,
        Access::MayConvert => Some(Problem::Driver),
    };
    let dev = linux_input::open(&api, d, &input, classify).map_err(|_| Problem::Open)?;
    Ok((dev, hint))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn array(id: u8) -> [u8; 17] {
        [
            5, 1, 9, 0, 0xa1, 1, 0x85, id, 9, 3, 0x75, 8, 0x95, 15, 0x81, 0, 0xc0,
        ]
    }

    #[test]
    fn permission_is_for_the_observed_button_interface_only() {
        // Interface 01 can include a normal keyboard and more private
        // arrays. Do not require or interpret their contents.
        let keyboard = [
            5, 1, 9, 6, 0xa1, 1, 0x85, 1, 5, 7, 0x75, 8, 0x95, 14, 0x81, 0, 0xc0,
        ];
        let reports = [keyboard, array(4), array(5), array(8), array(9)].concat();
        for pid in [0xe7, 0xe8, 0xb3, 0xf1, 0xd3, 0xeb] {
            let shape = Some([3, 0, 1]);
            let generic = Some("hid-generic");
            let Some(Access::Denied(Some(rule))) = classify(pid, &reports, 1, shape, generic, true)
            else {
                panic!("missing button rule for {pid:04X}")
            };
            let cmd = rule.command();
            for part in [
                r#"DRIVERS=="hid-generic""#,
                r#"ATTRS{bInterfaceClass}=="03""#,
                r#"ATTRS{bInterfaceSubClass}=="00""#,
                r#"ATTRS{bInterfaceNumber}=="01""#,
                r#"ATTRS{bInterfaceProtocol}=="01""#,
                r#"ATTRS{idVendor}=="1532""#,
            ] {
                assert!(cmd.contains(part));
            }
            assert_eq!(cmd.matches("TAG+=").count(), 1);
            assert!(cmd.contains(&format!(r#"ATTRS{{idProduct}}=="{pid:04x}""#)));
            assert!(cmd.contains(&format!("70-unsynapsed-{pid:04x}-hypershift.rules")));
            assert!(!cmd.contains("MODE=") && !cmd.contains("evdev"));
            assert_eq!(
                classify(pid, &reports, 1, shape, generic, false),
                Some(Access::Read)
            );
            assert_eq!(
                classify(pid, &reports, 1, shape, Some("razermouse"), false),
                Some(Access::MayConvert)
            );
            assert_eq!(
                classify(pid, &reports, 1, shape, Some("razermouse"), true),
                Some(Access::Denied(None))
            );
            assert_eq!(classify(pid, &reports, 0, shape, generic, true), None);
            for invalid in [None, Some([3, 1, 2]), Some([0xff, 0, 1])] {
                assert_eq!(
                    classify(pid, &reports, 1, invalid, generic, true),
                    Some(Access::Denied(None))
                );
            }
        }
        let mut wide = array(4);
        wide[13] = 21;
        for unrelated in [
            keyboard.to_vec(),
            array(8).to_vec(),
            wide.to_vec(),
            [array(4); 2].concat(),
        ] {
            assert!(
                classify(
                    0xe7,
                    &unrelated,
                    1,
                    Some([3, 0, 1]),
                    Some("hid-generic"),
                    true
                )
                .is_none()
            );
        }
        assert!(MouseButtons::for_hypershift(0xe7, 3, [3, 0, 1]).is_none());
        for pid in [0x022b, 0x028d, 0x00a7, 0xffff] {
            for denied in [true, false] {
                assert_eq!(
                    classify(
                        pid,
                        &reports,
                        1,
                        Some([3, 0, 1]),
                        Some("hid-generic"),
                        denied
                    ),
                    None
                );
            }
        }
    }
}

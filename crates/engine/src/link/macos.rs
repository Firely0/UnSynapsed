//! Decisions shared by IOHID and hardware-free tests. No device I/O here.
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
}

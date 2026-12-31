//! Decisions shared by IOHID and hardware-free tests. No device I/O here.
use anyhow::{Result, bail};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Only for a seized input collection. Vendor control and ordinary
/// discovery do not require global event permissions. IOHID still decides
/// whether to grant exclusivity. A revoked grant ends the current lease.
#[derive(Clone, Copy)]
pub(crate) struct Grants {
    pub listen: bool,
    pub post: bool,
}

pub(crate) struct Exclusive {
    initial: Grants,
    checked: Cell<Instant>,
    revoked: Cell<bool>,
}

impl Exclusive {
    pub(crate) fn new(initial: Grants, now: Instant) -> Self {
        Self {
            initial,
            checked: Cell::new(now),
            revoked: Cell::new(false),
        }
    }

    pub(crate) fn check(&self, now: Instant, read: impl FnOnce() -> Grants) -> Result<()> {
        if self.revoked.get() {
            bail!("Input device changed");
        }
        if now.saturating_duration_since(self.checked.get()) < Duration::from_millis(250) {
            return Ok(());
        }
        let current = read();
        if self.initial.listen && !current.listen {
            self.revoked.set(true);
            bail!("Allow Input Monitoring to use game controls.");
        }
        if self.initial.post && !current.post {
            self.revoked.set(true);
            bail!("To send local shortcuts, request Accessibility in Settings → Devices.");
        }
        self.checked.set(now);
        Ok(())
    }
}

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

/// IOHID omits the leading zero report ID counted by HIDAPI. Normalize
/// only the error length so Link can recognize the same short transfer.
/// Call after a successful IOHID status, never for numbered reports.
pub(crate) fn check_unnumbered_size(len: isize) -> Result<()> {
    match len {
        90 => Ok(()),
        0..90 => Err(anyhow::Error::new(super::ShortReply(len as usize + 1))
            .context("IOHID feature read failed")),
        _ => bail!("IOHID feature read failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unnumbered_iohid_counts_only_the_body_and_never_accepts_a_fragment() {
        use crate::link::ShortReply;
        check_unnumbered_size(90).unwrap();
        for n in 0..90 {
            let err = check_unnumbered_size(n).unwrap_err();
            assert_eq!(err.to_string(), "IOHID feature read failed");
            assert_eq!(err.downcast_ref::<ShortReply>().unwrap().0, n as usize + 1);
        }
        for n in [-1, 91, isize::MAX] {
            assert!(!check_unnumbered_size(n).unwrap_err().is::<ShortReply>());
        }
    }

    #[test]
    fn revocation_ends_an_exclusive_lease_without_adding_a_grant_requirement_for_other_io() {
        let granted = Grants {
            listen: true,
            post: true,
        };
        let denied = Grants {
            listen: false,
            post: false,
        };
        let now = Instant::now();
        let later = now + Duration::from_millis(250);
        let native = Exclusive::new(denied, now);
        native.check(later, || denied).unwrap();
        for (current, hint) in [
            (
                Grants {
                    listen: false,
                    ..granted
                },
                "Input Monitoring",
            ),
            (
                Grants {
                    post: false,
                    ..granted
                },
                "Accessibility",
            ),
        ] {
            let lease = Exclusive::new(granted, now);
            lease.check(now, || panic!("rate limited")).unwrap();
            assert!(
                lease
                    .check(later, || current)
                    .unwrap_err()
                    .to_string()
                    .contains(hint)
            );
            assert!(lease.check(later, || granted).is_err());
            Exclusive::new(granted, later)
                .check(later, || granted)
                .unwrap();
        }
    }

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

//! Tartarus V2 Pro. The report switch is global, while the digital mapping
//! mode uses the fixed runtime profile 1. Neither stores individual directions.
use super::Link;
use anyhow::{Result, bail, ensure};

pub const PID: u16 = 0x02eb;
const TX: u8 = 0;
const PROFILE: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    report: u8,
    mapping: u8,
}

pub fn read(l: &mut Link) -> Result<State> {
    ensure!(l.pid == PID, "Unsupported thumbstick interface");
    let report = l.request(TX, 2, 0xb8, 1, &[])?;
    let &[report @ 0..=1] = report.as_slice() else {
        bail!("Invalid thumbstick report mode");
    };
    let mapping = l.request(TX, 2, 0xb9, 2, &[PROFILE])?;
    let &[PROFILE, mapping @ 0..=2] = mapping.as_slice() else {
        bail!("Invalid thumbstick mapping mode or profile");
    };
    Ok(State { report, mapping })
}

impl State {
    pub fn mode(self) -> Option<u8> {
        (self.report == u8::from(self.mapping != 0)).then_some(self.mapping)
    }

    pub fn label(&self) -> &'static str {
        match (self.report, self.mapping) {
            (0, 0) => "Analog",
            (1, 1) => "4-way",
            (1, 2) => "8-way",
            _ => "Mixed",
        }
    }

    pub fn apply(&self, l: &mut Link, mode: u8) -> Result<Self> {
        ensure!(mode <= 2, "Unknown thumbstick mode");
        let target = Self {
            report: u8::from(mode != 0),
            mapping: mode,
        };
        ensure!(
            read(l)? == *self,
            "Thumbstick mode changed since review. Refresh and try again."
        );
        let mut attempted = *self;
        if let Err(error) = Self::write(l, &mut attempted, target) {
            if attempted == *self {
                return Err(error);
            }
            // A timed-out SET may have succeeded. Never undo a matching
            // change to a field whose SET was refused or never sent.
            let restored = read(l).and_then(|mut now| {
                ensure!(
                    (now.report == self.report || now.report == attempted.report)
                        && (now.mapping == self.mapping || now.mapping == attempted.mapping),
                    "Another controller changed the thumbstick mode"
                );
                Self::write(l, &mut now, *self)
            });
            return Err(match restored {
                Ok(()) => error.context("Previous thumbstick mode restored"),
                Err(reason) => error.context(format!(
                    "Could not verify restoration of the previous thumbstick mode. {reason:#}"
                )),
            });
        }
        Ok(target)
    }

    fn write(l: &mut Link, attempted: &mut Self, target: Self) -> Result<()> {
        let mut now = *attempted;
        if now.report != target.report {
            l.set_tracked(TX, (2, 0x38), &[target.report], || {
                attempted.report = target.report;
            })?;
            now = read(l)?;
            ensure!(
                now.report == target.report,
                "Thumbstick report mode did not change"
            );
            ensure!(
                now.mapping == attempted.mapping || now.mapping == target.mapping,
                "Thumbstick mapping changed during the write"
            );
        }
        if now.mapping != target.mapping {
            l.set_tracked(TX, (2, 0x39), &[PROFILE, target.mapping], || {
                attempted.mapping = target.mapping;
            })?;
            now = read(l)?;
        }
        ensure!(
            now == target,
            "Thumbstick mode did not match the requested setting"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{DeviceStatus, Transport};
    use std::{cell::RefCell, rc::Rc};

    enum Reply {
        Lost,
        Status(u8),
        SetMapping { value: u8, status: u8 },
    }

    struct Keypad {
        state: State,
        writes: Rc<RefCell<Vec<u8>>>,
        once: Option<(u8, Reply)>,
        reply: [u8; 90],
    }

    impl Transport for Keypad {
        fn send(&mut self, req: &[u8; 90]) -> Result<()> {
            assert_eq!((req[1], req[6]), (0, 2));
            self.reply = *req;
            match (req[7], &req[8..8 + usize::from(req[5])]) {
                (0xb8, [0]) => self.reply[8] = self.state.report,
                (0xb9, [1, 0]) => self.reply[9] = self.state.mapping,
                (0x38, [value]) => self.state.report = *value,
                (0x39, [1, value]) => self.state.mapping = *value,
                _ => panic!("Unexpected thumbstick command"),
            }
            if req[7] < 0x80 {
                self.writes.borrow_mut().push(req[7]);
            }
            self.reply[0] = 2;
            self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }

        fn recv(&mut self) -> Result<[u8; 90]> {
            if let Some((_, reply)) = self.once.take_if(|(op, _)| *op == self.reply[7]) {
                self.reply[0] = match reply {
                    Reply::Lost => bail!("Lost reply"),
                    Reply::Status(status) => status,
                    Reply::SetMapping { value, status } => {
                        self.state.mapping = value;
                        status
                    }
                };
            }
            Ok(self.reply)
        }
    }

    fn keypad(report: u8, mapping: u8, once: Option<(u8, Reply)>) -> (Link, Rc<RefCell<Vec<u8>>>) {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let io = Box::new(Keypad {
            state: State { report, mapping },
            writes: writes.clone(),
            once,
            reply: [0; 90],
        });
        (Link { pid: PID, io }, writes)
    }

    #[test]
    fn switching_checks_the_snapshot_and_writes_only_changes() -> Result<()> {
        let (mut l, writes) = keypad(0, 0, None);
        let analog = read(&mut l)?;
        assert_eq!(analog.label(), "Analog");
        assert!(analog.apply(&mut l, 3).is_err());
        let four = analog.apply(&mut l, 1)?;
        assert_eq!(four.label(), "4-way");
        assert!(analog.apply(&mut l, 2).is_err());
        let eight = four.apply(&mut l, 2)?;
        assert_eq!(eight.label(), "8-way");
        assert_eq!(eight.apply(&mut l, 2)?, eight);
        assert_eq!(eight.apply(&mut l, 0)?, analog);
        l.pid = 0x0244;
        assert!(analog.apply(&mut l, 1).is_err());
        assert_eq!(&*writes.borrow(), &[0x38, 0x39, 0x39, 0x38, 0x39]);
        Ok(())
    }

    #[test]
    fn both_commands_recover_from_a_lost_acknowledgment() -> Result<()> {
        for op in [0x38, 0x39] {
            let (mut l, writes) = keypad(0, 0, Some((op, Reply::Lost)));
            let before = read(&mut l)?;
            assert!(before.apply(&mut l, 2).is_err());
            assert_eq!(read(&mut l)?, before);
            assert_eq!(writes.borrow().len(), if op == 0x38 { 2 } else { 4 });
        }
        Ok(())
    }

    #[test]
    fn refused_writes_do_not_own_matching_thumbstick_changes() -> Result<()> {
        // The mock applies our target before returning an error, as if
        // another editor had selected the same value.
        for (report, mapping, expected) in [
            (0, 0, &[0x38][..]),
            (0, 0, &[0x38, 0x39]),
            (1, 1, &[0x39]),
            (0, 2, &[0x38]),
        ] {
            let op = *expected.last().unwrap();
            for status in [3, 4, 5] {
                let (mut l, writes) = keypad(report, mapping, Some((op, Reply::Status(status))));
                let before = read(&mut l)?;
                let err = before.apply(&mut l, 2).unwrap_err();
                let now = read(&mut l)?;
                if status == 4 {
                    assert_eq!(now, before);
                } else {
                    assert_eq!(now.report, 1);
                    assert_eq!(now.mapping, if op == 0x39 { 2 } else { mapping });
                    assert_eq!(writes.borrow().as_slice(), expected);
                }
                assert_eq!(
                    err.downcast_ref::<DeviceStatus>()
                        .and_then(|s| s.code_for(PID)),
                    Some(status),
                    "{err:#}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_mapping_already_in_place_is_neither_resent_nor_undone() -> Result<()> {
        for status in [2, 4] {
            let reply = Reply::SetMapping { value: 2, status };
            let (mut l, writes) = keypad(0, 0, Some((0x38, reply)));
            let result = read(&mut l)?.apply(&mut l, 2);
            assert_eq!(result.is_ok(), status == 2);
            assert_eq!(read(&mut l)?.mode(), Some(2));
            assert_eq!(&*writes.borrow(), &[0x38]);
        }
        Ok(())
    }

    #[test]
    fn unrecognized_mode_bytes_never_trigger_a_repair() {
        for (report, mapping) in [(2, 0), (1, 3)] {
            let (mut link, writes) = keypad(report, mapping, None);
            assert!(read(&mut link).is_err());
            assert!(writes.borrow().is_empty());
        }
    }
}

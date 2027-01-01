//! The competing editor can choose exactly the value just reviewed.
use super::*;
use crate::link::{DeviceStatus, Transport};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const PID: u16 = 0xcc;
const ZONES: [u8; 3] = [1, 4, 10];
const OFF: Value = Value::Effect(0, [0; 3]);
const SPECTRUM: Value = Value::Effect(3, [0; 3]);
const WAVE: Value = Value::Preset(presets::Preset::Wave {
    direction: 1,
    rate: 40,
});

enum Fault {
    Stale,
    Blocked,
    Refused,
    RefusedUnchanged,
    RefusedPartial,
    Timeout,
    TimeoutChanged,
    TimeoutPartial,
    RefusedAndChanged,
    Readback,
}

struct Mouse {
    effects: [Value; 11],
    fault: Option<Fault>,
    zone: u8,
    read: bool,
    reject_read: bool,
    cycle_after_restore: bool,
    writes: Rc<RefCell<Vec<[u8; 6]>>>,
    reply: [u8; 90],
}

impl Transport for Mouse {
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        self.send_observed(b, &Cell::new(false))
    }

    fn send_observed(&mut self, b: &[u8; 90], sent: &Cell<bool>) -> Result<()> {
        assert_eq!(b[1], 0x1f);
        let zone = b[9];
        let mut reply = *b;
        reply[0] = 2;
        let data = match (b[6], b[7]) {
            (5, 0x84) if self.cycle_after_restore && self.writes.borrow().len() >= 2 => vec![2],
            (5, 0x84) => vec![1],
            (15, 0x80) => vec![1, 0x19, 3, 1, 1, 4, 0x19, 3, 1, 1, 10, 0x19, 3, 1, 11],
            (15, 0x81) => vec![b[8], 0, 1, 2, 3, 5, 8],
            (15, 0x82) => {
                if zone == self.zone && matches!(self.fault, Some(Fault::Stale)) {
                    // The plan's preflight passed. The final old-value check fails.
                    if self.read {
                        self.effects[usize::from(zone)] = OFF;
                        self.fault = None;
                    }
                    self.read = true;
                }
                if std::mem::take(&mut self.reject_read) {
                    reply[0] = 3;
                }
                presets::data(0, zone, self.effects[usize::from(zone)])?
            }
            (15, 2) => {
                assert_eq!((b[5], b[8]), (6, 0));
                let data = &b[8..14];
                let value = presets::decode(data, 0x13f, 0, zone)?;
                let fault = if zone == self.zone {
                    self.fault.take()
                } else {
                    None
                };
                // For blocked and refused packets only the rival writes the new value.
                match fault {
                    Some(Fault::RefusedUnchanged) => {}
                    Some(Fault::RefusedPartial) => self.effects[1] = value,
                    Some(Fault::TimeoutChanged) => self.effects[1] = OFF,
                    Some(Fault::TimeoutPartial) => {
                        self.effects[1] = value;
                        self.effects[4] = value;
                    }
                    Some(Fault::RefusedAndChanged) => self.effects[1] = Value::Effect(1, [4, 5, 6]),
                    _ if zone == 0 => self.effects.fill(value),
                    _ => self.effects[usize::from(zone)] = value,
                }
                if matches!(fault, Some(Fault::Blocked)) {
                    bail!("Receiver declined the transfer")
                }
                sent.set(true);
                self.writes.borrow_mut().push(data.try_into()?);
                match fault {
                    Some(Fault::Refused | Fault::RefusedUnchanged | Fault::RefusedAndChanged) => {
                        reply[0] = 3
                    }
                    Some(Fault::Timeout | Fault::TimeoutChanged | Fault::TimeoutPartial) => {
                        reply[0] = 4
                    }
                    Some(Fault::RefusedPartial) => reply[0] = 5,
                    Some(Fault::Readback) => self.reject_read = true,
                    _ => {}
                }
                data.to_vec()
            }
            _ => panic!("Unexpected command"),
        };
        reply[5] = data.len() as u8;
        reply[8..8 + data.len()].copy_from_slice(&data);
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        self.reply = reply;
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.reply)
    }
}

struct Outcome {
    result: Result<()>,
    evidence: Option<WriteEvidence>,
    writes: Vec<[u8; 6]>,
}

fn apply(previous: Value, next: Value, zone: u8, fault: Fault) -> Result<Outcome> {
    let actual: Vec<_> = ZONES
        .into_iter()
        .flat_map(|zone| {
            [
                (Control::Zone { tx: 0x1f, zone }, Value::Brightness(84)),
                (
                    Control::Effect {
                        tx: 0x1f,
                        zone,
                        mask: 0x12f,
                    },
                    previous,
                ),
            ]
        })
        .collect();
    let plan = Plan::build(PID, &actual, None, Some(next))?;
    let writes = Rc::new(RefCell::new(Vec::new()));
    let link = Link {
        pid: PID,
        io: Box::new(Mouse {
            effects: [previous; 11],
            zone,
            read: false,
            reject_read: false,
            cycle_after_restore: matches!(fault, Fault::TimeoutPartial),
            fault: Some(fault),
            writes: writes.clone(),
            reply: [0; 90],
        }),
    };
    let mut session = Session::from_controls(link, actual, Some(1));
    let mut evidence = None;
    let result = session.apply_quick_lighting_observed(plan, &mut evidence);
    Ok(Outcome {
        result,
        evidence,
        writes: writes.take(),
    })
}

#[test]
fn a_stale_final_get_or_blocked_transfer_never_undoes_the_competing_edit() -> Result<()> {
    for fault in [Fault::Stale, Fault::Blocked] {
        let outcome = apply(SPECTRUM, OFF, 1, fault)?;
        assert!(outcome.result.is_err());
        assert!(outcome.writes.is_empty(), "{:?}", outcome.writes);
        assert_eq!(outcome.evidence, Some(WriteEvidence::NotSent));
    }
    Ok(())
}

#[test]
fn a_refused_zone_leaves_only_earlier_changes_eligible_for_recovery() -> Result<()> {
    let outcome = apply(SPECTRUM, OFF, 4, Fault::Refused)?;
    assert!(outcome.result.unwrap_err().is::<DeviceStatus>());
    assert_eq!(
        outcome.writes,
        [[0, 1, 0, 0, 0, 0], [0, 4, 0, 0, 0, 0], [0, 1, 3, 0, 0, 0]]
    );
    assert_eq!(outcome.evidence, None);
    Ok(())
}

#[test]
fn a_timeout_or_failed_get_after_set_still_checks_for_recovery() -> Result<()> {
    for fault in [Fault::Timeout, Fault::Readback] {
        let outcome = apply(SPECTRUM, OFF, 1, fault)?;
        assert!(outcome.result.unwrap_err().is::<DeviceStatus>());
        assert_eq!(outcome.writes, [[0, 1, 0, 0, 0, 0], [0, 1, 3, 0, 0, 0]]);
        assert_eq!(outcome.evidence, None);
    }
    Ok(())
}

#[test]
fn global_recovery_requires_every_unwritten_zone_to_be_unchanged() -> Result<()> {
    for fault in [
        Fault::Stale,
        Fault::Blocked,
        Fault::Refused,
        Fault::RefusedUnchanged,
    ] {
        let mut expected = vec![[0, 1, 0, 0, 0, 0]];
        if matches!(fault, Fault::Refused | Fault::RefusedUnchanged) {
            expected.push([0, 4, 0, 0, 0, 0]);
        }
        if matches!(fault, Fault::RefusedUnchanged) {
            expected.push([0, 0, 4, 1, 40, 0]);
        }
        let outcome = apply(WAVE, OFF, 4, fault)?;
        assert!(outcome.result.is_err());
        assert_eq!(outcome.writes, expected);
        assert_eq!(outcome.evidence, None);
    }
    Ok(())
}

#[test]
fn matching_readback_only_resolves_an_uncertain_global_set() -> Result<()> {
    let blocked = apply(SPECTRUM, WAVE, 0, Fault::Blocked)?;
    assert!(blocked.result.is_err());
    assert!(blocked.writes.is_empty());
    assert_eq!(blocked.evidence, Some(WriteEvidence::NotSent));

    for fault in [Fault::Refused, Fault::RefusedPartial] {
        let refused = apply(SPECTRUM, WAVE, 0, fault)?;
        assert!(refused.result.unwrap_err().is::<DeviceStatus>());
        assert_eq!(refused.evidence, None);
        assert_eq!(refused.writes, [[0, 0, 4, 1, 40, 0]]);
    }

    let timeout = apply(SPECTRUM, WAVE, 0, Fault::Timeout)?;
    timeout.result?;
    assert_eq!(timeout.writes, [[0, 0, 4, 1, 40, 0]]);
    Ok(())
}

#[test]
fn recovery_conflicts_keep_the_rejected_command_and_leave_competing_edits_alone() -> Result<()> {
    for (outcome, status, warning, writes) in [
        (
            apply(SPECTRUM, WAVE, 0, Fault::TimeoutChanged)?,
            4,
            "Lighting changed during recovery",
            vec![[0, 0, 4, 1, 40, 0]],
        ),
        (
            apply(WAVE, OFF, 4, Fault::Refused)?,
            3,
            "Lighting changed during recovery",
            vec![[0, 1, 0, 0, 0, 0], [0, 4, 0, 0, 0, 0]],
        ),
        (
            apply(SPECTRUM, OFF, 4, Fault::RefusedAndChanged)?,
            3,
            "Lighting recovery incomplete. Check the affected zones (1)",
            vec![[0, 1, 0, 0, 0, 0], [0, 4, 0, 0, 0, 0]],
        ),
    ] {
        let err = outcome.result.unwrap_err();
        assert_eq!(outcome.writes, writes);
        assert_eq!(
            err.downcast_ref::<DeviceStatus>()
                .and_then(|s| s.code_for(PID)),
            Some(status),
            "{err:#}"
        );
        assert_eq!(
            format!("{err:#}"),
            format!("{warning}: 0F/02 device status {status}")
        );
    }
    Ok(())
}

#[test]
fn partial_wave_recovery_does_not_follow_a_profile_switch() -> Result<()> {
    let outcome = apply(SPECTRUM, WAVE, 0, Fault::TimeoutPartial)?;
    assert_eq!(outcome.writes, [[0, 0, 4, 1, 40, 0], [0, 1, 3, 0, 0, 0]]);
    assert_eq!(
        outcome.result.unwrap_err().to_string(),
        "The active profile changed. Read controls again."
    );
    assert_eq!(outcome.evidence, None);
    Ok(())
}

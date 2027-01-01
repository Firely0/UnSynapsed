//! A bank selector drops live DPI even when it selects the current bank.
//! Run both paths against a synthetic two-slot mouse, never an OS device.
use super::*;
use crate::{
    catalog::{PRODUCTS, Value, buttons::live, onboard, units::Unit},
    product::Profiles,
    simulation::with_control_links,
    worker::profiles::{Overlay, Switch},
};
use std::cell::Cell;

const PID: u16 = 0xa7;

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Stable,
    Edited,
    Erased,
    CancelOnSelect,
    CancelOnRead,
    Refused(SwitchFailure),
}
use Scenario::*;

struct Mouse {
    inner: Box<dyn Transport>,
    dpi: Rc<Cell<u16>>,
    writes: Rc<RefCell<Vec<u16>>>,
    scenario: Scenario,
    cancel: Rc<RefCell<Option<Box<Overlay>>>>,
    response: [u8; 90],
}
impl Transport for Mouse {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        match (packet[6], packet[7]) {
            (4, 5) => {
                assert_eq!(packet[8], 0);
                assert_eq!(packet[9..11], packet[11..13]);
                let value = u16::from_be_bytes([packet[9], packet[10]]);
                self.dpi.set(value);
                self.writes.borrow_mut().push(value);
            }
            (5, 4) => self.dpi.set(800),
            (_, op) => assert!(op >= 128, "unexpected write"),
        }
        if matches!(
            (self.scenario, packet[6], packet[7]),
            (CancelOnSelect, 5, 4) | (CancelOnRead, 4, 0x85)
        ) && let Some(held) = self.cancel.borrow_mut().take()
        {
            held.revoke();
        }
        self.inner.send(packet)?;
        self.response = self.inner.recv()?;
        let reply = &mut self.response;
        if packet[6..9] == [4, 0x85, 0] {
            reply[9..11].copy_from_slice(&self.dpi.get().to_be_bytes());
            reply[11..13].copy_from_slice(&self.dpi.get().to_be_bytes());
        } else if self.scenario == Erased && packet[6..11] == [5, 0x88, 2, 0, 0] {
            reply[13..29].fill(0xff);
        } else {
            return Ok(());
        }
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.response)
    }
}

#[test]
fn linked_slot_returns_the_verified_live_dpi_once_unless_an_owner_changed_it() -> Result<()> {
    verify_returns(&[(1, Stable), (2, Stable), (1, Edited)])
}

#[test]
fn an_erased_link_does_not_displace_the_active_dpi_overlay() -> Result<()> {
    verify_returns(&[(2, Erased)])
}

#[test]
fn a_return_revoked_during_slot_confirmation_skips_live_dpi() -> Result<()> {
    verify_returns(&[(2, CancelOnSelect)])
}

#[test]
fn a_return_revoked_during_the_dpi_read_skips_the_write() -> Result<()> {
    verify_returns(&[(1, CancelOnRead)])
}

#[test]
fn a_refused_return_cannot_restore_live_dpi_after_an_external_slot_change() -> Result<()> {
    verify_returns(&[
        (2, Refused(SwitchFailure::BeforeSend)),
        (2, Refused(SwitchFailure::Rejected)),
    ])
}

fn verify_returns(cases: &[(u8, Scenario)]) -> Result<()> {
    let p = &PRODUCTS[&PID];
    let mut set = Profiles::default();
    set.entries.insert("Local".into(), Default::default());
    set.settings
        .entry("Local".into())
        .or_default()
        .entry(PID)
        .or_default()
        .insert("DPI".into(), Value::Dpi(1200, 1200));
    let plan = live::Plan::manual(p, &set, "Local", None, Some(1), &[], false)?.unwrap();
    for &(target, scenario) in cases {
        let unit = Unit::new(PID, b"left", 1);
        let active = Rc::new(Cell::new(1));
        let dpi = Rc::new(Cell::new(800));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let cancel = Rc::new(RefCell::new(None));
        let link = || Link {
            pid: PID,
            io: Box::new(Mouse {
                inner: two_slot_mouse(active.clone(), false).io,
                dpi: dpi.clone(),
                writes: writes.clone(),
                scenario,
                cancel: cancel.clone(),
                response: [0; 90],
            }),
        };
        let inventory = onboard::inspect(&mut link())?;
        let mut worker = Session {
            arrivals: [(PID, unit)].into(),
            ..Default::default()
        };
        let job = |target: u8, from, overlay| Switch {
            pid: PID,
            target: inventory.key(target).unwrap(),
            from,
            overlay,
            mouse: false,
            temporary: true,
            resume_only: false,
            rule: None,
        };
        let capture = Overlay::capture(plan.clone(), unit, None, [5; 32]).unwrap();
        let opens = if scenario == Erased { 2 } else { 4 };
        let result = with_control_links((0..opens).map(|_| link()).collect(), || -> Result<_> {
            let request = live::Request {
                plan: plan.clone(),
                focus: None,
            };
            request.apply(&worker.radios, &mut worker.extra.local)?;
            assert_eq!(dpi.get(), 1200);
            worker.switch_profile(job(target, None, Some(capture)))
        });
        if scenario == Erased {
            assert_eq!(inventory.key(2)?.identity, Some([0xff; 16]));
            assert!(result.is_err());
            assert_eq!((active.get(), dpi.get()), (1, 1200));
            assert!(worker.extra.local.contains_key(&PID));
            assert_eq!(*writes.borrow(), [1200]);
            continue;
        }
        let result = result?;
        assert_eq!(dpi.get(), 800);
        assert_eq!(active.get(), target);
        assert!(!worker.extra.local.contains_key(&PID));
        let held = result.overlay.unwrap();
        assert!(!held.restored());
        assert!(held.matches(unit, None, [5; 32]));
        assert!(!held.matches(unit, None, [6; 32]));
        assert!(!held.matches(Unit::new(PID, b"left", 2), None, [5; 32]));
        if scenario == Edited {
            dpi.set(1000);
        }
        if matches!(scenario, CancelOnSelect | CancelOnRead) {
            *cancel.borrow_mut() = Some(held.clone());
        }
        let restore = job(1, Some(result.selected), Some(held.clone()));
        if let Refused(failure) = scenario {
            let refused = refuse_switch(link(), active.clone(), failure);
            let back = with_control_links(vec![link(), refused], || worker.switch_profile(restore));
            assert!(back.is_err());
            assert_eq!((active.get(), dpi.get()), (1, 800));
            assert!(!worker.extra.local.contains_key(&PID));
            assert_eq!(*writes.borrow(), [1200]);
            continue;
        }
        let count = if target == 1 || scenario == CancelOnSelect {
            2
        } else {
            3
        };
        let back = with_control_links((0..count).map(|_| link()).collect(), || {
            worker.switch_profile(restore.clone())
        })?;
        assert_eq!(active.get(), 1);
        assert!(cancel.borrow().is_none());
        assert_eq!(back.warning.is_some(), scenario != Stable);
        assert_eq!(
            back.overlay.is_some_and(|o| o.restored()),
            scenario == Stable
        );
        assert_eq!(worker.extra.local.contains_key(&PID), scenario == Stable);
        let (final_dpi, expected) = match (target, scenario) {
            (1, Edited) => (1000, vec![1200, 800]),
            (1, Stable) => (1200, vec![1200, 800, 1200]),
            (2, Stable) => (1200, vec![1200, 1200]),
            (2, CancelOnSelect) => (800, vec![1200]),
            (1, CancelOnRead) => (800, vec![1200, 800]),
            _ => panic!("unexpected test case"),
        };
        assert_eq!(dpi.get(), final_dpi);
        assert_eq!(*writes.borrow(), expected);
        assert!(!held.matches(unit, None, [5; 32]));
        assert!(with_control_links(vec![link()], || worker.switch_profile(restore)).is_err());
        assert_eq!(*writes.borrow(), expected);
    }
    Ok(())
}

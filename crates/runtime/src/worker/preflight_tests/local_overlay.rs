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

struct Mouse {
    inner: Box<dyn Transport>,
    dpi: Rc<Cell<u16>>,
    writes: Rc<RefCell<Vec<u16>>>,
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
        self.inner.send(packet)?;
        self.response = self.inner.recv()?;
        if packet[6..9] == [4, 0x85, 0] {
            let reply = &mut self.response;
            reply[9..11].copy_from_slice(&self.dpi.get().to_be_bytes());
            reply[11..13].copy_from_slice(&self.dpi.get().to_be_bytes());
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        Ok(self.response)
    }
}

#[test]
fn linked_slot_returns_the_verified_live_dpi_once_unless_an_owner_changed_it() -> Result<()> {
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
    for (target, edit) in [(1, false), (2, false), (1, true)] {
        let unit = Unit::new(PID, b"left", 1);
        let active = Rc::new(Cell::new(1));
        let dpi = Rc::new(Cell::new(800));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let link = || Link {
            pid: PID,
            io: Box::new(Mouse {
                inner: two_slot_mouse(active.clone(), false).io,
                dpi: dpi.clone(),
                writes: writes.clone(),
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
            resume_only: false,
            rule: None,
        };
        let capture = Overlay::capture(plan.clone(), unit, None, [5; 32]).unwrap();
        let result = with_control_links((0..4).map(|_| link()).collect(), || -> Result<_> {
            let request = live::Request {
                plan: plan.clone(),
                focus: None,
            };
            request.apply(&worker.radios, &mut worker.extra.local)?;
            assert_eq!(dpi.get(), 1200);
            worker.switch_profile(job(target, None, Some(capture)))
        })?;
        assert_eq!(dpi.get(), 800);
        assert_eq!(active.get(), target);
        assert!(!worker.extra.local.contains_key(&PID));
        let held = result.overlay.unwrap();
        assert!(!held.restored());
        assert!(held.matches(unit, None, [5; 32]));
        assert!(!held.matches(unit, None, [6; 32]));
        assert!(!held.matches(Unit::new(PID, b"left", 2), None, [5; 32]));
        if edit {
            dpi.set(1000);
        }
        let restore = job(1, Some(result.selected), Some(held.clone()));
        let count = if target == 1 { 2 } else { 3 };
        let back = with_control_links((0..count).map(|_| link()).collect(), || {
            worker.switch_profile(restore.clone())
        })?;
        assert_eq!(active.get(), 1);
        assert_eq!(back.warning.is_some(), edit);
        assert_eq!(back.overlay.is_some_and(|o| o.restored()), !edit);
        assert_eq!(worker.extra.local.contains_key(&PID), !edit);
        assert_eq!(dpi.get(), if edit { 1000 } else { 1200 });
        let expected = match (target, edit) {
            (1, true) => vec![1200, 800],
            (1, false) => vec![1200, 800, 1200],
            _ => vec![1200, 1200],
        };
        assert_eq!(*writes.borrow(), expected);
        assert!(!held.matches(unit, None, [5; 32]));
        assert!(with_control_links(vec![link()], || worker.switch_profile(restore)).is_err());
        assert_eq!(*writes.borrow(), expected);
    }
    Ok(())
}

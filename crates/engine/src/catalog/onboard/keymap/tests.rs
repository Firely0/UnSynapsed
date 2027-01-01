use super::*;
use crate::link::Transport;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Default)]
struct State {
    target: Cell<u8>,
    active: Cell<u8>,
    refuse: Cell<bool>,
    status: Cell<Option<u8>>,
    changes: RefCell<Vec<u8>>,
    bad_slot: Cell<bool>,
    fail_next: Cell<bool>,
}
struct Stub {
    state: Rc<State>,
    reply: [u8; 90],
}
impl Transport for Stub {
    fn send(&mut self, req: &[u8; 90]) -> Result<()> {
        let s = &self.state;
        self.reply = *req;
        assert_eq!((req[1], req[6]), (0, 2));
        match (req[7], &req[8..8 + usize::from(req[5])]) {
            (0xb6, [2, 0]) => {
                self.reply[8] += u8::from(s.bad_slot.get());
                self.reply[9] = s.active.get();
            }
            (0xb7, [0]) => self.reply[8] = s.target.get(),
            (0x37, [val]) => {
                s.target.set(*val);
                s.changes.borrow_mut().push(*val);
            }
            _ => panic!("An address selection must not switch the active keymap"),
        }
        self.reply[0] = 2;
        self.reply[88] = self.reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(())
    }
    fn send_observed(&mut self, req: &[u8; 90], written: &Cell<bool>) -> Result<()> {
        if req[7] == 0x37 && self.state.refuse.replace(false) {
            // A different editor selected the very same map.
            self.state.target.set(3);
            bail!("Selection was not sent");
        }
        written.set(true);
        self.send(req)
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        if self.reply[7] == 0x37
            && let Some(status) = self.state.status.take()
        {
            self.reply[0] = status;
        }
        if self.reply[7] == 0x37 && self.state.fail_next.replace(false) {
            bail!("Lost ACK")
        }
        Ok(self.reply)
    }
}
fn device() -> (Link, Rc<State>) {
    let state = Rc::new(State::default());
    state.active.set(3);
    state.target.set(1);
    let io = Box::new(Stub {
        state: state.clone(),
        reply: [0; 90],
    });
    (
        Link {
            pid: joystick::PID,
            io,
        },
        state,
    )
}

#[test]
fn address_selection_is_temporary_and_requires_consent() -> Result<()> {
    let (mut l, s) = device();
    let a = Address::read(&mut l, 2)?;
    assert!(with_target(&mut l, a, false, |_| Ok(())).is_err());
    assert!(s.changes.borrow().is_empty());
    let map = with_target(&mut l, a, true, |l| {
        check(l, a)?;
        target(l)
    })?;
    assert_eq!(map, 3);
    assert_eq!(s.target.get(), 1);
    assert_eq!(*s.changes.borrow(), [3, 1]);
    s.target.set(3);
    let aligned = Address::read(&mut l, 2)?;
    with_target(&mut l, aligned, false, |l| check(l, aligned))?;
    assert_eq!(*s.changes.borrow(), [3, 1]);
    Ok(())
}

#[test]
fn restores_on_lost_ack_and_inner_failure_but_never_retargets_another_editor() -> Result<()> {
    let (mut l, s) = device();
    let a = Address::read(&mut l, 2)?;
    s.fail_next.set(true);
    assert!(
        with_target(&mut l, a, true, |_| -> Result<()> {
            panic!("Missing confirmation")
        })
        .is_err()
    );
    assert_eq!(s.target.get(), 1);
    assert!(
        with_target(&mut l, a, true, |_| -> Result<()> {
            bail!("One assignment failed")
        })
        .is_err()
    );
    assert_eq!(s.target.get(), 1);
    assert!(
        with_target(&mut l, a, true, |l| {
            s.target.set(4);
            check(l, a)
        })
        .is_err()
    );
    assert_eq!(s.target.get(), 4);
    assert_eq!(*s.changes.borrow(), [3, 1, 3, 1, 3]);
    Ok(())
}
#[test]
fn a_matching_address_does_not_prove_a_refused_selection_was_ours() -> Result<()> {
    for status in [Some(3), Some(5), Some(4), None] {
        let (mut link, s) = device();
        let address = Address::read(&mut link, 2)?;
        s.status.set(status);
        s.refuse.set(status.is_none());
        let error = with_target(&mut link, address, true, |_| -> Result<()> {
            panic!("Cannot edit without a confirmed address");
        })
        .unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<crate::link::DeviceStatus>()
                .and_then(|e| e.code_for(link.pid)),
            status
        );
        // A timeout can leave our temporary selection active. A refusal cannot.
        let expected: &[u8] = match status {
            Some(4) => &[3, 1],
            Some(_) => &[3],
            None => &[],
        };
        assert_eq!(&*s.changes.borrow(), expected, "{status:?}");
        assert_eq!(s.target.get(), if status == Some(4) { 1 } else { 3 });
    }
    Ok(())
}

#[test]
fn unknown_maps_wrong_slots_and_stale_review_are_rejected() -> Result<()> {
    let (mut l, s) = device();
    let a = Address::read(&mut l, 2)?;
    s.active.set(2);
    assert!(with_target(&mut l, a, true, |_| Ok(())).is_err());
    s.bad_slot.set(true);
    assert!(Address::read(&mut l, 2).is_err());
    s.bad_slot.set(false);
    s.target.set(0);
    assert!(Address::read(&mut l, 2).is_err());
    assert!(Address::read(&mut l, 0).is_err());
    assert!(s.changes.borrow().is_empty());
    Ok(())
}

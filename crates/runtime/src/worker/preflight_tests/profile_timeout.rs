//! Lose active-slot GETs before selection or after firmware has selected
//! the target. The worker can repeat reads, never the profile SET.
use super::*;
use crate::catalog::units::Unit;
use profiles::Switch;
use std::cell::Cell;

struct Unreadable {
    inner: Box<dyn Transport>,
    blocked: bool,
    empty: bool,
    reads: Rc<Cell<usize>>,
}
impl Transport for Unreadable {
    fn send(&mut self, data: &[u8; 90]) -> Result<()> {
        if data[6..8] == [5, 4] {
            self.blocked = true;
        }
        self.empty = self.blocked && data[6..8] == [5, 0x84];
        if self.empty {
            self.reads.set(self.reads.get() + 1);
            return Ok(());
        }
        self.inner.send(data)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        if self.empty {
            Ok([0; 90])
        } else {
            self.inner.recv()
        }
    }
}

#[test]
fn profile_timeout_retries_only_reads_and_reconnect_publishes_the_actual_slot() -> Result<()> {
    for before in [true, false] {
        let active = Rc::new(Cell::new(1));
        let (mut session, writes) = recording_session(two_slot_mouse(active.clone(), false));
        let first = Unit::new(DOCK, b"receiver", 1);
        session.arrivals.insert(DOCK, first);
        session.usb.push(DOCK);
        let reads = Rc::new(Cell::new(0));
        let original = session.link.take().unwrap();
        session.link = Some(Link {
            pid: DOCK,
            io: Box::new(Unreadable {
                inner: original.io,
                blocked: before,
                empty: false,
                reads: reads.clone(),
            }),
        });
        let switch = Switch {
            overlay: None,
            pid: DOCK,
            mouse: true,
            from: Some(Slot::named(1, "Default")),
            target: Slot::named(2, "Second"),
            rule: None,
            temporary: false,
            resume_only: false,
        };
        let queued = Request {
            id: RequestId(1),
            job: Job::Switch(switch.clone()),
            arrival: Some(first),
        };
        assert!(session.current_request(&queued));
        let reply = session.dispatch(Job::Switch(switch))?;
        assert!(matches!(reply, Reply::Switched(Err(_))));
        assert_eq!(active.get(), if before { 1 } else { 2 });
        // Four transport attempts per GET. Confirmation has five reads.
        let attempts = if before { 4 } else { 5 * 4 };
        assert_eq!(reads.get(), attempts);
        assert!(matches!(session.tick(), Some(Reply::Tick(None, ..))));
        assert_eq!(reads.get(), attempts + 4);

        // A new arrival invalidates the queued switch, even at the same
        // port. The user can also change profiles while the dock is away.
        session
            .arrivals
            .insert(DOCK, Unit::new(DOCK, b"receiver", 2));
        assert!(!session.current_request(&queued));
        active.set(2);
        let connected = two_slot_mouse(active, false);
        session.link = Some(Link {
            pid: DOCK,
            io: Box::new(RecordWrites(connected.io, writes.clone())),
        });
        let Some(Reply::SlotChanged(snapshot)) = session.tick() else {
            panic!("Expected the replacement connection's snapshot")
        };
        assert_eq!(snapshot.slot, 2);
        assert_eq!(snapshot.active_key().unwrap().label, "Second");
        assert_eq!(session.observed_key, snapshot.active_key());
        assert!(snapshot.bindings.contains_key(&64));
        assert!(!matches!(session.tick(), Some(Reply::SlotChanged(_))));
        let expected: &[[u8; 2]] = if before { &[] } else { &[[5, 4]] };
        assert_eq!(writes.borrow().as_slice(), expected);
    }
    Ok(())
}

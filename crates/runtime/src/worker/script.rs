//! Drive the desktop's regular submission and completion queues in tests.
//! No worker thread, hardware discovery, timeouts or sleeps.
use super::*;
use crate::catalog::units::Unit;

/// Exercise the real handover against a synthetic factory slot. The only
/// permitted write is live DPI. No worker, discovery or device handle.
pub fn same_slot_overlay(unit: Unit, ticket: profiles::Switch) -> Result<profiles::Switched> {
    let count = if ticket.from.is_none() { 4 } else { 2 };
    run_same_slot(unit, ticket, count)
}

/// A cancelled return may inspect the slot but must never open a live control.
pub fn cancelled_same_slot_overlay(
    unit: Unit,
    ticket: profiles::Switch,
) -> Result<profiles::Switched> {
    assert!(ticket.from.is_some());
    run_same_slot(unit, ticket, 1)
}

fn run_same_slot(unit: Unit, ticket: profiles::Switch, count: usize) -> Result<profiles::Switched> {
    use crate::link::{Link, Transport};
    use std::{cell::RefCell, rc::Rc};
    use unsynapsed_engine::simulation::{mock_with_inventory, with_control_links};
    struct Shared(Rc<RefCell<Box<dyn Transport>>>);
    impl Transport for Shared {
        fn send(&mut self, bytes: &[u8; 90]) -> Result<()> {
            assert!(bytes[7] >= 128 || bytes[6..9] == [4, 5, 0]);
            self.0.borrow_mut().send(bytes)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.borrow_mut().recv()
        }
    }
    let pid = ticket.pid;
    assert_eq!(pid, 0xa7);
    assert_eq!(ticket.target.id, 1);
    let mut worker = Session {
        usb: vec![pid],
        arrivals: [(pid, unit)].into(),
        ..Default::default()
    };
    let io = Rc::new(RefCell::new(mock_with_inventory().io));
    let links = (0..count)
        .map(|_| Link {
            pid,
            io: Box::new(Shared(io.clone())),
        })
        .collect();
    with_control_links(links, || {
        if ticket.from.is_none() {
            let plan = ticket.overlay.as_ref().unwrap().plan().clone();
            side_buttons::Request { plan, focus: None }
                .apply(&worker.radios, &mut worker.extra.local)?;
        }
        worker.switch_profile(ticket)
    })
}

pub struct Script {
    pub(super) commands: Receiver<Message>,
    replies: Sender<Delivery>,
}

impl Worker {
    pub fn scripted() -> (Self, Script) {
        let (tx, commands) = channel();
        let (replies, rx) = channel();
        let worker = Self {
            tx,
            rx,
            chroma: Default::default(),
            monitor_dpi: Default::default(),
            gaming_watch: Default::default(),
            hybrid_automatic: Default::default(),
            lighting_disabled: Default::default(),
            device_lighting: Default::default(),
            release_pending: Default::default(),
            last_id: 0,
            handle: None,
        };
        (worker, Script { commands, replies })
    }
}

impl Script {
    pub fn take_reactive(&self) -> crate::chroma::reactive::Ticket {
        let Message::Reactive(ticket) = self.commands.try_recv().expect("expected a grant") else {
            panic!("unexpected operation before reactive lighting");
        };
        *ticket
    }

    /// A scripted device must acknowledge its own exit and reset work.
    pub fn acknowledge_lighting(&self, result: Result<(), String>) -> LightingRelease {
        let Message::ReleaseLighting(action, _, ack) =
            self.commands.try_recv().expect("expected a release")
        else {
            panic!("unexpected operation before lighting release");
        };
        ack.send(result)
            .expect("lighting transition is still waiting");
        action
    }

    /// Check a queued UI operation against the worker's latest inventory.
    /// Never dispatch it or open a device.
    pub fn next_request_is_current(&self, devices: &Inventory) -> bool {
        let (id, job, arrival) = self.next_request().expect("expected a queued request");
        let state = Session {
            usb: devices.usb.clone(),
            arrivals: devices.arrivals.clone(),
            units: devices.units.clone(),
            radios: devices.radios.clone(),
            shared_dock: devices.shared_dock,
            receiver_slots: devices.receiver_slots.clone(),
            #[cfg(windows)]
            owners: devices.owners.clone(),
            #[cfg(target_os = "linux")]
            raptors: devices.raptors.clone(),
            ..Default::default()
        };
        state.current_request(&Request { id, job, arrival })
    }

    pub fn next_request(&self) -> Option<(RequestId, Job, Option<Unit>)> {
        loop {
            match self.commands.try_recv().ok()? {
                Message::Request(r) | Message::CancelLighting(r) => {
                    return Some((r.id, r.job, r.arrival));
                }
                Message::Wake
                | Message::Keypad(_)
                | Message::EnableLighting(_)
                | Message::DeviceLighting(_) => continue,
                Message::ReleaseLighting(..) => panic!("Unexpected lighting release"),
                Message::Reactive(_) => panic!("Unexpected reactive lighting grant"),
                #[cfg(windows)]
                Message::AfterHybrid(_) => panic!("Unexpected Hybrid handover"),
            }
        }
    }

    pub fn deliver(&self, completed: Option<RequestId>, reply: Reply) {
        self.deliver_with(completed, reply, None);
    }

    pub fn deliver_with(
        &self,
        completed: Option<RequestId>,
        reply: Reply,
        write: Option<WriteEvidence>,
    ) {
        self.replies
            .send(Delivery {
                completed,
                reply,
                status: None,
                write,
            })
            .unwrap();
    }
}

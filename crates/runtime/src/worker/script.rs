//! Drive the desktop's regular submission and completion queues in tests.
//! No worker thread, hardware discovery, timeouts or sleeps.
use super::*;
use crate::catalog::units::Unit;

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
                Message::Wake | Message::EnableLighting(_) | Message::DeviceLighting(_) => continue,
                Message::ReleaseLighting(..) => panic!("Unexpected lighting release"),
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

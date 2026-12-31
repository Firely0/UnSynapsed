//! A scan can run on the dashboard worker while a numbered device is
//! being edited on another worker. Keep probes out of that exchange, even
//! during connection setup, when there is no subscription to recognize yet.
//! The lock protects only this short list of hashes, never OS calls or waits.

use super::{Result, Unit, ensure};
use std::{
    collections::BTreeMap,
    marker::PhantomData,
    rc::Rc,
    sync::Mutex,
    thread::{self, ThreadId},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Service([u8; 16]);

static ACTIVE: Mutex<BTreeMap<Service, (ThreadId, usize)>> = Mutex::new(BTreeMap::new());

impl Service {
    pub(super) fn path(path: &str) -> Self {
        // A scan has the host path before it can know the product.
        Self(Unit::paired(0, path.as_bytes()).connection_key())
    }

    pub(super) fn enter(self) -> Result<Reservation> {
        let owner = thread::current().id();
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let (held, count) = active.entry(self).or_insert((owner, 0));
        // A worker can read a battery while keeping its own Pod session.
        ensure!(*held == owner, "Bluetooth accessory is busy");
        *count += 1;
        Ok(Reservation {
            service: self,
            owner: PhantomData,
        })
    }
}

#[must_use]
pub(super) struct Reservation {
    pub(super) service: Service,
    owner: PhantomData<Rc<()>>,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, count)) = active.get_mut(&self.service) {
            *count -= 1;
            if *count == 0 {
                active.remove(&self.service);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_idle_path_can_be_probed_by_another_worker() -> Result<()> {
        let service = Service::path("test scan during settings");
        let owner = service.enter()?;
        let nested = service.enter()?;
        let scan = || {
            thread::spawn(move || {
                let _other = Service::path("a different connection").enter().unwrap();
                service.enter().is_ok()
            })
            .join()
            .unwrap()
        };
        assert!(!scan());
        drop(owner);
        assert!(!scan());
        drop(nested);
        assert!(scan());
        Ok(())
    }

    #[test]
    fn a_rescan_cannot_issue_a_probe_between_the_fragments_of_a_write() -> Result<()> {
        use super::super::{Protocol, tests::Script};
        let path = "test overlaying scan";
        let io = Script::default();
        io.reply(&[]);
        let device = Protocol { io: &io, pid: 0xe9 };
        let owner = Service::path(path).enter()?;
        device.set([11, 4, 1, 0], &[0; 38], || {
            if !io.sends.borrow().is_empty() {
                thread::spawn(move || assert!(Service::path(path).enter().is_err()))
                    .join()
                    .unwrap();
            }
            Ok(())
        })?;
        assert_eq!(io.sends.borrow().len(), 3);
        drop(owner);
        Ok(())
    }
}

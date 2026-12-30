//! Volatile consent belongs to one explicitly opened override. A changed
//! desktop ends that instance. Neither an unlock nor a saved rule restarts it.
use super::*;
#[cfg(test)]
mod tests;
use unsynapsed_base::wake::Wake;
use unsynapsed_engine::desktop::{End, Session};

#[derive(Clone, Default)]
pub(super) struct Consent {
    stop: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
}

impl Consent {
    pub(super) fn new(options: Options) -> Self {
        let consent = Self::default();
        consent.set_shutdown(options.shutdown);
        consent
    }

    pub(super) fn set_shutdown(&self, enabled: bool) {
        self.shutdown.store(enabled, Ordering::Release);
    }

    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

enum Source {
    Desktop(Session),
    #[cfg(test)]
    Simulated(std::cell::Cell<Option<End>>),
}

pub(super) struct Lease {
    consent: Consent,
    source: Source,
}

impl Lease {
    pub(super) fn open(consent: Consent, wake: Wake) -> Result<Self> {
        Ok(Self {
            consent,
            source: Source::Desktop(Session::open(wake)?),
        })
    }

    #[cfg(test)]
    pub(super) fn simulated(options: Options) -> Self {
        Self {
            consent: Consent::new(options),
            source: Source::Simulated(std::cell::Cell::new(None)),
        }
    }

    #[cfg(test)]
    pub(super) fn interrupt(&self, end: End) {
        let Source::Simulated(signal) = &self.source else {
            panic!()
        };
        signal.set(Some(end));
    }

    fn end(&self) -> Option<End> {
        match &self.source {
            Source::Desktop(session) => session.ended(),
            #[cfg(test)]
            Source::Simulated(signal) => signal.get(),
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.consent.stop.load(Ordering::Acquire) && self.end().is_none()
    }

    /// The owner and mode queries can block. Check the grant again on the
    /// worker just before a command that would change the light.
    pub(super) fn check(&self) -> Result<()> {
        ensure!(self.active(), "Desktop control of this light ended.");
        Ok(())
    }

    pub(super) fn power_off(&self, pid: u16, options: Options) -> bool {
        // The worker must have applied the preference, and a later revocation
        // must take effect even while a change is queued or awaiting a reply.
        pid == 0x316
            && options.shutdown
            && !self.consent.stop.load(Ordering::Acquire)
            && self.consent.shutdown.load(Ordering::Acquire)
            && self.end() == Some(End::Shutdown)
    }
}

#[test]
fn an_exit_or_lock_is_never_a_shutdown_and_a_pending_revocation_wins() {
    let mut options = Options::default();
    let lease = Lease::simulated(options);
    lease.interrupt(End::Shutdown);
    assert!(!lease.active());
    assert!(!lease.power_off(0x316, options));

    options.shutdown = true;
    assert!(!lease.power_off(0x316, options));
    let lease = Lease::simulated(options);
    assert!(lease.active());
    lease.consent.stop();
    assert!(!lease.active());
    assert!(!lease.power_off(0x316, options));

    let lease = Lease::simulated(options);
    lease.interrupt(End::Inactive);
    assert!(!lease.active());
    assert!(!lease.power_off(0x316, options));

    let lease = Lease::simulated(options);
    lease.interrupt(End::Shutdown);
    for pid in (0x30c..=0x310).chain([0x316, 0x317]) {
        assert_eq!(lease.power_off(pid, options), pid == 0x316);
    }
    lease.consent.set_shutdown(false);
    assert!(!lease.power_off(0x316, options));
}

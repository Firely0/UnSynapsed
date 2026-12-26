//! Allow one explicitly requested native operation to wait for ordered
//! hook, LED and mode cleanup. Either side may cancel without blocking.
use super::{AtomicBool, Ordering};
use crate::catalog::units::Unit;
use std::sync::{Arc, atomic::AtomicU8};

const WAITING: u8 = 0;
const RESTORED: u8 = 1;
const FAILED: u8 = 2;
const CANCELLED: u8 = 3;
const DISPATCHED: u8 = 4;

#[derive(Clone)]
pub struct AfterHybrid {
    pub(crate) unit: Unit,
    pub(crate) power_generation: u64,
    outcome: Arc<AtomicU8>,
    claimed: Arc<AtomicBool>,
}

impl AfterHybrid {
    pub(crate) fn new(unit: Unit, power_generation: u64) -> Self {
        Self {
            unit,
            power_generation,
            outcome: Arc::new(AtomicU8::new(WAITING)),
            claimed: Arc::new(AtomicBool::new(false)),
        }
    }
    pub(crate) fn claim(&self) -> bool {
        self.claimed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(crate) fn finish(&self, restored: bool) {
        let next = if restored { RESTORED } else { FAILED };
        let _ = self
            .outcome
            .compare_exchange(WAITING, next, Ordering::AcqRel, Ordering::Acquire);
    }
    pub(crate) fn cancel(&self) {
        // Cancellation after cleanup but before worker dispatch still wins.
        self.outcome.store(CANCELLED, Ordering::Release);
    }
    pub(crate) fn dispatch(&self) -> bool {
        self.claimed.load(Ordering::Acquire)
            && self
                .outcome
                .compare_exchange(RESTORED, DISPATCHED, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }
    pub(crate) fn ready(&self) -> Option<bool> {
        match self.outcome.load(Ordering::Acquire) {
            WAITING => None,
            RESTORED => Some(true),
            _ => Some(false),
        }
    }
}

//! Explicit GET_INPUT_REPORT requests on the very same private input array.
//! No feature reports, settings handles or alternate key codes. A check can
//! authorize this path only after a new press and release from these reads.
use super::{Evidence, Problem, SignalState, Source, Status, Unit};
use std::{
    collections::BTreeSet,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub const MAX_READS_PER_SECOND: u64 = 40;
const INTERVAL: Duration = Duration::from_millis(1_000 / MAX_READS_PER_SECOND);
const FRESH: Duration = Duration::from_millis(125);

// A synchronous open or USB input request can outlive Cancel. Reserve one
// reader per physical arrival before spawning, including for shared receivers.
static READING: Mutex<BTreeSet<Unit>> = Mutex::new(BTreeSet::new());
pub(super) struct Reader(Unit);
impl Reader {
    pub(super) fn begin(source: Source) -> Result<Self, Problem> {
        if READING
            .lock()
            .map_err(|_| Problem::Direct)?
            .insert(source.unit)
        {
            Ok(Self(source.unit))
        } else {
            Err(Problem::Direct)
        }
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        if let Ok(mut active) = READING.lock() {
            active.remove(&self.0);
        }
    }
}

impl SignalState {
    pub(super) fn stale(&self, now: Instant) -> bool {
        self.valid_until.is_some_and(|end| now >= end)
    }

    fn needs_read(&self, approved: bool, now: Instant) -> bool {
        // Take a baseline first. Wait for the UI prompt before sampling
        // again and stop at the deadline even if the window stops repainting.
        self.status == Status::Opening
            || approved
            || self
                .window
                .as_ref()
                .is_some_and(|w| now < w.end && !matches!(w.evidence, Evidence::Pair))
    }

    pub(super) fn sample(
        &mut self,
        keys: &[u8],
        started: Instant,
        finished: Instant,
        approved: bool,
    ) -> Result<(), Problem> {
        let opening = self.status == Status::Opening;
        if self.stale(finished) || finished.saturating_duration_since(started) >= FRESH {
            return Err(Problem::Direct);
        }
        self.update(keys, started, finished)
            .map_err(|_| Problem::Direct)?;
        if opening {
            self.ready();
        }
        self.valid_until = (approved || !opening).then_some(started + FRESH);
        Ok(())
    }
}

pub(super) fn observe(
    approved: bool,
    mut read: impl FnMut() -> anyhow::Result<[u8; 15]>,
    state: &Mutex<SignalState>,
    cancel: &AtomicBool,
) -> Result<(), Problem> {
    let mut next = Instant::now();
    while !cancel.load(Ordering::Acquire) {
        let started = Instant::now();
        if started < next {
            thread::park_timeout(next - started);
            continue;
        }
        let s = state.lock().map_err(|_| Problem::Lost)?;
        if s.needs_read(approved, started) {
            if s.stale(started) {
                return Err(Problem::Direct);
            }
            drop(s);
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            // Never wait for the OS while holding the playback state lock.
            let keys = read().map_err(|_| Problem::Direct)?;
            let mut s = state.lock().map_err(|_| Problem::Lost)?;
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            s.sample(&keys, started, Instant::now(), approved)?;
            if !approved && s.completed_pair().is_some() {
                return Ok(());
            }
        }
        next = Instant::now() + INTERVAL;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

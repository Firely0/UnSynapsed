//! Hybrid's scoped HID transport is thread-affine. Create, poll and close
//! it here, off both the window and the mode worker. Only an approval and
//! bounded heartbeats cross the UI boundary.
use super::*;
use crate::catalog::units::Unit;
use std::{
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use unsynapsed_engine::input_mode::{self, Host};

const HEARTBEAT: Duration = Duration::from_secs(3);
type Pulse = (Instant, blocking::Keys);

struct State {
    live: Arc<AtomicBool>,
    running: AtomicBool,
    after: AfterHybrid,
    latest: Mutex<Pulse>,
    #[cfg(debug_assertions)]
    debug: Mutex<Option<Option<(&'static str, bool)>>>,
}

impl State {
    fn new(unit: Unit, power_generation: u64, keys: blocking::Keys) -> Self {
        Self {
            live: Arc::new(AtomicBool::new(true)),
            running: AtomicBool::new(false),
            after: AfterHybrid::new(unit, power_generation),
            latest: Mutex::new((Instant::now(), keys)),
            #[cfg(debug_assertions)]
            debug: Mutex::new(None),
        }
    }
    fn current(&self) -> Result<Pulse> {
        let pulse = *self.latest.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(
            self.live.load(Ordering::Acquire),
            "Advanced Shortcut Control input closed"
        );
        ensure!(
            pulse.0.elapsed() < HEARTBEAT,
            "Advanced Shortcut Control heartbeat expired."
        );
        Ok(pulse)
    }
    fn heartbeat(&self, wake: &mpsc::SyncSender<()>, keys: blocking::Keys) {
        // The wake channel is bounded. Keep only the newest heartbeat
        // even if a slow mode request or LED read spans several UI ticks.
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = (Instant::now(), keys);
        let _ = wake.try_send(());
    }
}

pub(super) struct Cleanup {
    unit: Unit,
    pub(super) permit: Option<OwnerPermit>,
    pub(super) uncertain: bool,
    after: AfterHybrid,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        // A detached/panicking coordinator must still reject its deferred
        // write and quarantine the original arrival on an uncertain stop.
        self.after.finish(false);
        if self.uncertain
            && let Some(permit) = self.permit.take()
        {
            orphan(self.unit, permit);
        }
    }
}

pub(super) struct Task {
    pub(super) approval: Approval,
    pulse: Option<mpsc::SyncSender<()>>,
    state: Arc<State>,
    handle: thread::JoinHandle<(Result<()>, Cleanup)>,
}
impl Task {
    pub(super) fn spawn(host: Host, approval: Approval) -> Result<Self> {
        let claim = Claim::shortcuts(approval.keys)?;
        let permit = OwnerPermit::acquire(&HYBRID_OWNER)?;
        let unit = approval.scope.unit;
        let state = Arc::new(State::new(unit, approval.power_generation, approval.keys));
        let mut cleanup = Cleanup {
            unit,
            permit: Some(permit),
            uncertain: false,
            after: state.after.clone(),
        };
        let (pulse, recv) = mpsc::sync_channel(1);
        let worker = state.clone();
        let selected = approval.clone();
        let handle = thread::Builder::new().name("gaming-mode".into()).spawn(
            crate::catalog::units::scoped(move || {
                let result = run(
                    &worker,
                    &selected,
                    host,
                    claim,
                    recv,
                    &mut cleanup.uncertain,
                );
                worker.running.store(false, Ordering::Release);
                worker.live.store(false, Ordering::Release);
                if !cleanup.uncertain {
                    // A hidden workspace might not paint another frame.
                    // Ordered cleanup is complete, release its permit now.
                    drop(cleanup.permit.take());
                }
                worker.after.finish(!cleanup.uncertain);
                (result, cleanup)
            }),
        )?;
        Ok(Self {
            approval,
            pulse: Some(pulse),
            state,
            handle,
        })
    }
    pub(super) fn stop(&mut self) {
        self.state.live.store(false, Ordering::Release);
        self.pulse = None;
    }
    pub(super) fn stopping(&self) -> bool {
        self.pulse.is_none()
    }
    pub(super) fn running(&self) -> bool {
        !self.stopping()
            && self.state.live.load(Ordering::Acquire)
            && self.state.running.load(Ordering::Acquire)
    }
    pub(super) fn finished(&self) -> bool {
        self.handle.is_finished()
    }
    pub(super) fn join(self) -> Result<(Result<()>, Cleanup)> {
        self.handle
            .join()
            .map_err(|_| anyhow::anyhow!("Advanced Shortcut Control stopped unexpectedly."))
    }
    pub(super) fn after(&self) -> AfterHybrid {
        self.state.after.clone()
    }
    pub(super) fn heartbeat(&self, keys: blocking::Keys) {
        if let Some(pulse) = &self.pulse {
            self.state.heartbeat(pulse, keys);
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn debug_shortcut(&self) -> Option<Option<(&'static str, bool)>> {
        if !self.running() {
            return None;
        }
        *self.state.debug.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn drive(
    state: &State,
    pulse: mpsc::Receiver<()>,
    mut sample: impl FnMut(blocking::Keys) -> Result<bool>,
) -> Result<()> {
    let mut previous = None;
    while state.live.load(Ordering::Acquire) {
        let current = state.current()?;
        // A wake already queued during startup may correspond to the
        // very sample we just processed. Never repeat that HID read.
        if previous != Some(current) {
            if !sample(current.1)? {
                break;
            }
            previous = Some(current);
            state.running.store(true, Ordering::Release);
        }
        match pulse.recv_timeout(HEARTBEAT.saturating_sub(current.0.elapsed())) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                anyhow::bail!("Advanced Shortcut Control heartbeat expired.");
            }
        }
    }
    Ok(())
}

fn run(
    state: &State,
    approval: &Approval,
    host: Host,
    mut claim: Claim,
    pulse: mpsc::Receiver<()>,
    uncertain: &mut bool,
) -> Result<()> {
    let scope = &approval.scope;
    if !state.live.load(Ordering::Acquire) {
        return Ok(());
    }
    state.current()?;
    on_user_desktop(|| Ok(()))?;
    *uncertain = true;
    let guard = match host.enter_hybrid(
        scope.unit,
        approval.identity.clone(),
        state.live.clone(),
        approval.power_generation,
    ) {
        Ok(guard) => guard,
        Err(error) => {
            *uncertain = input_mode::restoration_uncertain(&error);
            if !*uncertain && !state.live.load(Ordering::Acquire) {
                return Ok(());
            }
            return Err(error);
        }
    };
    let mut startup_failed = false;
    let mut coordinator = match assemble(approval, guard, state.live.clone(), &mut startup_failed) {
        Ok(coordinator) => coordinator,
        Err(error) => {
            *uncertain = startup_failed;
            return Err(error);
        }
    };
    let mut selected = approval.keys;
    let result = drive(state, pulse, |keys| {
        on_user_desktop(|| Ok(()))?;
        if selected != keys {
            claim.include(keys)?;
        }
        let active = coordinator.poll_with(scope, true, |physical| {
            state.current()?;
            if selected != keys {
                physical.update_shortcuts(keys.tab, keys.close)?;
                selected = keys;
            }
            Ok(())
        })?;
        #[cfg(debug_assertions)]
        if active {
            let last = coordinator.backend.blocker.debug_shortcut();
            *state.debug.lock().unwrap_or_else(|e| e.into_inner()) = last;
        }
        Ok(active)
    });
    state.running.store(false, Ordering::Release);
    let restore = coordinator.finish();
    *uncertain = coordinator.cleanup_failed || restore.is_err();
    drop(coordinator);
    drop(claim);
    restore?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_start_coalesces_ui_wakes_into_one_fresh_indicator_read() -> Result<()> {
        let tab = blocking::hybrid::keys(true, false);
        let close = blocking::hybrid::keys(false, true);
        let state = State::new(Unit::new(0x02b3, b"fixture", 1), 3, tab);
        let (wake, pulse) = mpsc::sync_channel(1);
        state.heartbeat(&wake, tab);
        state.latest.lock().unwrap().0 = Instant::now() - HEARTBEAT;
        for _ in 0..32 {
            state.heartbeat(&wake, close);
        }
        drop(wake);
        let mut reads = 0;
        drive(&state, pulse, |keys| {
            reads += 1;
            assert_eq!(keys, close);
            Ok(true)
        })?;
        assert_eq!(reads, 1);
        Ok(())
    }

    #[test]
    fn cancelled_or_stale_start_does_not_even_sample_the_indicator() {
        for cancel in [true, false] {
            let keys = blocking::hybrid::keys(true, true);
            let state = State::new(Unit::new(0x02b4, b"fixture", 1), 0, keys);
            let (wake, pulse) = mpsc::sync_channel(1);
            state.heartbeat(&wake, keys);
            if cancel {
                state.live.store(false, Ordering::Release);
            } else {
                state.latest.lock().unwrap().0 = Instant::now() - HEARTBEAT;
            }
            assert_eq!(
                drive(&state, pulse, |_| panic!("stale read")).is_ok(),
                cancel
            );
            assert!(!state.running.load(Ordering::Acquire));
        }
    }
}

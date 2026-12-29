//! One in-flight transfer per physical endpoint. No background polling
//! or frame queue. Revoke the ticket before leaving a task behind on a
//! stalled HID call. A readback may finish but no new write may start.
use super::*;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, TryRecvError},
};

const BUSY: &str = "Headset lighting is changing. Read again";
const TIMED_OUT: &str = "Lighting recovery timed out";
static ACTIVE: Mutex<BTreeSet<Unit>> = Mutex::new(BTreeSet::new());

// A late HID completion must never be mistaken for an editor reply.
pub(in crate::catalog::kraken) fn check_idle(pid: u16, arrival: Option<Unit>) -> Result<()> {
    if game_candidate(pid) {
        let selected = arrival.map(Unit::persistent);
        let active = ACTIVE.lock().map_err(|_| anyhow::anyhow!(BUSY))?;
        ensure!(
            !active
                .iter()
                .any(|u| u.pid == pid && selected.is_none_or(|s| s == *u)),
            BUSY
        );
    }
    Ok(())
}

struct Reservation(Unit);
impl Reservation {
    fn acquire(unit: Unit) -> Result<Self> {
        let key = unit.persistent();
        ensure!(
            ACTIVE
                .lock()
                .map_err(|_| anyhow::anyhow!(BUSY))?
                .insert(key),
            BUSY
        );
        Ok(Self(key))
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        ACTIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

pub(super) struct Task {
    result: Receiver<Result<Option<Receipt>>>,
    stop: Arc<AtomicBool>,
    deadline: Instant,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Task {
    pub(super) fn start(
        unit: Unit,
        deadline: Instant,
        previous: Option<Receipt>,
        target: Target,
    ) -> Result<Self> {
        #[cfg(test)]
        let open = super::tests::opener();
        #[cfg(not(test))]
        let open = open_selected;
        Self::run(unit, deadline, move |stop| {
            if stop.load(Ordering::Acquire) {
                return Ok(previous);
            }
            let mut device = open(unit)?;
            transfer::update(&mut *device, unit, previous, target, stop)
        })
    }

    fn run(
        unit: Unit,
        limit: Instant,
        work: impl FnOnce(&AtomicBool) -> Result<Option<Receipt>> + Send + 'static,
    ) -> Result<Self> {
        let deadline = scenes::recovery_deadline().map_or(limit, |d| d.min(limit));
        ensure!(Instant::now() < deadline, TIMED_OUT);
        let blocked = scenes::frame_lease().context(CHANGED)?;
        let (policy, expected) = scenes::frame_context(unit.pid).context(CHANGED)?;
        ensure!(
            unit == expected && game_candidate(unit.pid) && !unit.bluetooth,
            CHANGED
        );
        scenes::require_device_management(unit.pid)?;
        let ticket = Reservation::acquire(unit)?;
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (reply, result) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("Kraken lighting".into())
            .spawn(move || {
                let response = units::Scope::Device(unit).run(|| {
                    scenes::with_device_lighting(policy, || {
                        scenes::device_lighting_routes([(unit.pid, unit)].into());
                        scenes::with_management(&blocked, || {
                            scenes::with_recovery_deadline(deadline, || {
                                scenes::require_device_management(unit.pid)?;
                                work(&cancelled)
                            })
                        })
                    })
                });
                // Tear down the device, run loop, lease and reservation before
                // telling the parent it may issue a new request on this endpoint.
                drop(ticket);
                let _ = reply.send(response);
            })?;
        Ok(Self {
            result,
            stop,
            deadline,
        })
    }

    pub(super) fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub(super) fn result(&self, until: Option<Instant>) -> Result<Option<Option<Receipt>>> {
        match self.result.try_recv() {
            Ok(done) => return done.map(Some),
            Err(TryRecvError::Disconnected) => bail!(BUSY),
            Err(TryRecvError::Empty) => {}
        }
        let remaining = until
            .unwrap_or(self.deadline)
            .min(self.deadline)
            .saturating_duration_since(Instant::now());
        if until.is_none() && !remaining.is_zero() {
            return Ok(None);
        }
        match self.result.recv_timeout(remaining) {
            Ok(done) => done.map(Some),
            Err(_) => {
                self.cancel();
                bail!(TIMED_OUT)
            }
        }
    }
}

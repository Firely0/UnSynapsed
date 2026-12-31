//! Audio Meter has two distinct data sources. Windows can still supply a
//! passive default-output peak. A selected output requires a visible, live
//! desktop grant. Players get only the latest levels from that exact run.
//! No effect, profile, shortcut or remote request can start its monitor.
mod energy;
mod signal;
use crate::catalog::levels::{
    outputs::Key,
    surround::spectrum::{self, Reading},
};
use anyhow::{Context, Result, bail, ensure};
pub use energy::Energy;
pub(crate) use energy::ImpactSource;
pub use signal::Signal;
use std::{
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
pub use unsynapsed_base::meter::windows;

#[cfg(test)]
mod tests;

pub const AVAILABLE: bool = cfg!(any(windows, target_os = "macos", target_os = "linux"));

pub const SELECT: &str = "Start Audio Meter in Settings > Lighting first.";
pub const QUIET: &str = "No signal. Play audio on the selected output.";
pub const PRIVATE: &str = "Allow colors on local network lights when starting Audio Meter.";
pub const STOPPED: &str = "Audio meter stopped";
pub const MISSING: &str = "Audio meter unavailable";
pub const CALIBRATING: &str = "Calibrating…";
pub const LOUD: &str = "Playback is too loud. Lower the volume.";
const LOCKED: &str = "Could not verify an unlocked desktop session.";

const SAMPLE: Duration = Duration::from_millis(40);
const HEARTBEAT: Duration = Duration::from_secs(2);
const STALE: Duration = Duration::from_secs(2);
// A new Linux desktop listener can take up to five seconds to verify
// the active login. It still needs a heartbeat from the visible window.
const OPENING: Duration = Duration::from_secs(6);
const STARTUP: Duration = Duration::from_secs(30);
const SILENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Peak,
    Spectrum,
    Desk,
    Energy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Opening,
    Live { signal: Signal, sounding: bool },
    Ended(&'static str),
}
impl Status {
    pub fn ended(self) -> bool {
        matches!(self, Self::Ended(_))
    }
    fn frame(self, joining: bool) -> Result<Signal> {
        match self {
            Self::Live {
                signal,
                sounding: true,
            } if signal.energy().is_some_and(|e| !e.calibrated()) => bail!(CALIBRATING),
            Self::Live { signal, sounding } if !joining || sounding => Ok(signal),
            Self::Ended(message) => bail!(message),
            _ => bail!(QUIET),
        }
    }
}

struct Current {
    heartbeat: Instant,
    /// A recovered window may keep its color session, but cannot revive
    /// seat approval granted before the most recent missed haptic renewal.
    impacts_from: Instant,
    published: Instant,
    network: bool,
    status: Status,
}
impl Current {
    fn renew(&mut self, now: Instant) {
        if self.check(now).ended() {
            return;
        }
        if now.saturating_duration_since(self.heartbeat) >= energy::UI_LIMIT {
            self.impacts_from = now;
        }
        self.heartbeat = now;
    }
    fn check(&mut self, now: Instant) -> Status {
        let stale = if self.status == Status::Opening {
            OPENING
        } else {
            STALE
        };
        if !self.status.ended() && now.saturating_duration_since(self.heartbeat) >= HEARTBEAT {
            self.status = Status::Ended(STOPPED);
        } else if !self.status.ended() && now.saturating_duration_since(self.published) >= stale {
            self.status = Status::Ended(MISSING);
        }
        self.status
    }
    fn publish(&mut self, now: Instant, status: Status) -> bool {
        if self.check(now).ended() {
            return false;
        }
        self.published = now;
        self.status = status;
        !self.status.ended()
    }
}

type State = Mutex<Current>;
static ACTIVE: Mutex<Weak<State>> = Mutex::new(Weak::new());

struct Monitor {
    mode: Mode,
    started: Instant,
    received: Option<Instant>,
    sound: Option<Instant>,
    decay: signal::Decay,
}

impl Monitor {
    fn new(mode: Mode, now: Instant) -> Self {
        Self {
            mode,
            started: now,
            received: None,
            sound: None,
            decay: Default::default(),
        }
    }
    fn update(&mut self, now: Instant, input: Result<Option<Reading>>) -> Status {
        let age = now.saturating_duration_since(self.started);
        let Ok(input) = input else {
            return Status::Ended(MISSING);
        };
        let Some(frame) = input else {
            return if age >= STARTUP || self.received.is_some() {
                Status::Ended(MISSING)
            } else {
                Status::Opening
            };
        };
        if frame.at < self.started
            || frame.at > now
            || self.received.is_some_and(|t| t > frame.at)
            || now.saturating_duration_since(frame.at) >= STALE
            || !(0.0..=1.0).contains(&frame.peak)
            || !(0.0..=(frame.peak + 0.0001).min(1.)).contains(&frame.rms)
            || frame.bands.iter().any(|&v| v > 60)
        {
            return Status::Ended(MISSING);
        }
        self.received = Some(frame.at);
        if frame.sounding() {
            self.sound = Some(frame.at)
        }
        if self.sound.map_or(age >= STARTUP, |last| {
            now.saturating_duration_since(last) >= SILENCE
        }) {
            return Status::Ended(QUIET);
        }
        let signal = self.decay.sample(self.mode, frame, frame.at);
        if let Some(energy) = signal.energy()
            && !energy.calibrated()
            && age >= STARTUP
        {
            return Status::Ended(if energy.too_loud() {
                LOUD
            } else {
                "Calibration timed out. Start again when ready."
            });
        }
        Status::Live {
            signal,
            sounding: frame.sounding(),
        }
    }

    fn follow<R>(
        mut self,
        owner: &Weak<State>,
        mut unlocked: impl FnMut() -> bool,
        start: impl FnOnce() -> Result<R>,
    ) where
        R: FnMut() -> Result<Option<Reading>>,
    {
        // The window may have closed, stopped or expired while waiting
        // for the login listener. Check again before opening the output.
        let Some(run) = owner.upgrade() else { return };
        if !status(&run).is_ok_and(|s| !s.ended()) {
            return;
        }
        let publish = |run: &State, frame| {
            run.lock()
                .is_ok_and(|mut state| state.publish(Instant::now(), frame))
        };
        if !unlocked() {
            publish(&run, Status::Ended(LOCKED));
            return;
        }
        let Ok(mut read) = start() else {
            publish(&run, Status::Ended(MISSING));
            return;
        };
        drop(run);
        while let Some(run) = owner.upgrade() {
            if !unlocked() {
                publish(&run, Status::Ended(LOCKED));
                break;
            }
            let reading = read();
            if !publish(&run, self.update(Instant::now(), reading)) {
                break;
            }
            drop(run);
            thread::park_timeout(SAMPLE);
        }
    }
}

/// Owned by the desktop for the lifetime of the user's approval. It must
/// renew the approval while visible. An expired or stopped run cannot revive.
pub struct Session(Arc<State>);
impl Drop for Session {
    fn drop(&mut self) {
        self.update(false);
    }
}

impl Session {
    fn new(now: Instant, network: bool) -> Self {
        Self(Arc::new(Mutex::new(Current {
            heartbeat: now,
            impacts_from: now,
            published: now,
            network,
            status: Status::Opening,
        })))
    }

    pub fn start(key: Key, mode: Mode, network: bool) -> Result<Self> {
        ensure!(AVAILABLE && !crate::TEST_SUPPORT && key != [0; 32], MISSING);
        let mut slot = ACTIVE.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
        if let Some(previous) = slot.upgrade() {
            ensure!(status(&previous)?.ended(), STOPPED);
        }
        let now = Instant::now();
        let session = Self::new(now, network);
        let owner = Arc::downgrade(&session.0);
        let watch = owner.clone();
        thread::Builder::new()
            .name("lighting-levels".into())
            .spawn(move || {
                let worker = thread::current();
                let wake = crate::wake::Wake::new(move || worker.unpark());
                let desktop = crate::desktop::Session::open(wake);
                Monitor::new(mode, now).follow(
                    &watch,
                    || desktop.as_ref().is_ok_and(|s| s.ended().is_none()),
                    || {
                        let source = spectrum::Meter::selected(key)?;
                        Ok(move || source.reading())
                    },
                );
            })?;
        *slot = owner;
        Ok(session)
    }

    pub fn update(&self, visible: bool) -> Status {
        let Ok(mut current) = self.0.lock() else {
            return Status::Ended(STOPPED);
        };
        let now = Instant::now();
        if !visible {
            current.status = Status::Ended(STOPPED)
        }
        current.renew(now);
        current.status
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(status: Status) -> Self {
        let session = Self::new(Instant::now(), false);
        session.0.lock().unwrap().status = status;
        session
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn advance(&self, next: Status) {
        self.0.lock().unwrap().publish(Instant::now(), next);
    }
}

fn status(owner: &State) -> Result<Status> {
    let mut current = owner.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
    Ok(current.check(Instant::now()))
}

enum Source {
    #[cfg(windows)]
    Passive(unsynapsed_base::meter::Meter),
    Selected(Weak<State>),
}
pub struct Meter(Source);

impl Meter {
    fn join(run: &Arc<State>, network: bool) -> Result<Self> {
        let mut current = run.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
        ensure!(!network || current.network, PRIVATE);
        current.check(Instant::now()).frame(true)?;
        Ok(Self(Source::Selected(Arc::downgrade(run))))
    }
    /// Validate the original source again just before a rendered lighting
    /// frame leaves the computer. Silence is valid once a session is live.
    pub fn check_network_frame(&self) -> Result<()> {
        match &self.0 {
            #[cfg(windows)]
            Source::Passive(_) => Ok(()),
            Source::Selected(run) => {
                let state = run.upgrade().context(STOPPED)?;
                let mut current = state.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
                ensure!(current.network, PRIVATE);
                current.check(Instant::now()).frame(false)?;
                Ok(())
            }
        }
    }

    pub fn frame(&mut self) -> Result<Signal> {
        match &mut self.0 {
            #[cfg(windows)]
            Source::Passive(meter) => meter.peak().map(Signal::from),
            Source::Selected(run) => {
                let current = run.upgrade().context(STOPPED)?;
                status(&current)?.frame(false)
            }
        }
    }

    pub fn peak(&mut self) -> Result<f32> {
        self.frame().map(Signal::peak)
    }
}

pub fn open() -> Result<Meter> {
    Selection::current().open(false)
}

#[derive(Clone, Debug)]
enum Pending {
    #[cfg(windows)]
    Passive,
    Selected(Weak<State>),
    Denied(&'static str),
}

/// Pin the request to the current run before handing it to a lamp or
/// bridge worker. A queued request can neither inherit a later approval
/// nor switch to Windows' default peak if the selected source is lost.
#[derive(Clone, Debug)]
pub struct Selection(Pending);

impl Selection {
    /// Reads the application's current selection only. This does not start
    /// a monitor, open a playback endpoint or access the network.
    pub fn current() -> Self {
        #[cfg(test)]
        if let Some(run) = tests::simulated() {
            return Self(Pending::Selected(Arc::downgrade(&run)));
        }
        let Ok(active) = ACTIVE.lock() else {
            return Self(Pending::Denied(STOPPED));
        };
        if active.strong_count() != 0 {
            return Self(Pending::Selected(active.clone()));
        }
        #[cfg(windows)]
        if !crate::TEST_SUPPORT {
            return Self(Pending::Passive);
        }
        Self(Pending::Denied(SELECT))
    }

    /// Check permission without opening Windows COM on the caller's thread.
    pub fn check_network(&self) -> Result<()> {
        #[cfg(windows)]
        if matches!(self.0, Pending::Passive) {
            return Ok(());
        }
        self.open_network().map(drop)
    }

    pub fn open_network(&self) -> Result<Meter> {
        self.open(true)
    }

    fn open(&self, network: bool) -> Result<Meter> {
        match &self.0 {
            Pending::Selected(run) => Meter::join(&run.upgrade().context(STOPPED)?, network),
            #[cfg(windows)]
            Pending::Passive => Ok(Meter(Source::Passive(unsynapsed_base::meter::open()?))),
            Pending::Denied(reason) => bail!(*reason),
        }
    }
}

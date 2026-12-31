//! Share the verified monitor for an exact playback endpoint. The optional
//! default follower used by displays and haptics is a separate subscription.
//! A fixed lighting source can never be redirected to the next default.
use super::*;
use std::{collections::BTreeMap, sync::Weak};

const STOPPED: &str = "Audio meter stopped";
const MISSING: &str = "Selected playback device disconnected or ambiguous.";

type Pool = Mutex<BTreeMap<Key, Weak<Monitor>>>;
static OUTPUTS: Pool = Pool::new(BTreeMap::new());

struct Monitor {
    bus: Shared,
    state: Arc<Mutex<State>>,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.bus.stop();
    }
}
impl Monitor {
    fn from_pool(
        pool: &Pool,
        key: Key,
        spawn: impl FnOnce(Worker) -> Result<()>,
    ) -> Result<Arc<Self>> {
        ensure!(key != [0; 32], MISSING);
        let mut available = pool.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
        available.retain(|_, service| service.strong_count() != 0);
        if let Some(active) = available.get(&key).and_then(Weak::upgrade)
            && !active.bus.stopped()
        {
            return Ok(active);
        }
        let monitor = Arc::new(Self {
            bus: Shared::new(Mix::default()),
            state: Arc::default(),
        });
        spawn(Worker {
            bus: monitor.bus.clone(),
            state: monitor.state.clone(),
            key,
            allowed: None,
            fft: Transform::new(),
        })?;
        available.insert(key, Arc::downgrade(&monitor));
        Ok(monitor)
    }

    fn acquire(key: Key) -> Result<Arc<Self>> {
        ensure!(!crate::TEST_SUPPORT, STOPPED);
        Self::from_pool(&OUTPUTS, key, Worker::spawn)
    }

    fn sample(&self) -> Result<Option<(Instant, Levels)>> {
        let state = self.state.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
        if let Some(e) = &state.failure {
            bail!("{e}");
        }
        ensure!(!self.bus.stopped(), STOPPED);
        Ok(state.levels)
    }

    fn select(self: Arc<Self>) -> Result<Meter> {
        let granted = Instant::now();
        {
            let mut state = self.state.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
            state.flush = true;
            state.reading = None;
            state.viewers += 1;
        }
        Ok(Meter(Output::Fixed(Arc::new(Selection {
            monitor: self,
            granted,
        }))))
    }
}

impl Worker {
    fn spawn(mut self) -> Result<()> {
        thread::Builder::new()
            .name("output-spectrum".to_owned())
            .spawn(move || {
                if let Err(e) = self.listen() {
                    if let Ok(mut state) = self.state.lock() {
                        state.levels = None;
                        state.failure = Some(format!("{e:#}"));
                    }
                    self.bus.fail();
                }
            })?;
        Ok(())
    }
}

pub(super) fn resolve(
    devices: outputs::Endpoints,
    key: Key,
    must_be_default: bool,
) -> Result<String> {
    let list = outputs::describe(&devices)?;
    ensure!(
        !must_be_default || list.active == key,
        "The default audio device changed. Refresh the device list."
    );
    let index = list
        .available
        .iter()
        .position(|output| output.key == key)
        .context(MISSING)?;
    Ok(devices.1.into_iter().nth(index).context(MISSING)?.0)
}

pub(super) fn devices() -> Result<outputs::Endpoints> {
    ensure!(!crate::TEST_SUPPORT, STOPPED);
    backend::endpoints(crate::catalog::levels::Flow::Playback)
}

#[derive(Default)]
struct DefaultOutput {
    key: Option<Key>,
    changed_at: Option<Instant>,
    monitor: Option<Arc<Monitor>>,
    failure: Option<String>,
}

impl DefaultOutput {
    fn active(&self) -> bool {
        self.failure.is_none()
            && self
                .monitor
                .as_ref()
                .is_none_or(|monitor| !monitor.bus.stopped())
    }

    fn update(
        &mut self,
        key: Key,
        acquire: impl FnOnce(Key) -> Result<Arc<Monitor>>,
    ) -> Result<()> {
        if self.key != Some(key) {
            self.monitor = Some(acquire(key)?);
            self.key = Some(key);
            self.changed_at = Some(Instant::now());
        }
        Ok(())
    }

    fn sample(&self) -> Result<Option<(Instant, Levels)>> {
        if let Some(e) = &self.failure {
            bail!("{e}");
        }
        match &self.monitor {
            None => Ok(None),
            Some(monitor) => Ok(monitor
                .sample()?
                .filter(|(at, _)| self.changed_at.is_none_or(|changed| *at >= changed))),
        }
    }
}

static DEFAULT: Mutex<Weak<Mutex<DefaultOutput>>> = Mutex::new(Weak::new());

#[derive(Clone)]
enum Output {
    Default(Arc<Mutex<DefaultOutput>>, Instant),
    Fixed(Arc<Selection>),
    Bounded(Arc<Monitor>),
}

struct Selection {
    monitor: Arc<Monitor>,
    granted: Instant,
}
impl Drop for Selection {
    fn drop(&mut self) {
        if let Ok(mut state) = self.monitor.state.lock() {
            state.viewers -= 1;
            if state.viewers == 0 {
                state.reading = None;
            }
        }
    }
}

#[derive(Clone)]
pub struct Meter(Output);

impl Meter {
    /// Isolate the focused controller preview from long-lived subscriptions.
    /// Its worker must stop when permission expires, even if USB is busy.
    pub(crate) fn bounded(allowed: impl Fn() -> bool + Send + 'static) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT && allowed(), STOPPED);
        let monitor = Arc::new(Monitor {
            bus: Shared::new(Mix::default()),
            state: Arc::default(),
        });
        Worker {
            bus: monitor.bus.clone(),
            state: monitor.state.clone(),
            key: [0; 32], // Resolved once by the audio worker.
            allowed: Some(Box::new(allowed)),
            fft: Transform::new(),
        }
        .spawn()?;
        Ok(Self(Output::Bounded(monitor)))
    }

    /// For an explicitly chosen playback endpoint. No automatic fallback,
    /// including if a similarly named device replaces it.
    pub fn selected(key: Key) -> Result<Self> {
        Monitor::acquire(key)?.select()
    }

    /// Only fixed lighting subscriptions can read frequency-weighted
    /// levels. Never return data collected before the current selection.
    pub fn reading(&self) -> Result<Option<Reading>> {
        let Output::Fixed(fixed) = &self.0 else {
            bail!(STOPPED)
        };
        let state = fixed
            .monitor
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!(STOPPED))?;
        ensure!(
            state.failure.is_none() && !fixed.monitor.bus.stopped(),
            STOPPED
        );
        Ok(state.reading.filter(|v| v.at >= fixed.granted))
    }

    /// Explicit display and seat subscriptions follow the default playback
    /// output. The watcher holds no strong reference while querying the OS.
    pub fn start() -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, STOPPED);
        let mut current = DEFAULT.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
        if let Some(active) = current.upgrade()
            && active.lock().is_ok_and(|watch| watch.active())
        {
            return Ok(Self(Output::Default(active, Instant::now())));
        }
        let output = Arc::new(Mutex::new(DefaultOutput::default()));
        let watch = Arc::downgrade(&output);
        thread::Builder::new()
            .name("output-selection".into())
            .spawn(move || {
                while watch.strong_count() != 0 {
                    let next = devices().and_then(|d| Ok(outputs::describe(&d)?.active));
                    {
                        let Some(owner) = watch.upgrade() else { break };
                        let Ok(mut route) = owner.lock() else { break };
                        if let Err(e) = next.and_then(|key| route.update(key, Monitor::acquire)) {
                            route.monitor = None;
                            route.failure = Some(format!("{e:#}"));
                            break;
                        }
                    }
                    thread::park_timeout(Duration::from_secs(1));
                }
            })?;
        *current = Arc::downgrade(&output);
        Ok(Self(Output::Default(output, Instant::now())))
    }

    pub fn levels(&self) -> Result<Option<Levels>> {
        Ok(self.sample()?.map(|(_, levels)| levels))
    }

    pub(crate) fn sample(&self) -> Result<Option<(Instant, Levels)>> {
        match &self.0 {
            Output::Default(value, granted) => Ok(value
                .lock()
                .map_err(|_| anyhow::anyhow!(STOPPED))?
                .sample()?
                .filter(|(at, _)| *at >= *granted && at.elapsed() < FRESH)),
            // A lighting grant allows only reading() and its queue flush.
            Output::Fixed(_) => bail!(STOPPED),
            Output::Bounded(monitor) => monitor.sample(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_output_survives_default_and_label_changes_but_not_removal() {
        let route = |active: &str, ids: &[&str]| {
            (
                active.into(),
                ids.iter()
                    .map(|id| (id.to_string(), "Headphones".to_string(), None))
                    .collect(),
            )
        };
        let first = outputs::key("first");
        for active in ["first", "other"] {
            assert_eq!(
                resolve(route(active, &["other", "first"]), first, false).unwrap(),
                "first"
            );
        }
        assert!(resolve(route("other", &["first", "other"]), first, true).is_err());
        assert!(resolve(route("first", &["first", "other"]), first, true).is_ok());
        assert!(resolve(route("other", &["other"]), first, false).is_err());
        assert!(resolve(route("gone", &["first"]), first, false).is_err());
        assert!(resolve(route("first", &["first", "first"]), first, false).is_err());
        assert!(resolve(route("first", &["first", ""]), first, false).is_err());
        assert!(Meter::selected(first).is_err() && Meter::start().is_err());
    }

    #[test]
    fn default_and_selected_consumers_share_one_source_then_release_independently() -> Result<()> {
        let pool = Pool::default();
        let mut workers = vec![];
        let mut acquire = |key| {
            Monitor::from_pool(&pool, key, |worker| {
                workers.push(worker);
                Ok(())
            })
        };
        let mut display = DefaultOutput::default();
        display.update([1; 32], &mut acquire)?;
        let fixed = acquire([1; 32])?;
        display.update([1; 32], &mut acquire)?;
        let seat = acquire([1; 32])?;
        display.update([2; 32], &mut acquire)?;
        assert_eq!(workers.len(), 2);
        let frame = (Instant::now(), Levels([42; 32]));
        workers[0].state.lock().unwrap().levels = Some(frame);
        assert_eq!(fixed.sample()?, Some(frame));
        assert_eq!(seat.sample()?, Some(frame));
        assert_eq!(display.sample()?, None);
        drop(display);
        drop(seat);
        assert!(workers[1].bus.stopped());
        assert!(!workers[0].bus.stopped());
        drop(fixed);
        assert!(workers[0].bus.stopped());
        Ok(())
    }

    #[test]
    fn a_new_viewer_cannot_read_preapproval_levels_or_keep_them_after_release() -> Result<()> {
        let pool = Pool::default();
        let monitor = Monitor::from_pool(&pool, [9; 32], |_| Ok(()))?;
        let frame = Reading {
            at: Instant::now(),
            peak: 0.4,
            rms: 0.22,
            bands: [35; 32],
        };
        monitor.state.lock().unwrap().reading = Some(frame);
        let viewer = monitor.clone().select()?;
        assert_eq!(viewer.reading()?, None);
        assert!(monitor.state.lock().unwrap().flush);
        let current = Reading {
            at: Instant::now(),
            ..frame
        };
        monitor.state.lock().unwrap().reading = Some(current);
        assert_eq!(viewer.reading()?, Some(current));
        let another = viewer.clone();
        drop(viewer);
        assert_eq!(another.reading()?, Some(current));
        drop(another);
        let state = monitor.state.lock().unwrap();
        assert_eq!(state.viewers, 0);
        assert!(state.reading.is_none());
        Ok(())
    }

    #[test]
    fn default_followers_wait_for_fresh_audio_after_permission_or_output_changes() -> Result<()> {
        let pool = Pool::default();
        let monitor = Monitor::from_pool(&pool, [2; 32], |_| Ok(()))?;
        let mut route = DefaultOutput::default();
        let frame = Levels([12; 32]);
        let now = Instant::now();
        *monitor.state.lock().unwrap() = State {
            levels: Some((now - Duration::from_millis(1), frame)),
            ..Default::default()
        };
        route.update([2; 32], |_| Ok(monitor.clone()))?;
        assert_eq!(route.sample()?, None);
        let route = Arc::new(Mutex::new(route));
        let approved = Instant::now();
        monitor.state.lock().unwrap().levels = Some((approved, frame));
        let existing = Meter(Output::Default(route.clone(), approved));
        let later = Meter(Output::Default(route, approved + PERIOD));
        assert_eq!(existing.levels()?, Some(frame));
        assert_eq!(later.levels()?, None);
        assert!(monitor.clone().select()?.levels().is_err());
        Ok(())
    }

    #[test]
    fn failed_sources_cannot_reopen_existing_subscriptions() -> Result<()> {
        let pool = Pool::default();
        assert!(Monitor::from_pool(&pool, [0; 32], |_| panic!()).is_err());
        let selected = Monitor::from_pool(&pool, [5; 32], |_| Ok(()))?;
        selected.bus.fail();
        let replacement = Monitor::from_pool(&pool, [5; 32], |_| Ok(()))?;
        assert!(selected.sample().is_err());
        assert_eq!(replacement.sample()?, None);
        assert!(!Arc::ptr_eq(&selected, &replacement));
        Ok(())
    }
}

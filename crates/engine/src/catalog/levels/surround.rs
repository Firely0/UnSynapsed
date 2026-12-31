//! Session-only audio routing. Mic preview and the stream mixer open only
//! selected inputs. Only the explicit system route can temporarily select a
//! playback default. No file recording or driver installation.
use super::{
    backend,
    outputs::{self, Key, List},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub mod blade;
pub mod broadcast;
#[cfg(any(windows, target_os = "macos"))]
pub mod cable;
pub mod clients;
mod dsp;
trait Render: Send + 'static {
    fn render(&mut self, samples: usize, n: usize, set: impl FnMut(usize, f32));
}
#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg(any(windows, target_os = "macos"))]
use native::play;
#[cfg(target_os = "linux")]
pub(in crate::catalog) use pulse::connect as local_pulse;
#[cfg(target_os = "linux")]
use pulse::play;
#[cfg(target_os = "linux")]
pub use pulse::{AppStream, StreamKey, StreamRoutes};
pub mod recording;
pub mod spatial;
pub mod spectrum;
pub mod system;
#[cfg(test)]
mod tests;
pub mod voice;
pub const SPEAKERS: &str = "Speaker Configurations";
pub const HEADPHONES: &str = "Spatial Audio";
pub fn demo(pid: u16) -> Option<&'static str> {
    if supported(pid) {
        Some(SPEAKERS)
    } else if spatial::supported(pid) {
        Some(HEADPHONES)
    } else {
        None
    }
}
pub fn supported(pid: u16) -> bool {
    matches!(pid, 1392 | 1442 | 3942)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub pid: u16,
    pub blade: Option<blade::Port>,
    pub front: Option<Key>,
    pub rear: Option<Key>,
    /// None mirrors the front playback endpoint. A third, independent source
    /// lets this app process both speakers without hearing its own output.
    pub source: Option<Key>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Test,
    Align,
    /// Plays a user-selected channel or all speakers in clockwise order.
    Audition {
        height: bool,
        channel: Option<u8>,
    },
    Live,
    Mic,
    Sidetone,
}
impl Mode {
    pub fn captures_mic(self) -> bool {
        matches!(self, Self::Mic | Self::Sidetone)
    }
    pub fn duration(self) -> Option<Duration> {
        match self {
            Self::Test => Some(Duration::from_secs(8)),
            Self::Align => Some(Duration::from_secs(12)),
            Self::Audition { height, channel } => Some(Duration::from_secs(if channel.is_some() {
                1
            } else if height {
                11
            } else {
                7
            })),
            Self::Live | Self::Sidetone => None,
            Self::Mic => Some(Duration::from_secs(60)),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mix {
    pub master: u8,
    pub front: u8,
    pub rear: u8,
    pub mute: bool,
    pub delay: i16,
    pub duplicate: bool,
    pub eq: [[i8; 3]; 2],
    /// Additional stereo title EQ on the dual-speaker route only.
    pub speaker_curve: [i8; 10],
    pub headphones: Option<spatial::Plan>,
    pub mic: Option<voice::Plan>,
    pub blade: Option<blade::Port>,
}
impl Default for Mix {
    fn default() -> Self {
        Self {
            master: 100,
            front: 100,
            rear: 80,
            mute: false,
            delay: 0,
            duplicate: false,
            eq: [[0; 3]; 2],
            speaker_curve: [0; 10],
            headphones: None,
            mic: None,
            blade: None,
        }
    }
}
impl Mix {
    /// Dry voice only. The renderer limits output independently of the
    /// saved percentage. Zero ends capture instead of recording in silence.
    pub fn sidetone(percent: u8) -> Self {
        Self {
            rear: percent,
            mic: Some(voice::Plan::default()),
            ..Default::default()
        }
    }
    fn valid_for(self, pid: u16) -> bool {
        self.valid() && self.mic.is_none_or(|p| p.accepts(pid))
    }
    fn dry_sidetone(self) -> bool {
        (1..=100).contains(&self.rear) && self == Self::sidetone(self.rear)
    }
    pub fn valid(&self) -> bool {
        self.blade.is_none_or(|port| {
            self.headphones.is_some_and(|p| {
                !p.enabled && (port == blade::Port::Headphones || p.eq[..3] == [0; 3])
            })
        }) && self.headphones.is_none_or(|p| p.valid())
            && self
                .mic
                .is_none_or(|p| self.headphones.is_none() && p.valid())
            && self.master <= 100
            && self.front <= 100
            && self.rear <= 100
            && (-100..=100).contains(&self.delay)
            && self.eq.iter().flatten().all(|g| (-6..=6).contains(g))
            && (self.speaker_curve == [0; 10]
                || (self.headphones.is_none()
                    && self.mic.is_none()
                    && self.speaker_curve.iter().all(|g| (-12..=12).contains(g))))
    }
}
#[derive(Debug, PartialEq)]
enum Source {
    Monitor(String),
    SelectedInput(String),
    Microphone(voice::Input),
}
#[derive(Debug)]
struct Endpoints {
    front: Option<String>,
    rear: String,
    source: Option<Source>,
}
impl Route {
    // An app route supplies exactly one end of the stream. The other end
    // belongs to the chosen virtual cable or our own PipeWire node.
    fn processed_mode(self, mix: Mix) -> Result<Mode> {
        let internal = blade::supported(self.pid);
        let mode = match (mix.mic, mix.headphones, self.source, self.rear) {
            (Some(_), None, Some(_), None) if voice::supported(self.pid) => Mode::Mic,
            (None, Some(_), None, Some(_))
                if (internal && cfg!(any(windows, target_os = "linux")))
                    || super::PRODUCTS.get(&self.pid).is_some_and(|p| {
                        !p.bluetooth && matches!(p.family, "Audio" | "Audio earphones" | "Earbuds")
                    }) =>
            {
                Mode::Live
            }
            _ => bail!("Choose a connected headset input or output."),
        };
        ensure!(
            self.front.is_none()
                && self.blade == mix.blade
                && internal == self.blade.is_some()
                && mix.valid_for(self.pid)
                && !mix.mute
                && mix.delay == 0,
            "Check the selected audio device and levels."
        );
        Ok(mode)
    }

    pub fn render_output(&self, output: &outputs::Output) -> bool {
        if blade::supported(self.pid) {
            output.pid.is_none()
                && self
                    .blade
                    .is_some_and(|port| output.blade == Some((self.pid, port)))
        } else {
            self.blade.is_none() && output.pid == Some(self.pid)
        }
    }
    pub fn monitor_source(&self, output: &outputs::Output) -> bool {
        (self.blade.is_none() || output.blade.is_none())
            && output.pid != Some(self.pid)
            && self.rear != Some(output.key)
    }
    pub fn ready(self, list: &List) -> bool {
        if self.front.is_none() {
            return (spatial::supported(self.pid)
                || blade::supported(self.pid)
                || (!supported(self.pid)
                    && crate::catalog::game_audio::Output.available(self.pid)))
                && (self.blade.is_none() || self.source.is_some())
                && self.rear.is_some()
                && self.rear != self.source
                && list
                    .available
                    .iter()
                    .any(|o| self.render_output(o) && self.rear == Some(o.key))
                && self.source.is_none_or(|id| {
                    list.available
                        .iter()
                        .any(|o| self.monitor_source(o) && o.key == id)
                });
        }
        let (Some(front), Some(rear)) = (self.front, self.rear) else {
            return false;
        };
        supported(self.pid)
            && front != rear
            && list
                .available
                .iter()
                .any(|e| e.key == front && e.pid != Some(self.pid))
            && list
                .available
                .iter()
                .any(|e| e.key == rear && e.pid == Some(self.pid))
            && self.source.is_none_or(|s| {
                s != rear
                    && s != front
                    && list
                        .available
                        .iter()
                        .any(|e| e.key == s && e.pid != Some(self.pid))
            })
    }
    fn resolve(self, devices: &outputs::Endpoints, mode: Mode) -> Result<Endpoints> {
        let mut list = outputs::describe(devices)?;
        if self.blade.is_some() {
            blade::annotate(&mut list);
        }
        let name = |id| {
            devices
                .1
                .iter()
                .find(|(n, _, _)| Some(outputs::key(n)) == id)
                .map(|(s, _, _)| s.clone())
                .context("Speaker disconnected")
        };
        if mode.captures_mic() {
            ensure!(
                voice::ready(self, &list),
                "Select the headset and its microphone."
            );
            return Ok(Endpoints {
                front: None,
                rear: name(self.rear)?,
                source: Some(Source::Microphone(voice::resolve(self)?)),
            });
        }
        ensure!(
            self.ready(&list),
            "Confirm the front, rear and source devices."
        );
        let live = mode == Mode::Live;
        Ok(Endpoints {
            front: (self.front.is_some() && (!live || self.source.is_some()))
                .then(|| name(self.front))
                .transpose()?,
            rear: name(self.rear)?,
            source: live
                .then(|| name(self.source.or(self.front)))
                .transpose()?
                .map(Source::Monitor),
        })
    }
}

#[derive(Clone)]
struct Shared {
    #[cfg(any(windows, target_os = "linux"))]
    blade: Option<blade::Guard>,
    #[cfg(any(windows, target_os = "macos"))]
    cable: Option<Arc<cable::Guard>>,
    meters: Option<Arc<system::Meters>>,
    stop: Arc<AtomicBool>,
    sidetone: Option<Arc<Sidetone>>,
    #[cfg(any(windows, target_os = "macos"))]
    watched_mic: Option<Route>,
    failed: Arc<AtomicBool>,
    mix: Arc<Mutex<Mix>>,
    opened: Arc<AtomicBool>,
    peak: Arc<std::sync::atomic::AtomicU8>,
    playing: Arc<std::sync::atomic::AtomicU8>,
}
struct Sidetone {
    loud: AtomicBool,
}
impl Shared {
    fn new(mix: Mix) -> Self {
        Self {
            #[cfg(any(windows, target_os = "linux"))]
            blade: None,
            #[cfg(any(windows, target_os = "macos"))]
            cable: None,
            meters: None,
            stop: Default::default(),
            sidetone: None,
            #[cfg(any(windows, target_os = "macos"))]
            watched_mic: None,
            failed: Default::default(),
            mix: Arc::new(Mutex::new(mix)),
            opened: Default::default(),
            playing: Default::default(),
            peak: Default::default(),
        }
    }
    fn duration(&self, mode: Mode) -> Option<Duration> {
        #[cfg(any(windows, target_os = "macos"))]
        if self.cable.is_some() && mode == Mode::Mic {
            return None;
        }
        if mode == Mode::Test
            && let Some(meters) = &self.meters
        {
            if meters.solo.is_some() {
                return Some(Duration::from_secs(1));
            }
            if meters.test_heights {
                return Some(Duration::from_secs(12));
            }
        }
        mode.duration()
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.failed.load(Ordering::Acquire)
    }
    fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    fn fail(&self) {
        self.failed.store(true, Ordering::Release);
    }
    fn preview_stopped(&self) -> Result<bool> {
        ensure!(!self.failed.load(Ordering::Acquire), PREVIEW_FAILED);
        Ok(self.stop.load(Ordering::Acquire))
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn follow(&self, mode: Mode, mut check: impl FnMut() -> Result<()>) -> Result<()> {
        if let Some(cable) = &self.cable {
            cable.prime(self)?;
            if self.preview_stopped()? {
                return Ok(());
            }
        }
        let start = Instant::now();
        let mut last_check = start;
        #[cfg(windows)]
        let mut port_check = start;
        #[cfg(windows)]
        if let Some(guard) = self.blade {
            guard.check(&backend::blade_ports()?)?;
        }
        self.opened.store(true, Ordering::Release);
        while !self.stopped() && self.duration(mode).is_none_or(|end| start.elapsed() < end) {
            #[cfg(windows)]
            if let Some(guard) = self.blade
                && port_check.elapsed() >= blade::CHECK_INTERVAL
            {
                guard.check(&backend::blade_ports()?)?;
                port_check = Instant::now();
            }
            if let Some(cable) = &self.cable {
                if last_check.elapsed() >= Duration::from_secs(1) {
                    check()?;
                    cable.check()?;
                    cable.resolve()?;
                    last_check = Instant::now();
                }
            } else if let Some(route) = self.watched_mic {
                if last_check.elapsed() >= Duration::from_secs(1) {
                    check()?;
                    voice::recheck(route)?;
                    last_check = Instant::now();
                }
            } else if mode == Mode::Live && last_check.elapsed() >= Duration::from_secs(2) {
                check()?;
                last_check = Instant::now();
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        ensure!(
            !self.failed.load(Ordering::Acquire),
            "Playback stopped. Check the selected audio devices."
        );
        Ok(())
    }
}

const PREVIEW_FAILED: &str = "Playback stopped. Check the selected audio devices.";

// The preview's wall clock starts after silent output priming. It cannot
// prove that the last pulse was rendered, especially for a one-second solo.
// Require both the elapsed time and completed buffers from the same sink.
struct Preview<'a> {
    bus: &'a Shared,
    meters: &'a system::Meters,
    duration: Duration,
    started: Instant,
    advanced: Instant,
    position_ms: u32,
}
impl<'a> Preview<'a> {
    fn begin(bus: &'a Shared, now: Instant) -> Result<Self> {
        let preview = Self {
            bus,
            meters: bus.meters.as_deref().context(PREVIEW_FAILED)?,
            duration: bus.duration(Mode::Test).context(PREVIEW_FAILED)?,
            started: now,
            advanced: now,
            position_ms: 0,
        };
        if !bus.preview_stopped()? {
            bus.opened.store(true, Ordering::Release);
        }
        Ok(preview)
    }
    fn running(&mut self, now: Instant) -> Result<bool> {
        if self.bus.preview_stopped()? {
            return Ok(false);
        }
        let position = self.meters.preview_ms.load(Ordering::Acquire);
        if position > self.position_ms {
            self.position_ms = position;
            self.advanced = now;
        }
        let elapsed = now.duration_since(self.started);
        if elapsed >= self.duration && Duration::from_millis(position.into()) >= self.duration {
            return Ok(false);
        }
        // Bound a completely stalled device and a stream that keeps
        // requesting tiny blocks but never clocks the whole test.
        const GRACE: Duration = Duration::from_secs(2);
        ensure!(
            now.duration_since(self.advanced) < GRACE && elapsed < self.duration + GRACE,
            PREVIEW_FAILED
        );
        Ok(true)
    }
}
impl Drop for Preview<'_> {
    fn drop(&mut self) {
        self.bus.opened.store(false, Ordering::Release);
    }
}

pub struct Session {
    pub route: Route,
    pub mode: Mode,
    pub profile: String,
    handle: Option<JoinHandle<Result<()>>>,
    shared: Shared,
}
impl Session {
    #[cfg(feature = "test-support")]
    pub fn simulated_monitor(pid: u16, mix: Mix) -> Self {
        let shared = Shared::new(mix);
        shared.opened.store(true, Ordering::Release);
        Self {
            route: Route {
                pid,
                source: Some([1; 32]),
                rear: Some([2; 32]),
                ..Default::default()
            },
            profile: "Default".into(),
            mode: Mode::Live,
            handle: None,
            shared,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn simulated_app_mic(pid: u16) -> Self {
        let shared = Shared::new(Mix {
            mic: Some(voice::Plan::default()),
            ..Default::default()
        });
        shared.opened.store(true, Ordering::Release);
        Self {
            route: Route {
                pid,
                source: Some([5; 32]),
                ..Default::default()
            },
            profile: "Default".into(),
            mode: Mode::Mic,
            handle: None,
            shared,
        }
    }

    pub fn start(route: Route, profile: String, mix: Mix, mode: Mode) -> Result<Self> {
        ensure!(
            ((mode.captures_mic()
                && voice::supported(route.pid)
                && (mode != Mode::Sidetone
                    || (voice::local_sidetone(route.pid) && mix.dry_sidetone()))
                && route.front.is_none()
                && route.source.is_some()
                && route.rear.is_some()
                && route.source != route.rear
                && mix.mic.is_some())
                || (supported(route.pid)
                    && route.front.is_some()
                    && mix.headphones.is_none()
                    && mix.mic.is_none()
                    && matches!(mode, Mode::Live | Mode::Test | Mode::Align))
                || ((spatial::supported(route.pid)
                    || mode == Mode::Live
                        && (blade::supported(route.pid)
                            || (!supported(route.pid)
                                && crate::catalog::game_audio::Output.available(route.pid))))
                    && route.front.is_none()
                    && mix.headphones.is_some()
                    && match mode {
                        Mode::Live => route.source.is_some(),
                        Mode::Audition { height, channel } =>
                            (!height || spatial::height(route.pid))
                                && channel.is_none_or(|n| n < if height { 11 } else { 7 }),
                        _ => false,
                    }))
                && mix.valid_for(route.pid)
                && (mode == Mode::Live || mix.speaker_curve == [0; 10])
                && route.blade == mix.blade
                && blade::supported(route.pid) == mix.blade.is_some()
                && !mix.mute,
            "Check the speaker volumes and the selected outputs."
        );
        ensure!(
            mode != Mode::Live || route.source.is_some() || mix.delay >= 0,
            "A negative offset needs an independent source for the front speakers."
        );
        Self::spawn(route, profile, mix, mode, move |bus| {
            let devices = route.resolve(&backend::endpoints(super::Flow::Playback)?, mode)?;
            if bus.stopped() {
                return Ok(());
            }
            play(devices, bus, mode)
        })
    }
    fn spawn(
        route: Route,
        profile: String,
        mix: Mix,
        mode: Mode,
        run: impl FnOnce(Shared) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        let mut shared = Shared::new(mix);
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(port) = route.blade {
            shared.blade = Some(blade::Guard {
                key: route.rear.context(PREVIEW_FAILED)?,
                port,
            });
        }
        // The V2 monitoring jack might be connected to speakers. Apply
        // the sidetone guard only for listening, never to the app input.
        if mode == Mode::Sidetone
            || (mode == Mode::Mic && route.rear.is_some() && voice::seiren_v2(route.pid))
        {
            shared.sidetone = Some(Arc::new(Sidetone {
                loud: AtomicBool::new(false),
            }));
            #[cfg(any(windows, target_os = "macos"))]
            {
                shared.watched_mic = Some(route);
            }
        }
        // An ordinary Mic Preview can also overlap a newly enabled
        // hardware monitor. Keep its original processing and time limit.
        #[cfg(windows)]
        if mode == Mode::Mic
            && route.rear.is_some()
            && super::monitor::controls(route.pid).is_some()
        {
            shared.watched_mic = Some(route);
        }
        let bus = shared.clone();
        let handle = thread::Builder::new()
            .name("audio-processing".into())
            .spawn(crate::catalog::units::scoped(move || {
                // CPAL accepts an existing MTA, but otherwise initializes an
                // STA for the thread's lifetime. Keep the MTA through output
                // creation, the periodic endpoint checks and route cleanup.
                #[cfg(windows)]
                let _runtime = crate::catalog::winrt::Runtime::enter()?;
                run(bus)
            }))?;
        Ok(Self {
            route,
            mode,
            profile,
            shared,
            handle: Some(handle),
        })
    }
    pub fn peak(&self) -> u8 {
        self.shared.peak.swap(0, Ordering::Relaxed)
    }
    pub fn active_mix(&self) -> Option<Mix> {
        self.shared.mix.try_lock().ok().map(|mix| *mix)
    }
    pub fn channel(&self) -> Option<u8> {
        self.shared.playing.load(Ordering::Relaxed).checked_sub(1)
    }
    pub fn opened(&self) -> bool {
        self.shared.opened.load(Ordering::Acquire) && !self.shared.stopped()
    }
    pub fn update(&self, mix: Mix) {
        if self.route.blade != mix.blade || (self.mode == Mode::Sidetone && !mix.dry_sidetone()) {
            // Changing profile output or silencing a sidetone session
            // requires a new explicit selection before audio can resume.
            self.stop();
            return;
        }
        if mix.valid_for(self.route.pid)
            && (self.mode == Mode::Live || mix.speaker_curve == [0; 10])
            && (self.mode != Mode::Live || self.route.source.is_some() || mix.delay >= 0)
            && self.mode.captures_mic() == mix.mic.is_some()
            && (self.route.front.is_none() == (mix.headphones.is_some() || mix.mic.is_some()))
            && let Ok(mut current) = self.shared.mix.lock()
        {
            *current = mix
        }
    }
    pub fn stop(&self) {
        self.shared.stop();
        if let Some(h) = &self.handle {
            h.thread().unpark();
        }
    }
    pub fn poll(&mut self) -> Option<Result<()>> {
        if self.handle.as_ref()?.is_finished() {
            let result = self
                .handle
                .take()?
                .join()
                .unwrap_or_else(|_| Err(system::RestoreError::WORKER.into()));
            if self
                .shared
                .sidetone
                .as_ref()
                .is_some_and(|s| s.loud.load(Ordering::Acquire))
            {
                return Some(Err(anyhow::anyhow!(
                    "Local sidetone stopped because the microphone stayed loud. Lower your levels and check for feedback."
                )));
            }
            return Some(result);
        }
        None
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

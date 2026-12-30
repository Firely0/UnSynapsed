//! Explicit Seiren mic check. Samples never enter preferences, files or
//! diagnostics. Capture and playback cannot run together. Dropping the
//! editor stops the worker and erases the buffer even during playback.
use super::{Key, Mix, Render, Shared, backend, outputs, voice};
use crate::catalog::{
    levels::{Flow, rates},
    units::{self, Unit},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[cfg(any(windows, target_os = "macos"))]
use super::native::check_mic as platform;
#[cfg(target_os = "linux")]
use super::pulse::check_mic as platform;

const SECONDS: usize = 5;
const LIFETIME: Duration = Duration::from_secs(120);
const TIMEOUT: Duration = Duration::from_secs(8);
const STOPPED: &str = "Mic test stopped. Check the selected devices and close other audio apps.";
pub fn supported(pid: u16) -> bool {
    matches!(pid, 0x56a | 0x56f | 0x58e | 0x5a6)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Silent,
    Quiet,
    Usable,
    Hot,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub level: Level,
    pub rms: i16,
    pub peak: i16,
}
impl Report {
    fn analyze(frames: &[[f32; 2]]) -> Self {
        // Use the louder channel in each frame. Never sum a stereo pair
        // that could cancel, or raise a quiet recording during playback.
        let mut peak = 0_f32;
        let mut energy = 0_f64;
        for [l, r] in frames {
            let amplitude = l.abs().max(r.abs());
            peak = peak.max(amplitude);
            energy += f64::from(amplitude).powi(2);
        }
        let rms = (energy / frames.len().max(1) as f64).sqrt() as f32;
        let level = if peak >= 0.98 {
            Level::Hot
        } else if peak < 0.0005 {
            Level::Silent
        } else if rms < 0.015 && peak < 0.15 {
            Level::Quiet
        } else {
            Level::Usable
        };
        let db = |v: f32| (20. * v.max(0.000001).log10()).round() as i16;
        Self {
            level,
            rms: db(rms),
            peak: db(peak),
        }
    }
}

type Samples = Arc<Mutex<Zeroizing<Vec<[f32; 2]>>>>;
#[derive(Clone)]
pub(super) struct Signal {
    pub(super) bus: Shared,
    pub(super) rate: u32,
    samples: Samples,
    position: Arc<AtomicUsize>,
}
impl Signal {
    fn new(rate: u32, samples: Samples) -> Self {
        Self {
            bus: Shared::new(Mix::default()),
            rate,
            samples,
            position: Default::default(),
        }
    }
    fn length(&self) -> usize {
        self.rate as usize * SECONDS
    }
    fn active(&self) -> bool {
        self.bus.opened.load(Ordering::Acquire) && !self.bus.stopped()
    }
    pub(super) fn capture(&self, n: usize, channels: usize, read: impl Fn(usize) -> f32) {
        if !self.active() {
            return;
        }
        if !(1..=2).contains(&channels) || !n.is_multiple_of(channels) {
            self.bus.fail();
            return;
        }
        let Ok(mut frames) = self.samples.try_lock() else {
            self.bus.fail();
            return;
        };
        if !self.active() {
            return;
        }
        let count = (n / channels).min(self.length().saturating_sub(frames.len()));
        for i in 0..count {
            let left = read(i * channels);
            let right = if channels == 2 { read(i * 2 + 1) } else { left };
            if !left.is_finite() || !right.is_finite() {
                self.bus.fail();
                return;
            }
            frames.push([left.clamp(-1., 1.), right.clamp(-1., 1.)]);
        }
        self.position.store(frames.len(), Ordering::Release);
    }

    pub(super) fn wait(&self, playing: bool, mut check: impl FnMut() -> Result<()>) -> Result<()> {
        let started = Instant::now();
        let mut last = started;
        while !self.bus.stopped() && self.position.load(Ordering::Acquire) < self.length() {
            ensure!(started.elapsed() < TIMEOUT, STOPPED);
            if last.elapsed() >= Duration::from_millis(400) {
                check()?;
                last = Instant::now();
            }
            thread::park_timeout(Duration::from_millis(15));
        }
        if playing && !self.bus.stopped() {
            // Keep the stream alive while the last submitted block drains.
            thread::park_timeout(Duration::from_millis(180));
        }
        ensure!(!self.bus.stopped(), STOPPED);
        check()
    }
    pub(super) fn player(&self, rate: u32) -> Player {
        Player {
            signal: self.clone(),
            offset: 0.,
            step: f64::from(self.rate) / f64::from(rate),
        }
    }
}

pub(super) struct Player {
    signal: Signal,
    offset: f64,
    step: f64,
}
impl Render for Player {
    fn render(&mut self, samples: usize, n: usize, mut set: impl FnMut(usize, f32)) {
        let s = &self.signal;
        if !(2..=8).contains(&n) || !samples.is_multiple_of(n) {
            s.bus.fail();
            for i in 0..samples {
                set(i, 0.);
            }
            return;
        }
        let Ok(clip) = s.samples.try_lock() else {
            s.bus.fail();
            for i in 0..samples {
                set(i, 0.)
            }
            return;
        };
        let mut frame = [0.; 2];
        for i in 0..samples {
            let ch = i % n;
            if ch == 0 {
                frame = [0.; 2];
                let a = self.offset as usize;
                if s.active() && a < clip.len() {
                    let t = self.offset.fract() as f32;
                    let b = (a + 1).min(clip.len() - 1);
                    // Short fades at both edges. No normalization or output
                    // gain changes, including after a silent recording.
                    let gain =
                        0.15 * ((a.min(clip.len() - 1 - a) as f32) * 100. / s.rate as f32).min(1.);
                    frame = std::array::from_fn(|j| {
                        (clip[a][j] + (clip[b][j] - clip[a][j]) * t) * gain
                    });
                    self.offset += self.step;
                }
            }
            set(i, frame.get(ch).copied().unwrap_or(0.));
        }
        s.position
            .store((self.offset as usize).min(clip.len()), Ordering::Release);
    }
}

fn endpoint(key: Key, devices: outputs::Endpoints) -> Result<String> {
    let mut names = devices
        .1
        .into_iter()
        .filter_map(|(id, _, _)| (!id.is_empty() && outputs::key(&id) == key).then_some(id));
    let name = names.next().context("Selected output disconnected")?;
    ensure!(names.next().is_none(), "Audio devices changed.");
    Ok(name)
}

struct Job {
    worker: JoinHandle<Result<()>>,
    signal: Signal,
}
impl Job {
    fn run(signal: Signal, f: impl FnOnce(&Signal) -> Result<()> + Send + 'static) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT, STOPPED);
        let child = signal.clone();
        let worker = thread::Builder::new().name("mic-check".into()).spawn(
            crate::catalog::units::scoped(move || {
                #[cfg(windows)]
                let _runtime = crate::catalog::winrt::Runtime::enter()?;
                ensure!(!child.bus.stopped(), STOPPED);
                f(&child).context(STOPPED)
            }),
        )?;
        Ok(Self { worker, signal })
    }
    fn stop(&self) {
        self.signal.bus.stop();
        self.worker.thread().unpark();
    }
}

// A system endpoint ID can survive a USB replug. Even the unsplit primary
// editor must pin the physical capture path. Each backend checks the USB
// parent against Scope::Device. Keep that scope off the separate output.
fn inspect_input(
    unit: Unit,
    read: impl FnOnce(u16) -> Result<rates::Format>,
) -> Result<rates::Format> {
    let accepted =
        || !unit.bluetooth && supported(unit.pid) && units::accepts(unit.pid, || Some(unit));
    ensure!(accepted(), "The microphone changed.");
    let format = units::Scope::Device(unit).run(|| read(unit.pid))?;
    ensure!(accepted(), "The microphone changed.");
    Ok(format)
}

fn microphone(unit: Unit) -> Result<rates::Format> {
    inspect_input(unit, |pid| backend::sampling(pid, None))
}

fn still_current(unit: Unit, original: &rates::Format) -> Result<()> {
    let now = microphone(unit)?;
    // Linux may resample the selected stream. The Windows and Core Audio
    // hardware format, including channel layout, must remain unchanged.
    ensure!(
        now.id == original.id
            && (cfg!(target_os = "linux")
                || now.hz == original.hz && now.signature == original.signature),
        "The microphone changed."
    );
    Ok(())
}

pub struct Session {
    unit: Unit,
    format: rates::Format,
    rate: u32,
    samples: Samples,
    job: Option<Job>,
    report: Option<Report>,
    expires: Instant,
}
impl Session {
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(unit: Unit, format: rates::Format) -> Self {
        Self {
            unit,
            rate: format.hz,
            format,
            samples: Default::default(),
            job: None,
            report: Some(Report::analyze(&[])),
            expires: Instant::now() + LIFETIME,
        }
    }
    pub fn record(unit: Unit, format: &rates::Format, rate: u32) -> Result<Self> {
        ensure!(
            !unit.bluetooth && !format.id.is_empty(),
            "The microphone changed."
        );
        ensure!(
            supported(unit.pid)
                && rates::rates(unit.pid).contains(&rate)
                && (cfg!(target_os = "linux") || rate == format.hz),
            "Choose a supported rate."
        );
        let original = format.clone();
        let samples = Arc::new(Mutex::new(Zeroizing::new(Vec::with_capacity(
            rate as usize * SECONDS,
        ))));
        let job = Job::run(Signal::new(rate, samples.clone()), move |signal| {
            let live = microphone(unit)?;
            ensure!(
                live == original,
                "Microphone format changed. Refresh before applying."
            );
            let input = voice::input(&live.id)?;
            ensure!(!signal.bus.stopped(), STOPPED);
            platform::record(signal, input, || still_current(unit, &live))
        })?;
        Ok(Self {
            unit,
            format: format.clone(),
            rate,
            samples,
            job: Some(job),
            report: None,
            expires: Instant::now() + LIFETIME,
        })
    }
    pub fn play(&mut self, key: Key) -> Result<()> {
        ensure!(
            self.report.is_some() && self.job.is_none() && !self.expired(),
            STOPPED
        );
        let unit = self.unit;
        let capture = self.format.clone();
        self.job = Some(Job::run(
            Signal::new(self.rate, self.samples.clone()),
            move |signal| {
                let resolve = || endpoint(key, backend::endpoints(Flow::Playback)?);
                still_current(unit, &capture)?;
                let output = resolve()?;
                ensure!(!signal.bus.stopped(), STOPPED);
                platform::play(signal, &output, || {
                    still_current(unit, &capture)?;
                    ensure!(resolve()? == output, "Audio devices changed.");
                    Ok(())
                })
            },
        )?);
        Ok(())
    }
    pub fn matches(&self, unit: Unit, format: &rates::Format) -> bool {
        self.unit == unit && self.format == *format
    }
    pub fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    pub fn report(&self) -> Option<Report> {
        self.report
    }
    pub fn progress(&self) -> Option<f32> {
        let signal = &self.job.as_ref()?.signal;
        Some(signal.position.load(Ordering::Acquire) as f32 / signal.length() as f32)
    }
    pub fn poll(&mut self) -> Result<()> {
        if self.expired() {
            bail!(STOPPED);
        }
        if self.job.as_ref().is_some_and(|j| j.worker.is_finished()) {
            let job = self.job.take().unwrap();
            job.worker.join().map_err(|_| anyhow::anyhow!(STOPPED))??;
            if self.report.is_none() {
                let frames = self.samples.lock().map_err(|_| anyhow::anyhow!(STOPPED))?;
                ensure!(frames.len() == job.signal.length(), STOPPED);
                self.report = Some(Report::analyze(&frames));
            }
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.stop();
        }
        // An output callback may still own the buffer until its stream
        // closes. Clear it here, including on cancellation or route loss.
        self.samples
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .zeroize();
    }
}

#[cfg(test)]
mod tests;

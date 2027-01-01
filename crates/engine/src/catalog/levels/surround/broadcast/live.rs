//! Recheck the selected endpoint IDs immediately before opening them.
//! Ordinary live edits only affect mix levels and effects. A reviewed
//! endpoint change must release the old streams before reopening any.
use super::super::{
    Mix, Render, Shared, Source,
    dsp::{self, Frame, Input, Tap},
};
use super::*;
mod rebind;
use anyhow::Context;
use std::sync::atomic::AtomicBool;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
};

// Resolve every endpoint twice, once for review and once on the worker
// immediately before capture. Never substitute the current default device.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Patch {
    feeds: [Option<Feed>; N],
    outputs: [Option<Key>; BUSES],
}
pub(super) trait Routing {
    fn patch(&self) -> Patch;
    fn levels(&self) -> Levels;
    fn verify(&self, pid: u16, devices: &Devices) -> Result<()>;
}
impl Routing for Preset {
    fn patch(&self) -> Patch {
        let [a, b] = self.outputs;
        Patch {
            feeds: self
                .channels
                .map(|c| if c.visible { c.source } else { None }),
            outputs: [a, b, None, None],
        }
    }
    fn levels(&self) -> Levels {
        let mut levels = Levels::default();
        for (bus, &master) in self.master.iter().enumerate() {
            let index = if self.monitor { 0 } else { bus };
            levels.gains[bus] = self.channels.map(|c| {
                if c.visible {
                    c.mix[index].gain() * master.gain()
                } else {
                    0.
                }
            });
        }
        levels
    }
    fn verify(&self, pid: u16, devices: &Devices) -> Result<()> {
        self.check(pid, devices)
    }
}
impl Routing for console::Console {
    fn patch(&self) -> Patch {
        let mut feeds = [None; N];
        feeds[..console::WIDTH].copy_from_slice(&self.sources);
        Patch {
            feeds,
            outputs: self.destinations,
        }
    }
    fn levels(&self) -> Levels {
        let mut levels = Levels {
            processing: Some(self.effects),
            ..Default::default()
        };
        for (bus, &master) in self.outputs.iter().enumerate() {
            for (i, &input) in self.inputs.iter().enumerate() {
                if console::allowed(bus, i) && self.routing[bus][i] && !self.muted[bus][i] {
                    let monitor = if bus == 0 && i == console::fx::MIC {
                        self.monitor.gain()
                    } else {
                        1.
                    };
                    levels.gains[bus][i] = input.gain() * master.gain() * monitor;
                }
            }
        }
        levels
    }
    fn verify(&self, pid: u16, devices: &Devices) -> Result<()> {
        ensure!(pid == console::PID, "Select the Audio Mixer.");
        self.check(devices)
    }
}
const BUSES: usize = console::BUSES.len();
pub(in super::super) struct Wiring {
    pub inputs: Vec<(usize, Source)>,
    pub outputs: [Option<String>; BUSES],
}
impl Wiring {
    fn open(pid: u16, preset: &impl Routing) -> Result<Self> {
        let patch = preset.patch();
        let capture = if patch
            .feeds
            .iter()
            .any(|feed| matches!(feed, Some(Feed::Input(_))))
        {
            backend::endpoints(Flow::Capture)?
        } else {
            outputs::Endpoints::default()
        };
        let render = backend::endpoints(Flow::Playback)?;
        preset.verify(pid, &Devices::from_raw(&capture, &render)?)?;
        let find = |raw: &outputs::Endpoints, k: Key| {
            raw.1
                .iter()
                .find(|(id, _, _)| outputs::key(id) == k)
                .map(|o| o.0.clone())
                .context("Selected audio device disconnected.")
        };
        let mut inputs = Vec::new();
        for (i, src) in patch.feeds.into_iter().enumerate() {
            let input = match src {
                Some(Feed::Output(k)) => Source::Monitor(find(&render, k)?),
                Some(Feed::Input(k)) => Source::SelectedInput(find(&capture, k)?),
                None => continue,
            };
            inputs.push((i, input));
        }
        let mut outputs: [Option<String>; BUSES] = Default::default();
        for (k, slot) in patch.outputs.into_iter().zip(&mut outputs) {
            *slot = k.map(|k| find(&render, k)).transpose()?;
        }
        Ok(Self { inputs, outputs })
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct Levels {
    gains: [[f32; N]; BUSES],
    processing: Option<console::fx::Effects>,
}
#[derive(Clone)]
pub(in super::super) struct Live {
    pub bus: Shared,
    levels: Arc<Mutex<Levels>>,
    muted: Arc<[[AtomicBool; N]; BUSES]>,
    peaks: Arc<[AtomicU8; N + BUSES]>,
    bleep: Arc<AtomicBool>,
}
impl Live {
    pub(super) fn new(p: &impl Routing) -> Self {
        let levels = p.levels();
        Self {
            bus: Shared::new(Mix::default()),
            levels: Arc::new(Mutex::new(levels)),
            muted: Arc::new(
                levels
                    .gains
                    .map(|bus| bus.map(|gain| AtomicBool::new(gain == 0.))),
            ),
            peaks: Default::default(),
            bleep: Default::default(),
        }
    }
    pub(super) fn set_levels(&self, p: &impl Routing) {
        if let Ok(mut levels) = self.levels.lock() {
            *levels = p.levels();
            for (bus, gains) in self.muted.iter().zip(levels.gains) {
                for (mute, gain) in bus.iter().zip(gains) {
                    mute.store(gain == 0., Ordering::Release);
                }
            }
        }
    }
    fn meter(&self, i: usize, value: f32) {
        self.peaks[i].fetch_max(
            (value * 100.).round().clamp(0., 100.) as u8,
            Ordering::Relaxed,
        );
    }
}

pub struct Session {
    pub pid: u16,
    routes: Patch,
    live: Live,
    handle: Option<JoinHandle<Result<()>>>,
}
impl Session {
    #[cfg(feature = "test-support")]
    pub fn simulated_stream_mic() -> Self {
        let mut preset = Preset::default();
        preset.channels[MIC].source = Some(Feed::Input([1; 32]));
        preset.outputs[0] = Some([2; 32]);
        let live = Live::new(&preset);
        live.bus.opened.store(true, Ordering::Release);
        Self {
            pid: 0x0d06,
            routes: preset.patch(),
            live,
            handle: None,
        }
    }

    pub fn start(pid: u16, p: &Preset) -> Result<Self> {
        p.validate_routes()?;
        ensure!(supported(pid), "Select a device with Stream Mixer.");
        Self::launch(pid, p.clone())
    }
    pub fn start_console(p: &console::Console) -> Result<Self> {
        p.validate_routes()?;
        Self::launch(console::PID, *p)
    }
    fn launch(pid: u16, routes: impl Routing + Send + 'static) -> Result<Self> {
        let patch = routes.patch();
        let live = Live::new(&routes);
        let shared = live.clone();
        let handle = thread::Builder::new().name("stream-mixer".into()).spawn(
            crate::catalog::units::scoped(move || Self::play(pid, &routes, shared)),
        )?;
        Ok(Self {
            pid,
            routes: patch,
            live,
            handle: Some(handle),
        })
    }
    fn play(pid: u16, routes: &impl Routing, shared: Live) -> Result<()> {
        if shared.bus.stopped() {
            return Ok(());
        }
        let devices = Wiring::open(pid, routes)?;
        if shared.bus.stopped() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        return super::super::pulse::broadcast(devices, shared);
        #[cfg(any(windows, target_os = "macos"))]
        return super::super::native::broadcast(devices, shared);
    }
    pub fn started(&self) -> bool {
        self.live.bus.opened.load(Ordering::Acquire) && !self.live.bus.stopped()
    }
    /// Report the current desktop mic signal path, including live fader
    /// changes and the playback-only monitor level. Never infer it from a
    /// saved profile, which may still be waiting for approval.
    pub fn mic_destinations(&self) -> [Option<Key>; BUSES] {
        use console::fx::MIC;
        if self.pid == console::PID && matches!(self.routes.feeds[MIC], Some(Feed::Input(_))) {
            self.destinations(MIC)
        } else {
            [None; BUSES]
        }
    }

    pub fn feed(&self, index: usize) -> Option<Feed> {
        self.routes
            .feeds
            .get(index)
            .copied()
            .flatten()
            .filter(|_| self.started())
    }

    pub fn destinations(&self, index: usize) -> [Option<Key>; BUSES] {
        if self.feed(index).is_some()
            && !(self.pid == console::PID
                && index == console::fx::MIC
                && self.live.bleep.load(Ordering::Acquire))
            && let Ok(levels) = self.live.levels.lock()
        {
            std::array::from_fn(|i| self.routes.outputs[i].filter(|_| levels.gains[i][index] > 0.))
        } else {
            [None; BUSES]
        }
    }

    pub fn client_check(&self, index: usize) -> Option<super::super::clients::Query> {
        let Feed::Output(key) = self.feed(index)? else {
            return None;
        };
        super::super::clients::Query::playback(&self.live.bus, key)
    }
    pub fn peaks(&self) -> [u8; N + BUSES] {
        std::array::from_fn(|i| self.live.peaks[i].swap(0, Ordering::Relaxed))
    }
    pub fn adjust(&self, p: &Preset) -> Result<()> {
        ensure!(
            self.pid != console::PID && p.valid() && p.patch() == self.routes,
            "Stop the mixer before changing audio devices."
        );
        self.live.set_levels(p);
        Ok(())
    }
    pub fn adjust_console(&self, p: &console::Console) -> Result<()> {
        ensure!(
            p.valid(self.pid) && p.patch() == self.routes,
            "Stop audio before changing devices."
        );
        self.live.set_levels(p);
        Ok(())
    }
    pub fn bleep(&self, enabled: bool) {
        self.live.bleep.store(enabled, Ordering::Release);
    }
    pub fn stop(&self) {
        self.live.bus.stop();
    }
    pub fn poll(&mut self) -> Option<Result<()>> {
        if !self.handle.as_ref()?.is_finished() {
            return None;
        }
        Some(
            self.handle
                .take()?
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Mixer thread stopped."))),
        )
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

struct CaptureGate {
    live: Live,
    bus: usize,
    input: usize,
    console: bool,
}
impl dsp::CaptureGate for CaptureGate {
    fn muted(&self) -> bool {
        self.live.muted[self.bus][self.input].load(Ordering::Acquire)
            || (self.console
                && self.input == console::fx::MIC
                && self.live.bleep.load(Ordering::Acquire))
    }

    fn muted_peak(&self, peak: f32) {
        // Raw input meters still indicate activity on a muted strip. The
        // console's Mic and Line meters use the processor output instead.
        if !self.console || !matches!(self.input, console::fx::MIC | console::fx::LINE) {
            self.live.meter(self.input, peak);
        }
    }
}

/// One consumer per destination. Each tap compensates for the difference
/// between its source clock and this destination's sample clock. Both
/// mixes keep consuming muted channels to maintain their timing.
pub(in super::super) struct Mixdown {
    bus: usize,
    live: Live,
    inputs: Vec<(usize, Input)>,
    rate: u32,
    current: [f32; N],
    wanted: [f32; N],
    dsp: Option<Box<dsp::console::Processor>>,
}
impl Mixdown {
    pub fn new(bus: usize, live: Live, taps: Vec<(usize, Tap)>, rate: u32) -> Self {
        let dsp = live
            .levels
            .lock()
            .ok()
            .and_then(|levels| levels.processing)
            .map(|fx| {
                let mut p = Box::new(dsp::console::Processor::new(rate));
                p.configure(fx);
                p
            });
        // Render mutes immediately. Also silence this destination at capture
        // so releasing mute or Bleep cannot replay buffered microphone audio.
        for (input, tap) in &taps {
            tap.set_gate(CaptureGate {
                live: live.clone(),
                bus,
                input: *input,
                console: dsp.is_some(),
            });
        }
        Self {
            bus,
            dsp,
            live,
            inputs: taps.into_iter().map(|(i, t)| (i, Input::new(t))).collect(),
            rate,
            current: [0.; N],
            wanted: [0.; N],
        }
    }
}
impl Render for Mixdown {
    fn render(&mut self, samples: usize, n: usize, mut set: impl FnMut(usize, f32)) {
        const BLOCK: usize = 256;
        if n < 2 || !self.live.bus.opened.load(Ordering::Acquire) || self.live.bus.stopped() {
            for i in 0..samples {
                set(i, 0.);
            }
            return;
        }
        if let Ok(data) = self.live.levels.try_lock() {
            self.wanted = data.gains[self.bus];
            if let (Some(processor), Some(fx)) = (&mut self.dsp, data.processing) {
                processor.configure(fx);
            }
        } else {
            // A status read may hold the lock after a mute was published.
            // Silence queued audio now. Only a full snapshot can raise gain.
            for (gain, muted) in self.wanted.iter_mut().zip(&self.live.muted[self.bus]) {
                if muted.load(Ordering::Acquire) {
                    *gain = 0.;
                }
            }
        }
        let bleep = self.live.bleep.load(Ordering::Acquire);
        let mut frames = [Frame::default(); BLOCK];
        let mut peak = 0f32;
        let step = 200. / self.rate as f32;
        for start in (0..samples / n).step_by(BLOCK) {
            let size = BLOCK.min(samples / n - start);
            let mut mix = [[0f32; 2]; BLOCK];
            for (i, input) in &mut self.inputs {
                let i = *i;
                input.read(&mut frames[..size], self.rate);
                let mut signal = 0f32;
                let g = &mut self.current[i];
                for (dst, src) in mix[..size].iter_mut().zip(&frames) {
                    // Mute immediately. Ramp back up over at most 5 ms.
                    if self.wanted[i] == 0. {
                        *g = 0.;
                    } else {
                        *g += (self.wanted[i] - *g).clamp(-step, step);
                    }
                    let samples = if let Some(processor) = &mut self.dsp {
                        processor.process(i, src.front, self.wanted[i] == 0., bleep)
                    } else {
                        src.front
                    };
                    for (a, x) in dst.iter_mut().zip(samples) {
                        *a += x * *g;
                        signal = signal.max(x.abs());
                    }
                }
                self.live.meter(i, signal);
            }
            for (j, frame) in mix[..size].iter().enumerate() {
                for c in 0..n {
                    let x = dsp::clean(frame.get(c).copied().unwrap_or(0.));
                    peak = peak.max(x.abs());
                    set((start + j) * n + c, x);
                }
            }
        }
        for i in samples / n * n..samples {
            set(i, 0.);
        }
        self.live.meter(N + self.bus, peak);
    }
}

#[cfg(test)]
#[test]
fn published_mute_stops_queued_audio_even_during_a_status_read() {
    let mut preset = Preset::default();
    let live = Live::new(&preset);
    let mut buses: [Mixdown; 2] = std::array::from_fn(|bus| {
        let tap = Tap::new(48_000);
        let mixer = Mixdown::new(bus, live.clone(), vec![(MIC, tap.clone())], 48_000);
        tap.feed(4_800, 1, |_| 0.6);
        mixer
    });
    live.bus.opened.store(true, Ordering::Release);
    let mut render = || {
        std::array::from_fn::<_, 2, _>(|bus| {
            let mut peak = 0f32;
            buses[bus].render(960, 2, |_, v| peak = peak.max(v.abs()));
            peak
        })
    };
    assert!(render().iter().all(|peak| *peak > 0.1));
    preset.channels[MIC].mix[0].enabled = false;
    live.set_levels(&preset);
    // Session::destinations can hold this lock during a render callback.
    let _read = live.levels.lock().unwrap();
    let [stream, monitor] = render();
    assert_eq!(stream, 0.);
    assert!(monitor > 0.1);
}

#[cfg(test)]
#[test]
fn an_initially_muted_strip_still_shows_input_activity() {
    let mut preset = Preset::default();
    preset.channels[MIC].source = Some(Feed::Input([1; 32]));
    preset.outputs[0] = Some([2; 32]);
    preset.master[0].enabled = false;
    let session = Session {
        pid: 0x0d06,
        routes: preset.patch(),
        live: Live::new(&preset),
        handle: None,
    };
    let tap = Tap::new(48_000);
    let mut bus = Mixdown::new(0, session.live.clone(), vec![(MIC, tap.clone())], 48_000);
    session.live.bus.opened.store(true, Ordering::Release);
    tap.feed(2_400, 1, |_| 0.6);
    bus.render(960, 2, |_, v| assert_eq!(v, 0.));
    let peaks = session.peaks();
    assert_eq!(peaks[MIC], 60);
    assert_eq!(peaks[N], 0);
    preset.master[0].enabled = true;
    session.adjust(&preset).unwrap();
    bus.render(4_800, 2, |_, v| assert_eq!(v, 0.));
}

#[cfg(test)]
#[test]
fn bleep_replaces_the_microphone_before_buffering() {
    use console::fx::MIC;
    let mut c = console::Console::default();
    c.sources[MIC] = Some(Feed::Input([1; 32]));
    c.destinations[0] = Some([2; 32]);
    c.routing[0][MIC] = true;
    let session = Session {
        pid: console::PID,
        routes: c.patch(),
        live: Live::new(&c),
        handle: None,
    };
    let tap = Tap::new(48_000);
    let mut bus = Mixdown::new(0, session.live.clone(), vec![(MIC, tap.clone())], 48_000);
    session.live.bus.opened.store(true, Ordering::Release);
    session.bleep(true);
    for _ in 0..20 {
        tap.feed(480, 1, |_| 0.6);
        let mut peak = 0f32;
        bus.render(960, 2, |_, v| peak = peak.max(v.abs()));
        assert!((0.04..0.05).contains(&peak));
    }
    session.bleep(false);
    for _ in 0..12 {
        tap.feed(480, 1, |_| 0.);
        bus.render(960, 2, |_, v| assert_eq!(v, 0.));
    }
}

#[cfg(test)]
#[test]
fn mic_destinations_follow_actual_routes_and_live_levels_only() {
    use console::fx::MIC;
    let mut c = console::Console::default();
    c.sources[MIC] = Some(Feed::Input([5; 32]));
    c.destinations = std::array::from_fn(|i| Some([i as u8 + 1; 32]));
    for bus in &mut c.routing {
        bus[MIC] = true;
    }
    let mut s = Session {
        pid: console::PID,
        routes: c.patch(),
        live: Live::new(&c),
        handle: None,
    };
    let none = [None; BUSES];
    assert_eq!(s.mic_destinations(), none);
    s.live.bus.opened.store(true, Ordering::Release);
    assert_eq!(s.mic_destinations(), c.destinations);
    c.monitor.enabled = false;
    c.muted[1][MIC] = true;
    c.outputs[2].value = 0;
    s.adjust_console(&c).unwrap();
    assert_eq!(s.mic_destinations(), [None, None, None, Some([4; 32])]);
    s.bleep(true);
    assert_eq!(s.mic_destinations(), none);
    s.bleep(false);
    c.inputs[MIC].enabled = false;
    s.adjust_console(&c).unwrap();
    assert_eq!(s.mic_destinations(), none);
    c.inputs[MIC].enabled = true;
    s.adjust_console(&c).unwrap();
    let feed = s.routes.feeds[MIC].take();
    assert_eq!(s.mic_destinations(), none);
    s.routes.feeds[MIC] = feed;
    assert_eq!(s.mic_destinations()[3], c.destinations[3]);
    s.stop();
    assert_eq!(s.mic_destinations(), none);
}

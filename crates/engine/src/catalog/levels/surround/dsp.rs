//! Shared stereo routing and speaker alignment. The audio callbacks only
//! transfer bounded blocks. No files, endpoint queries or UI locks here.
use super::*;
use crossbeam_queue::ArrayQueue;
use std::{
    collections::VecDeque,
    f32::consts::{FRAC_1_SQRT_2, TAU},
    sync::OnceLock,
};
mod ambience;
pub(super) mod console;
mod headphones;
#[cfg(test)]
mod quality;
mod resample;
#[cfg(test)]
mod startup;
pub(super) mod visualizer;
mod voice;
type Pair = [f32; 2];
#[derive(Default, Clone, Copy)]
pub(super) struct Frame {
    pub(super) front: Pair,
    rear: Pair,
    // Canonical order is system::CHANNELS. Missing lanes stay silent.
    surround: [f32; 12],
}
pub(super) fn clean(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}
impl Frame {
    fn from(n: usize, read: impl Fn(usize) -> f32) -> Self {
        let s = |i| clean(read(i));
        let pair = |i| [s(i), s(i + 1)];
        let front = if n == 1 { [s(0); 2] } else { pair(0) };
        let rear = match n {
            4 => pair(2),
            6 => pair(4),
            8 | 12 => [(s(4) + s(6)) * 0.5, (s(5) + s(7)) * 0.5],
            _ => {
                let side = (front[0] - front[1]) * 0.5;
                [side, -side]
            }
        };
        let [l, r] = front;
        let mut surround = [0.; 12];
        surround[..2].copy_from_slice(&[l, r]);
        match n {
            4 => surround[4..6].copy_from_slice(&rear),
            6 | 8 | 12 => {
                for (channel, sample) in surround.iter_mut().enumerate().take(n).skip(2) {
                    *sample = s(channel);
                }
            }
            _ => {}
        }
        Self {
            front,
            rear,
            surround,
        }
    }
    fn channels(self, rear: bool, duplicate: bool) -> Pair {
        if rear && !duplicate {
            self.rear
        } else {
            self.front
        }
    }
}

/// Read once per input block. Implementations must be nonblocking.
pub(super) trait CaptureGate: Send + Sync {
    fn muted(&self) -> bool;
    fn muted_peak(&self, peak: f32);
}

#[derive(Clone)]
pub(super) struct Tap {
    // One callback produces samples while another consumes them. Sharing
    // a try_lock here used to drop whole audio blocks when the callbacks
    // overlapped, even with plenty of samples already queued.
    data: Arc<ArrayQueue<Frame>>,
    rate: u32,
    visualizer: visualizer::Fork,
    gate: Arc<OnceLock<Box<dyn CaptureGate>>>,
}
impl Tap {
    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    pub fn new(rate: u32) -> Self {
        Self {
            rate,
            data: Arc::new(ArrayQueue::new((rate as usize / 4).max(2))),
            visualizer: Default::default(),
            gate: Arc::default(),
        }
    }
    // Capture and output already have separate handles by the time the
    // mixer knows the destination. Install its gate once, before startup.
    pub(super) fn set_gate(&self, gate: impl CaptureGate + 'static) {
        assert!(self.gate.set(Box::new(gate)).is_ok());
    }
    pub(super) fn latest(&self, buffer: &mut [Pair]) -> bool {
        self.latest_count(buffer) > 0
    }

    /// A short snapshot occupies the suffix. Return its valid length so
    /// the visualizer can distinguish padding from captured silence.
    pub(super) fn latest_count(&self, buffer: &mut [Pair]) -> usize {
        // Read at most one snapshot, even if more samples keep arriving.
        let available = self.data.len();
        let count = buffer.len().min(available);
        for _ in count..available {
            self.data.pop();
        }
        let start = buffer.len() - count;
        for out in &mut buffer[start..] {
            let Some(sample) = self.data.pop() else {
                return 0;
            };
            *out = sample.front;
        }
        count
    }
    pub fn feed(&self, n: usize, channels: usize, read: impl Fn(usize) -> f32) {
        if channels == 0 {
            return;
        }
        let observer = self.visualizer.writer();
        // Keep the capture clock running through mute. Silence occupies
        // the same space in the queue and the interpolation window.
        let muted = self.gate.get().filter(|gate| gate.muted());
        let mut peak = 0f32;
        for offset in (0..n / channels).map(|j| j * channels) {
            let frame = Frame::from(channels, |c| read(offset + c));
            if muted.is_some() {
                peak = peak.max(frame.front[0].abs()).max(frame.front[1].abs());
                self.data.force_push(Frame::default());
            } else {
                self.data.force_push(frame);
            }
            if let Some(send) = &observer {
                send(frame.front);
            }
        }
        if let Some(gate) = muted {
            gate.muted_peak(peak);
        }
    }
}
pub(super) struct Input {
    tap: Tap,
    pos: f64,
    window: Option<(Frame, Frame)>,
    clock: f64,
    previous: usize,
    burst: f64,
    reserve: f64,
    waited: usize,
    padding: usize,
    converter: Option<resample::Converter>,
    sidetone: bool,
}
impl Input {
    const MAX_BUFFER: f64 = 0.080;
    const MAX_BURST: f64 = 0.132;
    const MAX_BACKLOG: f64 = 0.240;

    pub(super) fn new(tap: Tap) -> Self {
        Self {
            tap,
            pos: 0.,
            window: None,
            clock: 1.,
            previous: 0,
            burst: 0.,
            reserve: 0.,
            waited: 0,
            padding: 0,
            converter: None,
            sidetone: false,
        }
    }
    fn headphones(tap: Tap, rate: u32) -> Self {
        let mut input = Self::new(tap);
        input.converter = Some(resample::Converter::new(input.tap.rate, rate));
        // Audio already waiting when playback opens is not a timed refill.
        input.previous = input.tap.data.len();
        input
    }
    fn begin_render(&mut self, frames: usize, rate: u32) {
        if self.sidetone {
            // Aim for 8 ms, keeping at most a short callback in reserve.
            self.reserve = (frames as f64 / f64::from(rate)).clamp(0.008, 0.024);
        } else if self.converter.is_some() {
            // One output request can drain many 256-frame chunks. Allow
            // 5 ms of jitter, or a third of a large capture burst. Leave
            // room for one more burst before the stale-audio threshold.
            let period = frames as f64 / f64::from(rate);
            self.reserve =
                (period + 0.005).clamp(self.burst / 3., Self::MAX_BACKLOG - Self::MAX_BURST);
        }
    }
    pub(super) fn read(&mut self, out: &mut [Frame], rate: u32) {
        out.fill(Frame::default());
        let queue = &self.tap.data;
        let source = self.tap.rate;
        if rate == 0 || source == 0 || out.is_empty() {
            return;
        }
        let mut target = f64::from(source)
            * if self.sidetone {
                self.reserve.max(0.008)
            } else {
                0.04
            };
        let mut queued = queue.len();
        // Two large callbacks can coincide. Only discard stale audio above
        // that combined backlog, still below the 250 ms queue capacity.
        let stale = if self.sidetone {
            0.032 + self.reserve
        } else {
            (Self::MAX_BUFFER + self.burst + self.reserve).clamp(1. / 6., Self::MAX_BACKLOG)
        };
        if queued > (f64::from(source) * stale) as usize {
            for _ in target as usize..queued {
                queue.pop();
            }
            self.window = None;
            self.previous = 0;
            self.burst = 0.;
            self.waited = 0;
            queued = queue.len();
            self.pos = 0.;
        }
        if self.window.is_none() && queued == 0 {
            self.waited = 0;
            return;
        }
        if self.converter.is_some() {
            // Centre the clock on half the recent burst plus a playback
            // reserve. Keep the normal 40 ms floor and age out outliers.
            let seconds = out.len() as f64 / f64::from(rate);
            let refill = queued.saturating_sub(self.previous) as f64 / f64::from(source);
            self.previous = queued;
            self.burst = (self.burst * (1. - seconds / 15.))
                .max(refill + seconds)
                .min(Self::MAX_BURST);
            let buffer = (0.5 * self.burst + self.reserve.max(0.014)).min(Self::MAX_BUFFER);
            target = target.max(f64::from(source) * buffer);
        }
        let mut out = out;
        let (mut a, mut b) = match self.window.take() {
            Some(pair) => pair,
            None => {
                // A single large packet can fill the target yet run dry
                // before the next one arrives. Leave a callback in reserve.
                // Bound both waits so even isolated short sounds can drain.
                let wait = if (queued as f64) < target {
                    target / f64::from(source)
                } else if (queued as f64) < f64::from(source) * (self.burst + self.reserve) {
                    self.reserve
                } else {
                    0.
                };
                if wait > 0. {
                    let limit = (wait * f64::from(rate)).ceil() as usize;
                    let skip = limit.saturating_sub(self.waited).min(out.len());
                    self.waited += skip;
                    out = &mut out[skip..];
                    if out.is_empty() {
                        return;
                    }
                }
                self.waited = 0;
                let Some(a) = queue.pop() else {
                    return;
                };
                let next = queue.pop();
                self.padding = usize::from(next.is_none());
                let b = next.unwrap_or_default();
                // Leave a few frames for interpolation when the first
                // large capture and render blocks coincide.
                self.clock = if self.burst >= 0.04 { 0.998 } else { 1. };
                if let Some(filter) = &mut self.converter {
                    filter.reset(a, b);
                }
                (a, b)
            }
        };
        // Two USB endpoints have independent clocks. Correct steady drift
        // gently and restart with silence on a real underrun.
        let drift = (queued as f64 - target) / target;
        self.clock += 0.012 * ((1. + drift * 0.008).clamp(0.995, 1.005) - self.clock);
        let inc = f64::from(source) / f64::from(rate) * self.clock;
        for stereo in out {
            while self.pos >= 1. {
                let next = if let Some(next) = queue.pop() {
                    self.padding = 0;
                    next
                } else {
                    // Drain the last interpolation pair or finite filter
                    // history before discarding the window on underrun.
                    let tail = self.converter.as_ref().map_or(1, |f| f.tail_frames());
                    if self.padding >= tail {
                        self.pos = 0.;
                        self.previous = 0;
                        self.burst = 0.;
                        return;
                    }
                    self.padding += 1;
                    Frame::default()
                };
                self.pos -= 1.;
                (a, b) = (b, next);
                if let Some(filter) = &mut self.converter {
                    filter.push(next);
                }
            }
            *stereo = if let Some(filter) = &self.converter {
                filter.sample(self.pos)
            } else {
                let lerp = |x: f32, y: f32| x + (y - x) * self.pos as f32;
                Frame {
                    front: std::array::from_fn(|i| lerp(a.front[i], b.front[i])),
                    rear: std::array::from_fn(|i| lerp(a.rear[i], b.rear[i])),
                    surround: std::array::from_fn(|i| lerp(a.surround[i], b.surround[i])),
                }
            };
            self.pos += inc;
        }
        self.window = Some((a, b));
    }
}

// RBJ Audio EQ Cookbook low/high shelves, and a one-octave mid bell.
#[derive(Default, Clone, Copy)]
struct Band {
    b: [f32; 3],
    a: Pair,
    z: [Pair; 2],
}
impl Band {
    fn new(index: usize, db: i8, rate: u32) -> Self {
        let a = 10_f32.powf(f32::from(db) / 40.);
        let (s, c) = (TAU * [250., 1200., 5000.][index] / rate as f32).sin_cos();
        let alpha = s * FRAC_1_SQRT_2;
        let r = 2. * a.sqrt() * alpha;
        let p = a + 1.;
        let q = a - 1.;
        let [b0, b1, b2, a0, a1, a2] = match index {
            0 => [
                a * (p - q * c + r),
                2. * a * (q - p * c),
                a * (p - q * c - r),
                p + q * c + r,
                -2. * (q + p * c),
                p + q * c - r,
            ],
            1 => [
                1. + alpha * a,
                -2. * c,
                1. - alpha * a,
                1. + alpha / a,
                -2. * c,
                1. - alpha / a,
            ],
            _ => [
                a * (p + q * c + r),
                -2. * a * (q + p * c),
                a * (p + q * c - r),
                p - q * c + r,
                2. * (q - p * c),
                p - q * c - r,
            ],
        };
        Self {
            b: [b0 / a0, b1 / a0, b2 / a0],
            a: [a1 / a0, a2 / a0],
            z: [[0.; 2]; 2],
        }
    }
    fn apply(&mut self, p: Pair) -> Pair {
        std::array::from_fn(|i| {
            let v = self.b[0] * p[i] + self.z[i][0];
            self.z[i][0] = self.b[1] * p[i] - self.a[0] * v + self.z[i][1];
            self.z[i][1] = self.b[2] * p[i] - self.a[1] * v;
            v
        })
    }
}

pub(super) struct Sink {
    ambience: Option<ambience::Field>,
    shared: Shared,
    mode: Mode,
    rate: u32,
    rear: bool,
    input: Option<Input>,
    headphones: Option<Box<headphones::Renderer>>,
    speaker_eq: Option<Box<headphones::Equalizer>>,
    mic: Option<Box<voice::Monitor>>,
    feedback: Option<voice::Feedback>,
    frames: u64,
    delay: VecDeque<Pair>,
    mix: Mix,
    bands: [Band; 3],
    gain: f32,
}
impl Sink {
    pub fn new(shared: Shared, mode: Mode, rate: u32, rear: bool, tap: Option<Tap>) -> Self {
        // Snapshot once before starting playback. A busy control thread
        // on the first callback must not substitute default volume or EQ.
        let mix = shared
            .mix
            .lock()
            .ok()
            .map(|m| *m)
            .filter(|mix| {
                mix.valid()
                    && (mode != Mode::Sidetone
                        || (shared.sidetone.is_some()
                            && rear
                            && tap.is_some()
                            && mix.dry_sidetone()))
            })
            .unwrap_or_else(|| {
                shared.fail();
                Mix {
                    mute: true,
                    master: 0,
                    ..Default::default()
                }
            });
        let mic = mix.mic.map(|p| Box::new(voice::Monitor::new(rate, p)));
        let guarded = shared.sidetone.is_some() && mode.captures_mic();
        let headphones = mix.headphones.map(|p| {
            let mut renderer = Box::new(headphones::Renderer::new(rate, p));
            renderer.preserve_stereo = mix.blade.is_some();
            renderer
        });
        Self {
            ambience: shared.meters.as_ref().map(|_| ambience::Field::new(rate)),
            mode,
            rate,
            rear,
            shared,
            frames: 0,
            delay: VecDeque::with_capacity(rate as usize / 10 + 2),
            mix,
            bands: std::array::from_fn(|i| Band::new(i, mix.eq[usize::from(rear)][i], rate)),
            gain: 0.,
            input: tap.map(|tap| {
                if headphones.is_some() {
                    Input::headphones(tap, rate)
                } else {
                    let mut input = Input::new(tap);
                    input.sidetone = guarded;
                    input
                }
            }),
            speaker_eq: (mode == Mode::Live && headphones.is_none() && mic.is_none()).then(|| {
                Box::new(headphones::Equalizer::new(
                    rate,
                    spatial::Plan {
                        eq: mix.speaker_curve,
                        ..Default::default()
                    },
                ))
            }),
            headphones,
            mic,
            feedback: guarded.then(|| voice::Feedback::new(rate)),
        }
    }
    fn update(&mut self) {
        let model = match self.shared.mix.try_lock() {
            Ok(model) => *model,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(_)) => {
                self.shared.fail();
                return;
            }
        };
        if model == self.mix {
            return;
        }
        if !model.valid()
            || (self.mode == Mode::Sidetone && !model.dry_sidetone())
            || model.blade != self.mix.blade
            || model.mic.is_some() != self.mic.is_some()
            || model.headphones.is_some() != self.headphones.is_some()
        {
            self.shared.fail();
            return;
        }
        let side = usize::from(self.rear);
        for (i, b) in self.bands.iter_mut().enumerate() {
            if self.mix.eq[side][i] != model.eq[side][i] {
                *b = Band::new(i, model.eq[side][i], self.rate);
            }
        }
        if self.mix.delay != model.delay || model.mute != self.mix.mute {
            self.delay.clear();
            self.gain = 0.;
        }
        if model.speaker_curve != self.mix.speaker_curve
            && let Some(eq) = &mut self.speaker_eq
        {
            eq.set(
                self.rate,
                spatial::Plan {
                    eq: model.speaker_curve,
                    ..Default::default()
                },
            );
        }
        if model.headphones != self.mix.headphones
            && let (Some(p), Some(h)) = (model.headphones, &mut self.headphones)
        {
            h.update(p);
        }
        if model.mic != self.mix.mic
            && let (Some(p), Some(monitor)) = (model.mic, &mut self.mic)
        {
            monitor.update(p);
        }
        self.mix = model;
    }
    fn demo(&self, frame: u64) -> Pair {
        let time = frame as f32 / self.rate as f32;
        let (period, span) = if self.mode == Mode::Align {
            (1., 0.055)
        } else {
            (4., 0.5)
        };
        let t = time % period;
        let n = t.floor() as usize;
        let pos = t.fract();
        if pos >= span || self.mode == Mode::Test && (n >= 2) != self.rear {
            return [0.; 2];
        }
        let freq = if self.mode == Mode::Align {
            850.
        } else {
            [440., 554., 659., 880.][n]
        };
        let level =
            (TAU * freq * pos).sin() * 0.045 * (pos * 100.).min(1.) * ((span - pos) * 45.).min(1.);
        std::array::from_fn(|c| {
            if self.mode == Mode::Align || c == n % 2 {
                level
            } else {
                0.
            }
        })
    }
}
impl Render for Sink {
    fn render(&mut self, samples: usize, n: usize, mut set: impl FnMut(usize, f32)) {
        self.update();
        let enabled = self.shared.opened.load(Ordering::Acquire) && !self.shared.stopped();
        if !enabled || n < 2 {
            for i in 0..samples {
                set(i, 0.)
            }
            return;
        }
        if self.mode == Mode::Test
            && samples >= n
            && let Some(meters) = &self.shared.meters
        {
            // Count only earlier, complete callbacks. Closing the output
            // during this callback could still replace its samples with
            // silence. The silent startup callback never advances frames.
            let ms = self.frames * 1000 / u64::from(self.rate);
            meters.preview_ms.store(ms as u32, Ordering::Release);
        }
        let delay = (if self.rear {
            self.mix.delay
        } else {
            -self.mix.delay
        })
        .max(0) as usize
            * self.rate as usize
            / 1000;
        let gain = if self.mix.mute {
            0.
        } else {
            f32::from(self.mix.master)
                * f32::from(if self.rear {
                    self.mix.rear
                } else {
                    self.mix.front
                })
                / 10000.
        };
        let mut peak = 0_f32;
        let mut peaks = [0f32; 12];
        let expand = self.mix.headphones.is_some_and(|p| p.enabled)
            && self
                .shared
                .meters
                .as_ref()
                .is_some_and(|m| m.expand.load(Ordering::Relaxed));
        if let Some(input) = &mut self.input {
            input.begin_render(samples / n, self.rate);
        }
        let mut buf = [Frame::default(); 256];
        for start in (0..samples / n).step_by(buf.len()) {
            let len = buf.len().min(samples / n - start);
            if let Some(input) = self.input.as_mut() {
                input.read(&mut buf[..len], self.rate);
            }
            if let Some(field) = &mut self.ambience {
                if self.mode == Mode::Test {
                    let info = self.shared.meters.as_deref();
                    ambience::identify(
                        &mut buf[..len],
                        self.rate,
                        self.frames,
                        info.and_then(|m| m.solo),
                        info.is_some_and(|m| m.test_heights),
                    );
                }
                field.process(&mut buf[..len], expand, &mut peaks);
            }
            if let Some(h) = &self.headphones {
                self.shared.playing.store(
                    h.channel(self.frames, self.mode).map_or(0, |c| 1 + c as u8),
                    Ordering::Relaxed,
                );
            }
            for (j, sample) in buf[..len].iter().enumerate() {
                let mut p = if let Some(mic) = &mut self.mic {
                    let v = mic.process(sample.front);
                    let level = v[0].abs().max(v[1].abs());
                    peak = peak.max(level);
                    if let Some(guard) = &mut self.feedback {
                        if guard.tripped(level) {
                            if let Some(watch) = &self.shared.sidetone {
                                watch.loud.store(true, Ordering::Release);
                            }
                            self.shared.stop();
                        }
                        if self.shared.stopped() {
                            [0.; 2]
                        } else {
                            v.map(|x| x * 0.15)
                        }
                    } else {
                        v
                    }
                } else if let Some(h) = &mut self.headphones {
                    h.stereo(*sample, self.frames, self.mode)
                } else if self.input.is_some() {
                    let pair = sample.channels(self.rear, self.mix.duplicate);
                    match &mut self.speaker_eq {
                        Some(eq) => eq.apply(pair, 200. / self.rate as f32),
                        None => pair,
                    }
                } else {
                    self.demo(self.frames)
                };
                self.frames += 1;
                for b in &mut self.bands {
                    p = b.apply(p)
                }
                self.gain += (gain - self.gain) * 0.008;
                let mut v = p.map(|v| v * self.gain);
                if let Some(h) = &mut self.headphones
                    && self.mode == Mode::Live
                {
                    v = h.output(v);
                }
                let v = if self.mix.mute { [0.; 2] } else { v.map(clean) };
                self.delay.push_back(v);
                let ready = if self.delay.len() > delay {
                    self.delay.pop_front().unwrap_or_default()
                } else {
                    [0.; 2]
                };
                for c in 0..n {
                    set((start + j) * n + c, ready.get(c).copied().unwrap_or(0.));
                }
            }
        }
        if let Some(meters) = &self.shared.meters {
            meters.publish(peaks);
        }
        if self.mic.is_some() {
            self.shared
                .peak
                .fetch_max((100. * peak).round() as u8, Ordering::Relaxed);
        }
        for i in samples / n * n..samples {
            set(i, 0.)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_title_curve_reaches_both_speaker_pairs_and_switches_back_to_flat() {
        let base = Mix {
            rear: 100,
            ..Default::default()
        };
        let boosted = base
            .speaker_title_pair([[0, 0, 0, 0, 0, 10, 0, 0, 0, 0], [0; 10]])
            .unwrap()[0];
        let bus = Shared::new(base);
        bus.opened.store(true, Ordering::Release);
        for rear in [false, true] {
            let tap = Tap::new(48_000);
            let mut sink = Sink::new(bus.clone(), Mode::Live, 48_000, rear, Some(tap.clone()));
            let mut level = |mix: Mix| {
                *bus.mix.lock().unwrap() = mix;
                tap.feed(4096 * 6, 6, |i| {
                    let lane = i % 6;
                    if lane == if rear { 4 } else { 0 } {
                        (TAU * (i / 6) as f32 / 48.).sin() * 0.03
                    } else {
                        0.
                    }
                });
                let mut peak = 0f32;
                sink.render(4096 * 2, 2, |i, v| {
                    if i > 4096 {
                        peak = peak.max(v.abs())
                    }
                });
                peak
            };
            let flat = level(base);
            assert!(flat > 0.025);
            let curve = level(boosted);
            assert!(curve > flat * 1.7, "rear={rear} {flat} {curve}");
            assert!((level(base) - flat).abs() < 0.002);
        }
    }

    #[test]
    fn headphone_callbacks_keep_playing_across_packet_sizes_and_layouts() {
        for (capture, playback) in [(480, 480), (480, 4096), (4096, 480)] {
            let tap = Tap::new(48_000);
            let bus = Shared::new(Mix {
                rear: 100,
                headphones: Some(spatial::Plan {
                    enabled: false,
                    ..Default::default()
                }),
                ..Default::default()
            });
            let mut sink = Sink::new(bus.clone(), Mode::Live, 48_000, true, Some(tap.clone()));
            bus.opened.store(true, Ordering::Release);
            let mut sent = 0;
            let mut out = vec![[0.; 2]; 24_576];
            for (block, frames) in out.chunks_mut(playback).enumerate() {
                // The capture clock runs 200 ppm slow. Keep the left channel
                // constant while switching the right surround pair on and off.
                let due = block * playback * 9_998 / 10_000;
                while sent + capture <= due {
                    let width = [2, 6, 8, 2][sent / 4096 % 4];
                    tap.feed(capture * width, width, |i| {
                        let channel = i % width;
                        0.25 * f32::from(channel == 0 || width > 2 && channel == width - 1)
                    });
                    sent += capture;
                }
                sink.render(frames.len() * 2, 2, |i, v| frames[i / 2][i % 2] = v);
            }
            let first = out.iter().position(|f| f[0] > 0.1).unwrap();
            if capture == playback {
                assert!(first < 2_500);
            }
            assert!(
                out[first + 64..].iter().all(|f| f[0] > 0.14),
                "gap with {capture} capture and {playback} playback frames"
            );
            for (i, active) in [false, true, true, false].into_iter().enumerate() {
                assert_eq!(out[first + i * 4096 + 2048][1] > 0.05, active);
            }
        }
    }

    #[test]
    fn coincident_large_callbacks_cover_a_late_capture_packet() {
        let tap = Tap::new(48_000);
        let mut input = Input::headphones(tap.clone(), 48_000);
        let mut out = vec![Frame::default(); 3 * 4096];
        // The second packet arrives just before rendering, the third just
        // after. The queue can briefly exceed the usual 1/6 second limit.
        for (frames, count) in out.chunks_mut(4096).zip([4096, 4096, 0]) {
            tap.feed(count, 1, |_| 0.25);
            input.begin_render(frames.len(), 48_000);
            for chunk in frames.chunks_mut(256) {
                input.read(chunk, 48_000);
            }
        }
        let first = out.iter().position(|f| f.front[0] > 0.1).unwrap();
        assert!(first < 4096 + 512);
        assert!(
            out[first + 64..]
                .iter()
                .all(|f| (f.front[0] - 0.25).abs() < 1e-5)
        );
        // A genuinely full queue still discards the old filter history.
        tap.feed(12_000, 1, |_| 0.);
        input.read(&mut out[..256], 48_000);
        assert!(out[..256].iter().all(|f| f.front == [0.; 2]));
    }

    #[test]
    fn overlap_does_not_silence_buffered_audio() {
        let tap = Tap::new(48_000);
        tap.feed(3_000, 1, |_| 0.25);
        // Simulate a render callback interrupting capture in the middle of
        // feeding a block. No sleeps or assumptions about thread scheduling.
        tap.feed(256, 1, |i| {
            if i == 128 {
                let mut read = Input::new(tap.clone());
                let mut buffer = [Frame::default(); 256];
                read.read(&mut buffer, 48_000);
                assert!(buffer.iter().all(|f| f.front == [0.25; 2]));
            }
            0.125
        });
    }

    #[test]
    fn audio_windows_handle_drift_overflow_and_restart_after_an_underrun() {
        for rate in [44_100, 48_000, 96_000] {
            let tap = Tap::new(48_000);
            let mut read = Input::new(tap.clone());
            let mut buffer = [Frame::default(); 256];
            tap.feed(2_000, 1, |_| 0.25);
            for i in 0..120 {
                let n = (i + 1) * 256 * 48_000 / rate - i * 256 * 48_000 / rate;
                tap.feed(n, 1, |_| 0.25);
                read.read(&mut buffer, rate as u32);
                assert!(buffer.iter().all(|x| x.front == [0.25; 2]));
            }
            tap.feed(24_000, 1, |_| 0.375);
            assert_eq!(tap.data.len(), 12_000);
            read.read(&mut buffer, rate as u32);
            assert!(buffer.iter().all(|x| x.front == [0.375; 2]));
            for _ in 0..24 {
                read.read(&mut buffer, rate as u32);
            }
            assert!(buffer.iter().all(|x| x.front == [0.; 2]));
            tap.feed(2_000, 1, |_| -0.5);
            read.read(&mut buffer, rate as u32);
            assert!(buffer.iter().all(|x| x.front == [-0.5; 2]));
        }
    }

    #[test]
    fn spectrum_reads_a_bounded_snapshot_of_the_most_recent_frames() {
        let tap = Tap::new(48_000);
        let mut buffer = [[0.; 2]; 3];
        tap.feed(10, 1, |i| i as f32 / 16.);
        assert!(tap.latest(&mut buffer));
        assert_eq!(buffer, [[7. / 16.; 2], [0.5; 2], [9. / 16.; 2]]);
        assert!(!tap.latest(&mut buffer));
    }

    #[test]
    fn capture_layout_clamps_and_keeps_back_channels_separate() {
        let values = [1., -1., 0.3, f32::NAN, 0.2, 0.4, 0.6, 0.8];
        assert_eq!(Frame::from(6, |i| values[i]).rear, [0.2, 0.4]);
        assert_eq!(Frame::from(2, |i| values[i]).rear, [1., -1.]);
        assert_eq!(Frame::from(4, |i| values[i]).rear, [0.3, 0.]);
        assert_eq!(Frame::from(8, |i| values[i]).rear, [0.4, 0.6]);
    }
    #[test]
    fn shelf_reinforces_its_own_frequency_band_and_audio_cannot_overflow() {
        let mut eq = Band::new(0, 6, 48000);
        let mut v = [0.; 2];
        for _ in 0..4800 {
            v = eq.apply([0.25, 0.]);
        }
        assert!((v[0] - 0.499).abs() < 0.002);
        assert_eq!(v[1], 0.);
        for rate in [32000, 44100, 48000, 96000, 192000] {
            for i in 0..3 {
                for gain in [-6, 0, 6] {
                    let mut f = Band::new(i, gain, rate);
                    for j in 0..3000 {
                        let y = f.apply([if j == 0 { 0.8 } else { 0. }, 0.]);
                        assert!(y[0].is_finite() && y[0].abs() < 2.5)
                    }
                }
            }
        }
    }
}

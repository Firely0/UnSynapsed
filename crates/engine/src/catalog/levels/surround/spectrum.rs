//! Output-only playback spectrum. A fixed lighting subscription and the
//! default-output display and seat can share one monitor. No audio leaves it.
mod output;
mod visual;
use super::*;
use dsp::{Tap, visualizer};
pub use output::Meter;
pub use visual::Reading;

const N: usize = 512;
const PERIOD: Duration = Duration::from_millis(40);
const FRESH: Duration = Duration::from_millis(160);
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Levels([u8; 32]);
impl Levels {
    pub fn bars(self, height: u8) -> [u8; 32] {
        self.0
            .map(|db| ((u16::from(db) * u16::from(height) + 30) / 60) as u8)
    }
}
#[derive(Default)]
struct State {
    levels: Option<(Instant, Levels)>,
    viewers: usize,
    flush: bool,
    reading: Option<Reading>,
    failure: Option<String>,
}
pub(super) struct Worker {
    bus: Shared,
    state: Arc<Mutex<State>>,
    key: Key,
    fft: Transform,
    allowed: Option<Box<dyn Fn() -> bool + Send>>,
}
impl Worker {
    fn live(&self) -> bool {
        if self.allowed.as_ref().is_some_and(|check| !check()) {
            self.bus.stop();
        }
        !self.bus.stopped()
    }
    fn listen(&mut self) -> Result<()> {
        if !self.live() {
            return Ok(());
        }
        let devices = output::devices()?;
        if self.allowed.is_some() {
            self.key = outputs::describe(&devices)?.active;
        }
        let id = output::resolve(devices, self.key, self.allowed.is_some())?;
        if !self.live() {
            return Ok(());
        }
        let mut existing = visualizer::attach(self.key, &self.bus)?;
        if existing.is_none() {
            let bus = self.bus.clone();
            #[cfg(any(windows, target_os = "macos"))]
            native::spectrum(id, &bus, self)?;
            #[cfg(target_os = "linux")]
            pulse::spectrum(id, &bus, self)?;
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            bail!("Audio meters are unavailable on this platform.");
            // A mix can start after a visualizer. Release our dedicated
            // monitor before borrowing that mix, and never silently reopen
            // a monitor when the shared route subsequently disappears.
            if !self.bus.stopped() {
                existing = visualizer::attach(self.key, &self.bus)?;
            }
        }
        if let Some(subscription) = existing {
            self.track(&subscription.tap, Some(&subscription), || Ok(()))?;
        }
        ensure!(
            self.bus.stopped() && !self.bus.failed.load(Ordering::Acquire),
            visualizer::STOPPED
        );
        Ok(())
    }
    pub(super) fn follow(&mut self, tap: &Tap, check: impl FnMut() -> Result<()>) -> Result<()> {
        self.track(tap, None, check)
    }

    fn track(
        &mut self,
        tap: &Tap,
        existing: Option<&visualizer::Subscription>,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        // Setup, and later device checks, can take longer than a beat.
        // Date a block from the last drain, never from the end of an OS call.
        tap.latest(&mut []);
        let mut last_check = Instant::now();
        let mut since = last_check;
        let mut spectrum = None;
        self.bus.opened.store(true, Ordering::Release);
        while self.live() {
            thread::park_timeout(PERIOD);
            if !self.live() {
                break;
            }
            if last_check.elapsed() >= Duration::from_secs(1) {
                output::resolve(output::devices()?, self.key, self.allowed.is_some())?;
                check()?;
                if !self.live() {
                    break;
                }
                if existing.is_none() && visualizer::available(self.key) {
                    break;
                }
                last_check = Instant::now();
            }
            ensure!(existing.is_none_or(|mix| mix.active()), visualizer::STOPPED);
            let now = Instant::now();
            let start = std::mem::replace(&mut since, now);
            if now.saturating_duration_since(start) >= FRESH {
                tap.latest(&mut []);
                if let Ok(mut state) = self.state.lock() {
                    state.levels = None;
                    state.reading = None;
                }
                continue;
            }
            // The capture queue may contain frames that predate a new
            // lighting grant. Let only the original subscribers see them.
            let selected = self
                .state
                .lock()
                .is_ok_and(|mut s| s.viewers != 0 && !std::mem::take(&mut s.flush));
            let (levels, reading) = if selected {
                let source = spectrum.get_or_insert_with(|| visual::Bands::new(tap.rate()));
                let (legacy, frame) = source.sample(tap, &self.fft);
                (legacy, Some(frame))
            } else {
                spectrum = None;
                (self.fft.sample(tap), None)
            };
            if self.live()
                && let Ok(mut state) = self.state.lock()
            {
                state.levels = Some((start, levels));
                if state.viewers != 0 && !state.flush {
                    state.reading = reading;
                }
            }
        }
        Ok(())
    }
}

// Two real channels in one complex transform. Combine their power after
// transforming so that a stereo feed with reversed polarity stays visible.
type Complex = [f32; 2];
struct Transform {
    window: Box<[f32]>,
    roots: Box<[Complex]>,
}
impl Transform {
    fn new() -> Self {
        Self::with_size(N)
    }
    fn with_size(n: usize) -> Self {
        debug_assert!(n.is_power_of_two());
        let rad = std::f32::consts::TAU / n as f32;
        Self {
            window: (0..n).map(|i| 0.5 - 0.5 * (rad * i as f32).cos()).collect(),
            roots: (0..n / 2)
                .map(|i| {
                    let (s, c) = (-rad * i as f32).sin_cos();
                    [c, s]
                })
                .collect(),
        }
    }
    fn sample(&self, tap: &Tap) -> Levels {
        let mut data = [[0.0; 2]; N];
        if !tap.latest(&mut data) {
            return Levels::default();
        }
        self.measure(data)
    }
    fn run(&self, data: &mut [Complex]) {
        let n = data.len();
        debug_assert_eq!(n, self.window.len());
        for (x, w) in data.iter_mut().zip(self.window.iter()) {
            x[0] *= w;
            x[1] *= w;
        }
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - n.ilog2());
            if i < j {
                data.swap(i, j);
            }
        }
        let mut half = 1;
        while half < n {
            let stride = n / (2 * half);
            for block in data.chunks_exact_mut(2 * half) {
                let (l, r) = block.split_at_mut(half);
                for (j, (a, b)) in l.iter_mut().zip(r).enumerate() {
                    let [c, s] = self.roots[j * stride];
                    let re = b[0] * c - b[1] * s;
                    let im = b[0] * s + b[1] * c;
                    *b = [a[0] - re, a[1] - im];
                    a[0] += re;
                    a[1] += im;
                }
            }
            half *= 2;
        }
    }

    // Normalize to a stereo full-scale sinusoid through a Hann window.
    fn band(data: &[Complex], range: std::ops::Range<usize>) -> u8 {
        let n = data.len();
        let power = |[x, y]: Complex| x * x + y * y;
        let energy = range
            .map(|i| power(data[i]) + power(data[n - i]))
            .fold(0., f32::max)
            * (4.0 / (n * n) as f32);
        (60.0 + (10.0 * energy.log10()).round().clamp(-60., 0.)) as u8
    }

    fn measure(&self, mut data: [Complex; N]) -> Levels {
        self.run(&mut data);
        // Keep OLED and seat metering on their original eight-bin groups.
        Levels(std::array::from_fn(|bar| {
            let begin = bar * 8;
            Self::band(&data, begin.max(1)..begin + 8)
        }))
    }
}
#[cfg(test)]
pub(crate) fn generated_levels(rate: u32, sample: impl Fn(usize) -> f32) -> Reading {
    let tap = Tap::new(rate);
    tap.feed(2 * rate as usize / 25, 2, |i| {
        let value = sample(i / 2);
        if i % 2 == 0 { value } else { -value }
    });
    visual::Bands::new(rate).sample(&tap, &Transform::new()).1
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_tone_is_stable_in_both_polarities() {
        let fft = Transform::new();
        let tone = |k: usize, db: f32, sign: f32| {
            fft.measure(std::array::from_fn(|i| {
                let x = (std::f32::consts::TAU * (k * i) as f32 / N as f32).sin()
                    * 10_f32.powf(db / 20.);
                [x, sign * x]
            }))
        };
        for i in 0..32 {
            let frame = tone(i * 8 + 4, 0., -1.);
            assert_eq!(frame, tone(i * 8 + 4, 0., 1.));
            assert_eq!(
                frame.bars(64),
                std::array::from_fn(|j| if i == j { 64 } else { 0 })
            );
            assert_eq!(tone(i * 8 + 4, -30., 1.).bars(44)[i], 22);
            assert_eq!(tone(i * 8 + 4, -65., 1.), Levels::default());
        }
    }
    #[test]
    fn stale_or_empty_input_does_not_leave_bars_on_screen() {
        let tap = Tap::new(48000);
        let fft = Transform::new();
        tap.feed(2000, 2, |i| (i as f32 * 0.31).sin());
        assert_ne!(fft.sample(&tap), Levels::default());
        assert_eq!(fft.sample(&tap), Levels::default());
        tap.feed(64, 1, |_| f32::NAN);
        assert_eq!(fft.sample(&tap), Levels::default());
    }
}

//! A short-lived, output-only spectrum for the OLED visualizer.
//! The display and its preview only see 32 relative levels, never audio.
use super::*;
use dsp::Tap;

const N: usize = 512;
const PERIOD: Duration = Duration::from_millis(40);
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
    failure: Option<String>,
}
struct Channel {
    bus: Shared,
    state: Arc<Mutex<State>>,
}
impl Drop for Channel {
    fn drop(&mut self) {
        self.bus.stop();
    }
}
#[derive(Clone)]
pub struct Meter(Arc<Channel>);
impl Meter {
    /// Explicit start only. Changes to the default output reopen a verified
    /// playback monitor. There is no fallback to a recording endpoint.
    pub fn start() -> Result<Self> {
        Self::open(None)
    }
    /// A focused haptic preview must not reopen on a different output or
    /// outlive its permission if the device worker is busy.
    pub(crate) fn bounded(allowed: impl Fn() -> bool + Send + 'static) -> Result<Self> {
        ensure!(!crate::TEST_SUPPORT && allowed(), "Audio meter stopped");
        Self::open(Some(Box::new(allowed)))
    }
    fn open(allowed: Option<Box<dyn Fn() -> bool + Send>>) -> Result<Self> {
        let ch = Arc::new(Channel {
            bus: Shared::new(Mix::default()),
            state: Arc::default(),
        });
        let mut worker = Worker {
            bus: ch.bus.clone(),
            state: ch.state.clone(),
            source: String::new(),
            fft: Transform::new(),
            allowed,
        };
        thread::Builder::new()
            .name("output-spectrum".to_owned())
            .spawn(move || {
                if let Err(e) = worker.listen()
                    && let Ok(mut state) = worker.state.lock()
                {
                    state.levels = None;
                    state.failure = Some(format!("{e:#}"));
                }
            })?;
        Ok(Self(ch))
    }
    pub fn levels(&self) -> Result<Option<Levels>> {
        Ok(self.sample()?.map(|(_, levels)| levels))
    }
    pub(crate) fn sample(&self) -> Result<Option<(Instant, Levels)>> {
        let state = self
            .0
            .state
            .lock()
            .map_err(|_| anyhow::anyhow!("Audio meter stopped"))?;
        if let Some(e) = &state.failure {
            bail!("{e}")
        }
        Ok(state.levels)
    }
}

pub(super) struct Worker {
    bus: Shared,
    state: Arc<Mutex<State>>,
    source: String,
    fft: Transform,
    allowed: Option<Box<dyn Fn() -> bool + Send>>,
}
impl Worker {
    fn live(&self) -> bool {
        !self.bus.stopped() && self.allowed.as_ref().is_none_or(|check| check())
    }
    fn default_output() -> Result<String> {
        let endpoints = backend::endpoints(super::super::Flow::Playback)?;
        outputs::describe(&endpoints)?;
        Ok(endpoints.0)
    }
    fn listen(&mut self) -> Result<()> {
        while self.live() {
            self.source = Self::default_output()?;
            if !self.live() {
                break;
            }
            self.bus.opened.store(false, Ordering::Release);
            let bus = self.bus.clone();
            let id = self.source.clone();
            #[cfg(any(windows, target_os = "macos"))]
            native::spectrum(id, &bus, self)?;
            #[cfg(target_os = "linux")]
            pulse::spectrum(id, &bus, self)?;
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            bail!("Audio meters are unavailable on this platform.");
            ensure!(
                !self.bus.failed.load(Ordering::Acquire),
                "The playback device stopped sending audio."
            );
            ensure!(
                self.allowed.is_none() || !self.live(),
                "The default audio device changed. Refresh the device list."
            );
        }
        Ok(())
    }
    pub(super) fn follow(
        &mut self,
        tap: &Tap,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let mut last_check = Instant::now();
        self.bus.opened.store(true, Ordering::Release);
        while self.live() {
            thread::park_timeout(PERIOD);
            if !self.live() {
                break;
            }
            if last_check.elapsed() >= Duration::from_secs(2) {
                if Self::default_output()? != self.source {
                    break;
                }
                check()?;
                last_check = Instant::now();
            }
            let levels = self.fft.sample(tap);
            if let Ok(mut state) = self.state.lock() {
                state.levels = Some((Instant::now(), levels));
            }
        }
        Ok(())
    }
}

// Two real channels in one complex transform. Combine their power after
// transforming so that a stereo feed with reversed polarity stays visible.
type Complex = [f32; 2];
struct Transform {
    window: [f32; N],
    roots: [Complex; N / 2],
}
impl Transform {
    fn new() -> Self {
        let rad = std::f32::consts::TAU / N as f32;
        Self {
            window: std::array::from_fn(|i| 0.5 - 0.5 * (rad * i as f32).cos()),
            roots: std::array::from_fn(|i| {
                let (s, c) = (-rad * i as f32).sin_cos();
                [c, s]
            }),
        }
    }
    fn sample(&self, tap: &Tap) -> Levels {
        let mut data = [[0.0; 2]; N];
        if !tap.latest(&mut data) {
            return Levels::default();
        }
        self.measure(data)
    }
    fn measure(&self, mut data: [Complex; N]) -> Levels {
        for (x, w) in data.iter_mut().zip(&self.window) {
            x[0] *= w;
            x[1] *= w;
        }
        for i in 0..N {
            let j = i.reverse_bits() >> (usize::BITS - N.ilog2());
            if i < j {
                data.swap(i, j);
            }
        }
        let mut half = 1;
        while half < N {
            let stride = N / (2 * half);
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
        let power = |[x, y]: Complex| x * x + y * y;
        // Peak energy in each group of eight positive-frequency bins,
        // normalized to a stereo full-scale sinusoid through a Hann window.
        Levels(std::array::from_fn(|bar| {
            let begin = bar * 8;
            let energy = (begin.max(1)..begin + 8)
                .map(|i| power(data[i]) + power(data[N - i]))
                .fold(0., f32::max)
                * (4.0 / (N * N) as f32);
            (60.0 + (10.0 * energy.log10()).round().clamp(-60., 0.)) as u8
        }))
    }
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

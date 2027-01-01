//! Volatile, opt-in screen color sampling. Only explicit live actions can
//! construct a request. No screen images are saved; a preview thumbnail is
//! held in memory only while an explicit preview is open.
mod monitors;
mod plan;
pub mod room;
mod view;
#[cfg(any(test, feature = "test-support"))]
use crate::studio::ambient::TILES;
use crate::studio::{
    Layer, Program, Rgb, Timeline,
    ambient::{Grid, Projection, Rate, native},
    quick::Area,
};
pub use crate::thumbnail::Thumbnail;
use anyhow::{Result, ensure};
pub use monitors::{Monitor, monitors};
pub use plan::{Options, configured_plan, plan};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
pub use view::ScreenPreview;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub(crate) use mac::active_session;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
use linux::color as sample;
#[cfg(target_os = "macos")]
use mac::color as sample;
#[cfg(windows)]
use windows::color as sample;

/// Reject a missing local desktop before taking lighting ownership. The
/// worker still checks the actual source and grant after an explicit Start.
pub fn available() -> bool {
    if crate::TEST_SUPPORT {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        if crate::foreground::LINUX_SESSION.wayland {
            crate::screencast::available()
        } else {
            std::env::var("DISPLAY").is_ok_and(|s| linux::local_display(&s).is_some())
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(windows, target_os = "macos"))
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
enum Capture {
    #[default]
    Idle,
    Sharing(crate::screencast::Subscription),
    Stopped(Option<&'static str>),
}

struct GridSample {
    grid: Arc<Grid>,
    #[cfg(target_os = "linux")]
    detail: Option<Arc<crate::studio::ambient::Detail>>,
    // Fixtures can model a late native read. Portal frames always use
    // their shared batch clock.
    started: Option<Instant>,
}

struct NativeSample {
    started: Instant,
    grid: Box<native::Grid>,
}

/// One lighting tick. Sampling the same area for a group of devices
/// costs one downsample, independent of the number of LEDs.
pub struct Batch {
    now: Instant,
    grids: BTreeMap<(u64, Area, Option<Monitor>), GridSample>,
    native: BTreeMap<(u64, Area, Option<Monitor>), NativeSample>,
    #[cfg(target_os = "linux")]
    wayland: crate::screencast::StartTicket,
}
impl Default for Batch {
    fn default() -> Self {
        Self {
            now: Instant::now(),
            grids: BTreeMap::new(),
            native: BTreeMap::new(),
            #[cfg(target_os = "linux")]
            wayland: Default::default(),
        }
    }
}
impl Batch {
    #[cfg(test)]
    pub(crate) fn prior_sample(token: u64, area: Area, grid: Grid) -> Self {
        // Make the next frame due without sleeping or touching a display.
        let mut batch = Self::synthetic(token, area, grid);
        batch.now -= Duration::from_secs(1);
        batch
    }
    #[cfg(feature = "test-support")]
    pub fn solid(token: u64, area: Area, rgb: Rgb) -> Self {
        Self::synthetic(token, area, Grid([rgb; TILES]))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn advance(&mut self, delay: Duration) {
        self.now += delay;
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn pending(
        &mut self,
        area: Area,
        rate: crate::studio::ambient::Rate,
    ) -> Result<(Ambient, Option<crate::screencast::Simulated>)> {
        let (user, worker) =
            crate::screencast::Simulated::start_in(&mut self.wayland, area, Some(rate))?;
        Ok((
            Ambient {
                capture: Capture::Sharing(user),
                ..Default::default()
            },
            worker,
        ))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn synthetic(token: u64, area: Area, grid: Grid) -> Self {
        Self {
            grids: [(
                (token, area, None),
                GridSample {
                    grid: Arc::new(grid),
                    #[cfg(target_os = "linux")]
                    detail: None,
                    started: None,
                },
            )]
            .into(),
            ..Default::default()
        }
    }
    fn native_time(&self) -> Instant {
        if crate::TEST_SUPPORT {
            self.now
        } else {
            Instant::now()
        }
    }
    fn grid(
        &mut self,
        token: u64,
        area: Area,
        monitor: Option<Monitor>,
        _projection: &Projection,
        player: &Ambient,
    ) -> Result<(Instant, native::Raster<'_>)> {
        player.verify_login()?;
        let key = (token, area, monitor);
        if crate::TEST_SUPPORT
            && let Some(sample) = self.grids.get(&key)
        {
            return Ok((
                sample.started.unwrap_or(self.now),
                sample.grid.as_ref().into(),
            ));
        }
        let sample: &NativeSample = match self.native.entry(key) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                ensure!(
                    !crate::TEST_SUPPORT,
                    "Could not read the selected screen region."
                );
                let mut grid = Box::new(native::Grid([[0; 3]; native::TILES]));
                let started = Instant::now();
                #[cfg(target_os = "linux")]
                let output = (grid.as_mut(), _projection.scanlines);
                #[cfg(not(target_os = "linux"))]
                let output = grid.as_mut();
                sample(area, Some(output), monitor)?;
                // A lock or logout can arrive during the native read. Do
                // not share that grid even with a second player this tick.
                player.verify_login()?;
                e.insert(NativeSample { started, grid })
            }
        };
        Ok((sample.started, sample.grid.as_ref().into()))
    }
}

fn paint<'a>(layer: &mut Layer, grid: impl Into<native::Raster<'a>>, elapsed: Option<Duration>) {
    if let Some(projection) = &mut layer.projection {
        let average = projection.apply_frame(grid, elapsed);
        paint_colors(layer, average);
    }
}

fn paint_colors(layer: &mut Layer, average: Rgb) {
    layer.ambient_average = Some(average);
}

/// A display selection is scoped to this explicit Start. The system default
/// supports callers with no display picker and always prompts on Wayland.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Display {
    #[default]
    Default,
    Native(Monitor),
    Wayland {
        remember: bool,
        stop_on_idle: bool,
    },
}

impl Display {
    fn native(self) -> Result<Option<Monitor>> {
        match self {
            Self::Default => Ok(None),
            Self::Native(monitor) => Ok(Some(monitor)),
            Self::Wayland { .. } => {
                anyhow::bail!("Check the display selection before starting Ambient.")
            }
        }
    }
}

/// Bind all the screen-driven ports to the one display chosen at Start.
/// This cannot add capture to a program or change its sampling regions.
pub fn select_display(program: &mut Program, display: Display) {
    if let Program::Layers(t) = program {
        for layer in t
            .layers
            .iter_mut()
            .filter(|l| l.quick.is_some_and(|q| q.screen.is_some()))
        {
            layer.display = display;
        }
    }
}

fn enabled(t: &Timeline) -> bool {
    t.layers
        .iter()
        .any(|l| l.enabled() && l.quick.is_some_and(|q| q.screen.is_some()))
}

/// Global brightness applies to the temporary colors. Ambient keeps the
/// exact hardware brightness of each zone, including ports set to zero.
pub(crate) fn adjust(t: &Timeline, colors: &mut [u8]) {
    if t.level < 100 && enabled(t) {
        for value in colors {
            *value = super::adaptive::scale(*value, t.level);
        }
    }
}

#[derive(Default)]
pub(crate) struct Ambient {
    sampled: Option<Instant>,
    last: Vec<Option<(Area, Rate, Instant)>>,
    interrupted: bool,
    #[cfg(target_os = "linux")]
    capture: Capture,
    #[cfg(target_os = "linux")]
    login: Option<Arc<crate::screencast::X11Session>>,
}

impl Ambient {
    fn verify_login(&self) -> Result<()> {
        super::require_management()?;
        #[cfg(target_os = "linux")]
        if let Some(session) = &self.login {
            ensure!(session.ready()?, "The desktop closed the session.");
        }
        Ok(())
    }

    /// Only a fully measured native screen program can wait for the next
    /// read. A newly enabled port, a portal or a mixed animation keeps its
    /// original worker cadence.
    pub(crate) fn native_deadline(&self, program: &Program) -> Option<Instant> {
        #[cfg(target_os = "linux")]
        if !matches!(self.capture, Capture::Idle) || self.verify_login().is_err() {
            return None;
        }
        let Program::Layers(t) = program else {
            return None;
        };
        if self.interrupted || t.level == 0 {
            return None;
        }
        let mut next = None::<Instant>;
        for (i, layer) in t.layers.iter().enumerate().filter(|(_, l)| l.enabled()) {
            let (area, rate, at) = (*self.last.get(i)?)?;
            if layer.kind != crate::studio::Kind::Static
                || layer.start != 0
                || layer.end != t.length
                || layer.screen() != Some((area, rate))
                || layer.ambient_average.is_none()
            {
                return None;
            }
            let due = at + rate.interval();
            next = Some(next.map_or(due, |previous| previous.min(due)));
        }
        next
    }

    /// A controller writes all its ports together. Wait for the first complete
    /// sample instead of sending placeholder colors during the consent dialog.
    pub(crate) fn refresh(
        &mut self,
        p: &mut Program,
        token: u64,
        batch: &mut Batch,
    ) -> Result<bool> {
        super::require_management()?;
        let Program::Layers(t) = p else {
            #[cfg(target_os = "linux")]
            self.interrupt();
            return Ok(true);
        };
        if !enabled(t) {
            self.last.clear();
            #[cfg(target_os = "linux")]
            {
                self.login = None;
                if matches!(self.capture, Capture::Sharing(_)) {
                    self.interrupt();
                }
            }
            return Ok(true);
        }
        if self.interrupted || t.level == 0 {
            // Both Studio and Quick Effects need a new explicit start.
            // Keep the last sample while other port effects continue.
            self.interrupt();
            ensure!(
                self.sampled.is_some(),
                "Ambient screen capture failed. The desktop closed the session."
            );
            return Ok(true);
        }
        // Each unlinked port can choose its own screen region and clock.
        ensure!(t.layers.len() <= 32, "Invalid lighting scene");
        #[cfg(target_os = "linux")]
        let wayland = !matches!(self.capture, Capture::Idle)
            || (!crate::TEST_SUPPORT && crate::foreground::LINUX_SESSION.wayland);
        #[cfg(not(target_os = "linux"))]
        let wayland = false;
        let now = if wayland {
            batch.now
        } else {
            batch.native_time()
        };
        let mut due = [false; 32];
        self.last.resize(t.layers.len(), None);
        for (i, l) in t.layers.iter().enumerate() {
            let Some((area, rate)) = l.screen() else {
                self.last[i] = None;
                continue;
            };
            let at = if wayland {
                now
            } else {
                let key = (token, area, l.display.native()?);
                batch
                    .native
                    .get(&key)
                    .map(|sample| sample.started)
                    .or_else(|| batch.grids.get(&key).and_then(|sample| sample.started))
                    .unwrap_or(now)
            };
            due[i] = l.ambient_average.is_none()
                || self.last[i].is_none_or(|(a, r, last)| {
                    (a, r) != (area, rate) || at.saturating_duration_since(last) >= rate.interval()
                });
        }
        #[cfg(target_os = "linux")]
        if wayland {
            return self.wayland(t, token, batch, &mut due);
        }
        #[cfg(target_os = "linux")]
        if !crate::TEST_SUPPORT {
            if self.login.is_none() {
                self.login = Some(crate::screencast::X11Session::start()?);
            }
            if !self.login.as_ref().unwrap().ready()? {
                return Ok(false);
            }
        }
        // Ports sharing a projection reuse one grid. A legacy area mean
        // keeps its own measurement, even alongside a projected port.
        let mut colors = [None; 32];
        let mut known = 0;
        for (i, l) in t.layers.iter_mut().enumerate() {
            if !due[i] {
                continue;
            }
            let Some((a, rate)) = l.screen() else {
                continue;
            };
            let monitor = l.display.native()?;
            self.verify_login()?;
            let at = if let Some(projection) = &l.projection {
                let (at, grid) = batch.grid(token, a, monitor, projection, self)?;
                self.verify_login()?;
                paint(
                    l,
                    grid,
                    self.last[i].map(|(_, _, last)| at.saturating_duration_since(last)),
                );
                at
            } else {
                let key = (a, monitor);
                let (at, rgb) = if let Some((_, v)) =
                    colors[..known].iter().flatten().find(|(k, _)| *k == key)
                {
                    *v
                } else {
                    ensure!(
                        !crate::TEST_SUPPORT,
                        "Could not read the selected screen region."
                    );
                    let value = (Instant::now(), sample(a, None, monitor)?);
                    self.verify_login()?;
                    colors[known] = Some((key, value));
                    known += 1;
                    value
                };
                paint_colors(l, rgb);
                at
            };
            self.last[i] = Some((a, rate, at));
            self.sampled = Some(at);
        }
        self.verify_login()?;
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    fn wayland(
        &mut self,
        t: &mut crate::studio::Timeline,
        token: u64,
        batch: &mut Batch,
        due: &mut [bool; 32],
    ) -> Result<bool> {
        ensure!(
            t.layers
                .iter()
                .filter(|l| l.enabled())
                .all(|l| !matches!(l.display, Display::Native(_))),
            "Check the display selection before starting Ambient."
        );
        let remember = t
            .layers
            .iter()
            .filter(|l| l.enabled() && l.quick.is_some_and(|q| q.screen.is_some()))
            .all(|l| matches!(l.display, Display::Wayland { remember: true, .. }));
        let stop_on_idle = t
            .layers
            .iter()
            .filter(|l| l.enabled() && l.quick.is_some_and(|q| q.screen.is_some()))
            .any(|l| {
                !matches!(
                    l.display,
                    Display::Wayland {
                        stop_on_idle: false,
                        ..
                    }
                )
            });
        super::require_management()?;
        match &mut self.capture {
            Capture::Idle => {
                let user = crate::screencast::Subscription::start(
                    t,
                    remember,
                    stop_on_idle,
                    &mut batch.wayland,
                )
                .map_err(|e| anyhow::anyhow!("Ambient screen capture failed. {e}"))?;
                self.capture = Capture::Sharing(user);
            }
            Capture::Sharing(user) => {
                if user.update(t) {
                    for (i, layer) in t.layers.iter().enumerate() {
                        due[i] = layer.screen().is_some();
                    }
                }
            }
            Capture::Stopped(_) => {
                ensure!(
                    self.sampled.is_some(),
                    "Ambient screen capture failed. The desktop closed the session."
                );
                return Ok(true);
            }
        }
        let Capture::Sharing(user) = &mut self.capture else {
            unreachable!()
        };
        let result = if !due.iter().any(|&d| d) {
            user.status().map(|()| Some(()))
        } else {
            user.readings::<32>().and_then(|sample| {
                sample
                    .map(|readings| self.apply_readings(t, token, batch, due, readings))
                    .transpose()
            })
        };
        super::require_management()?;
        match result {
            Ok(Some(())) => {}
            Ok(None) => return Ok(false),
            Err(reason) => {
                // Once a row has been displayed keep its last measured colors
                // and other effects live. Another Start Ambient gets a new player.
                self.capture = Capture::Stopped(Some(reason));
                ensure!(
                    self.sampled.is_some(),
                    "Ambient screen capture failed. {reason}"
                );
                return Ok(true);
            }
        };
        for (i, l) in t.layers.iter().enumerate() {
            if due[i]
                && let Some((a, rate)) = l.screen()
            {
                self.last[i] = Some((a, rate, batch.now));
                self.sampled = Some(batch.now);
            }
        }
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    fn apply_readings(
        &self,
        t: &mut Timeline,
        token: u64,
        batch: &mut Batch,
        due: &[bool; 32],
        readings: [Option<crate::screencast::Reading>; 32],
    ) -> std::result::Result<(), &'static str> {
        use crate::screencast::{REGION, Reading};
        // Every enabled screen layer consumes one entry, even on a tick
        // where only its neighbours are due. Never advance a mismatched feed.
        let expected = t
            .layers
            .iter()
            .filter(|l| l.screen().is_some())
            .map(|l| l.projection.is_some());
        if !expected.eq(readings
            .iter()
            .flatten()
            .map(|r| matches!(r, Reading::Grid(_))))
        {
            return Err(REGION);
        }
        let active = t
            .layers
            .iter_mut()
            .enumerate()
            .filter_map(|(i, l)| Some((i, l.screen()?.0, l)));
        for ((i, area, layer), reading) in active.zip(readings.into_iter().flatten()) {
            if !due[i] {
                continue;
            }
            let rgb = match reading {
                Reading::Mean(c) => c,
                Reading::Grid(colors) => {
                    let projection = layer.projection.as_mut().ok_or(REGION)?;
                    let sample = batch
                        .grids
                        .entry((token, area, None))
                        .or_insert(GridSample {
                            grid: colors.grid,
                            detail: colors.detail,
                            started: None,
                        });
                    let elapsed =
                        self.last[i].map(|(_, _, last)| batch.now.saturating_duration_since(last));
                    projection.apply_detail(&sample.grid, sample.detail.as_deref(), elapsed)
                }
            };
            paint_colors(layer, rgb);
        }
        Ok(())
    }

    pub(crate) fn interrupt(&mut self) {
        self.interrupted = true;
        #[cfg(target_os = "linux")]
        {
            self.login = None;
        }
        #[cfg(target_os = "linux")]
        if matches!(self.capture, Capture::Sharing(_))
            || (matches!(self.capture, Capture::Idle) && crate::foreground::LINUX_SESSION.wayland)
        {
            self.capture = Capture::Stopped(None);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn take_warning(&mut self) -> Option<anyhow::Error> {
        let Capture::Stopped(reason) = &mut self.capture else {
            return None;
        };
        let reason = reason.take()?;
        Some(anyhow::anyhow!("Ambient screen capture failed. {reason}"))
    }
}
/// GDI and Core Graphics downsample a checked crop only. For tiny crops
/// expand in memory, preserving the original bitmap's mean for mono.
#[cfg(any(windows, target_os = "macos", test))]
fn bitmap(
    pixels: &[[u8; 4]],
    [w, h]: [usize; 2],
    grid: Option<&mut native::Grid>,
    rgb: impl Fn(&[u8; 4]) -> Rgb,
) -> Result<Rgb> {
    use native::{HEIGHT, WIDTH};
    ensure!(
        (1..=WIDTH).contains(&w) && (1..=HEIGHT).contains(&h) && pixels.len() == w * h,
        "Could not read the selected screen region."
    );
    if let Some(grid) = grid {
        for (i, tile) in grid.0.iter_mut().enumerate() {
            let x = (2 * (i % WIDTH) + 1) * w / (2 * WIDTH);
            let y = (2 * (i / WIDTH) + 1) * h / (2 * HEIGHT);
            *tile = rgb(&pixels[y * w + x]);
        }
    }
    mean(pixels.iter().map(rgb))
}

fn mean(it: impl Iterator<Item = Rgb>) -> Result<Rgb> {
    let mut sums = [0u64; 3];
    let mut n = 0;
    for pixel in it {
        for (i, v) in pixel.into_iter().enumerate() {
            sums[i] += u64::from(v)
        }
        n += 1;
    }
    ensure!(n > 0, "Could not read the selected screen region.");
    Ok(sums.map(|v| ((v + n / 2) / n) as u8))
}
#[cfg(test)]
pub(super) fn spatial_sample(area: Area, rate: crate::studio::ambient::Rate) -> Program {
    use crate::studio::{
        ambient::{Projection, View},
        layout,
        quick::Live,
    };
    let mut t = Timeline::default();
    t.layers[0].kind = crate::studio::Kind::Static;
    t.layers[0].quick = Some(Live {
        rate,
        screen: Some(area),
        random: false,
        argb_fps: None,
    });
    let map = layout::find(0x78, 0).unwrap();
    t.layers[0].projection = Some(Projection::new(View::WHOLE, map, false, rate));
    Program::Layers(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_native_bitmaps_keep_the_original_mean_and_scope_the_cached_grid() -> Result<()> {
        use crate::studio::ambient::{
            Rate,
            native::{Grid, HEIGHT, TILES, WIDTH},
        };
        let mut grid = Box::new(Grid([[0; 3]; TILES]));
        let rgb = |p: &[u8; 4]| [p[0], p[1], p[2]];
        let pixels = [[255, 0, 0, 0], [0, 255, 0, 0], [0, 0, 255, 0]];
        for size in [[3, 1], [1, 3]] {
            assert_eq!(bitmap(&pixels, size, Some(&mut grid), rgb)?, [85; 3]);
            assert_eq!(grid.0[0], [255, 0, 0]);
            assert_eq!(grid.0[(HEIGHT / 2) * WIDTH + WIDTH / 2], [0, 255, 0]);
            assert_eq!(grid.0[TILES - 1], [0, 0, 255]);
        }
        assert!(bitmap(&pixels, [2, 2], Some(&mut grid), rgb).is_err());
        assert!(bitmap(&[], [0, 0], Some(&mut grid), rgb).is_err());
        let area = Area([0, 0, 100, 100]);
        let mut batch = Batch::default();
        let started = batch.now - Duration::from_millis(31);
        let monitor = Some(Monitor::simulated(7, true, [5120, 2160]));
        batch
            .native
            .insert((2, area, monitor), NativeSample { started, grid });
        let Program::Layers(t) = spatial_sample(area, Rate::FIVE) else {
            unreachable!()
        };
        let mut p = t.layers[0].projection.clone().unwrap();
        let (at, frame) = batch.grid(2, area, monitor, &p, &Ambient::default())?;
        assert_eq!(at, started);
        assert_eq!(p.apply_frame(frame, None), [85; 3]);
        assert!(
            batch
                .grid(1, area, monitor, &p, &Ambient::default())
                .is_err()
        );
        assert!(
            batch
                .grid(2, Area([1, 1, 99, 99]), monitor, &p, &Ambient::default())
                .is_err()
        );
        assert!(batch.grid(2, area, None, &p, &Ambient::default()).is_err());
        Ok(())
    }

    #[test]
    fn a_hidden_projection_and_slow_preparation_cannot_raise_the_capture_rate() -> Result<()> {
        use crate::studio::ambient::Rate;
        let area = Area([0, 0, 100, 100]);
        let mut program = spatial_sample(area, Rate::TWO);
        let Program::Layers(t) = &mut program else {
            unreachable!()
        };
        let Program::Layers(mut hidden) = spatial_sample(area, Rate::TEN) else {
            unreachable!()
        };
        hidden.layers[0].visible = false;
        t.layers.insert(0, hidden.layers.remove(0));
        let mut batch = Batch::synthetic(1, area, Grid([[18; 3]; TILES]));
        let actual = batch.now + Duration::from_secs(2);
        batch.grids.values_mut().next().unwrap().started = Some(actual);
        let mut player = Ambient::default();
        assert!(player.refresh(&mut program, 1, &mut batch)?);
        assert_eq!(player.sampled, Some(actual));
        let mut next = Batch::synthetic(1, area, Grid([[81; 3]; TILES]));
        for (delay, expected) in [(100, 18), (499, 18), (500, 81)] {
            next.now = actual + Duration::from_millis(delay);
            assert!(player.refresh(&mut program, 1, &mut next)?);
            let Program::Layers(t) = &program else {
                unreachable!()
            };
            assert!(t.layers[0].ambient_average.is_none());
            assert_eq!(t.layers[1].ambient_average, Some([expected; 3]));
        }
        Ok(())
    }

    #[test]
    fn showing_a_hidden_port_requires_a_fresh_sample_before_its_old_deadline() -> Result<()> {
        let area = Area([0, 0, 100, 100]);
        for other_visible in [false, true] {
            let mut program = spatial_sample(area, Rate::TWO);
            let Program::Layers(t) = &mut program else {
                unreachable!()
            };
            t.layers.push(t.layers[0].clone());
            let mut player = Ambient::default();
            let mut initial = Batch::synthetic(7, area, Grid([[31, 75, 127]; TILES]));
            let start = initial.now;
            assert!(player.refresh(&mut program, 7, &mut initial)?);

            let Program::Layers(t) = &mut program else {
                unreachable!()
            };
            t.layers[0].visible = false;
            t.layers[1].visible = other_visible;
            let mut hidden = Batch {
                now: start + Duration::from_millis(1),
                ..Default::default()
            };
            assert!(player.refresh(&mut program, 7, &mut hidden)?);

            let Program::Layers(t) = &mut program else {
                unreachable!()
            };
            t.layers[0].visible = true;
            assert!(player.native_deadline(&program).is_none());
            let mut shown = Batch::synthetic(7, area, Grid([[203, 13, 51]; TILES]));
            shown.now = start + Duration::from_millis(2);
            assert!(player.refresh(&mut program, 7, &mut shown)?);
            let Program::Layers(t) = &program else {
                unreachable!()
            };
            assert_eq!(t.layers[0].ambient_average, Some([203, 13, 51]));
            assert_eq!(t.layers[1].ambient_average, Some([31, 75, 127]));
        }
        Ok(())
    }

    #[test]
    fn a_group_reuses_its_sample_and_observes_the_selected_limit() -> Result<()> {
        use crate::studio::ambient::Rate;
        let area = Area([10, 0, 60, 95]);
        for rate in Rate::ALL {
            let mut a = Ambient::default();
            let mut b = Ambient::default();
            let mut program = spatial_sample(area, rate);
            let mut first = Batch::synthetic(1, area, Grid([[70, 10, 20]; TILES]));
            let mut next = Batch::synthetic(1, area, Grid([[20, 70, 10]; TILES]));
            let verify = |p: &Program, expected| {
                let Program::Layers(t) = p else {
                    unreachable!()
                };
                assert_eq!(t.layers[0].ambient_average, Some(expected));
            };
            assert!(a.refresh(&mut program, 1, &mut first)?);
            verify(&program, [70, 10, 20]);
            assert!(b.refresh(&mut program, 1, &mut first)?);
            assert_eq!(first.grids.len(), 1);
            assert_eq!(a.sampled, b.sampled);
            next.now = first.now + rate.interval() - Duration::from_millis(1);
            assert!(a.refresh(&mut program, 1, &mut next)?);
            verify(&program, [70, 10, 20]);
            next.now += Duration::from_millis(1);
            assert!(a.refresh(&mut program, 1, &mut next)?);
            verify(&program, [20, 70, 10]);
            a.interrupt();
            first.now = next.now + Duration::from_secs(1);
            assert!(a.refresh(&mut program, 1, &mut first)?);
            verify(&program, [20, 70, 10]);
            assert!(
                Ambient::default()
                    .refresh(&mut program, 2, &mut first)
                    .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn quick_ports_cannot_recapture_after_darkening_or_a_brief_game() -> Result<()> {
        use crate::{
            catalog::{
                Value,
                scenes::{Bank, tests::fixture},
            },
            studio::{Output, quick::Live},
        };
        for cause in ["idle", "game", "toggle"] {
            let (_, panel, mut player) = fixture()?;
            let Program::Layers(t) = &mut player.program else {
                unreachable!()
            };
            let mut unrelated = t.layers[0].clone();
            unrelated.mask = [28].into();
            t.layers.push(unrelated);
            t.level = 100;
            t.layers[0].kind = crate::studio::Kind::Static;
            t.layers[0].quick = Some(Live {
                rate: Default::default(),
                screen: Some(Area([0, 0, 100, 100])),
                random: false,
                argb_fps: None,
            });
            for stop in t.layers[0].stops.values_mut() {
                *stop = [12, 34, 56];
            }
            let last = player.program.clone();
            // A prior sample is old enough to require a new screen read. Test
            // support rejects any attempt, even after the game or dimmer exits.
            let sampled = Instant::now() - Duration::from_secs(1);
            player.ambient.sampled = Some(sampled);
            let target = Output::Product(panel.pid);
            let mut bank = Bank::default();
            if cause == "game" {
                let paint = crate::chroma::fixture(
                    crate::chroma::Kind::Mousepad,
                    serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":1234}}),
                );
                player.attach_game(&panel, &paint)?;
                bank.players.insert(target, player);
                // A game may exit before its first frame is due.
                bank.end_games(&Default::default())?;
            } else if cause == "idle" {
                player.scale = 0;
                player.frame()?;
                assert_eq!(player.zones[&26].last.level, Value::Brightness(0));
                player.scale = 100;
                bank.players.insert(target, player);
            } else {
                use crate::brightness::{Memory, Scope, Turns};
                let mut rules = crate::catalog::scenes::adaptive::Rules::default();
                let mut memory = Memory::default();
                let mut turns = Turns::default();
                turns.push(crate::catalog::backlight::Action::Toggle);
                let scope = Scope {
                    pid: panel.pid,
                    slot: None,
                    turns: &turns,
                    origin: Default::default(),
                };
                bank.players.insert(target, player);
                for level in [0, 100] {
                    assert_eq!(
                        rules.brightness(&mut bank, &Default::default(), &mut memory, scope)?,
                        level
                    );
                    let z = &bank.players[&target].zones[&26];
                    assert_eq!(z.last.level, z.saved.level);
                    if level == 0 {
                        assert_eq!(z.last.color, Value::Effect(1, [0; 3]));
                    }
                }
            }
            bank.tick()?;
            let active = &bank.players[&target];
            assert!(active.program == last);
            assert_eq!(active.ambient.sampled, Some(sampled));
            assert_eq!(active.zones[&26].last.color, Value::Effect(1, [12, 34, 56]));
            bank.stop(None, None, None)?;
        }
        Ok(())
    }

    #[test]
    fn stopping_a_target_interrupts_only_its_own_capture_before_cleanup() -> Result<()> {
        use crate::{
            catalog::scenes::{Bank, tests::fixture},
            studio::Output,
        };
        let mut bank = Bank::default();
        let [a, b, c] = [0x26c, 0xf2c, 0x78].map(Output::Product);
        for (target, token) in [(a, 7), (b, 7), (c, 8)] {
            let (_, _, mut player) = fixture()?;
            player.token = token;
            bank.players.insert(target, player);
        }
        bank.interrupt_ambient(8, Some(a));
        assert!(bank.players.values().all(|p| !p.ambient.interrupted));
        bank.interrupt_ambient(7, Some(b));
        assert!(bank.players[&b].ambient.interrupted);
        assert!(!bank.players[&a].ambient.interrupted && !bank.players[&c].ambient.interrupted);
        bank.interrupt_ambient(7, None);
        assert!(bank.players[&a].ambient.interrupted && !bank.players[&c].ambient.interrupted);
        Ok(())
    }

    #[test]
    fn three_channels_are_averaged_separately() {
        assert!(mean(std::iter::empty()).is_err());
        assert_eq!(
            mean([[10, 20, 30], [20, 40, 50]].into_iter()).unwrap(),
            [15, 30, 40]
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod wayland_tests {
    use super::*;
    use crate::{
        catalog::{
            Value,
            scenes::{Bank, Panel, Player, tests::fixture},
        },
        screencast::Simulated,
        studio::{Output, quick::Live},
    };

    fn playing() -> Result<(Panel, Player, Simulated)> {
        let (_, panel, mut player) = fixture()?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        let area = Area([0, 0, 100, 100]);
        t.layers[0].kind = crate::studio::Kind::Static;
        t.layers[0].quick = Some(Live {
            rate: Default::default(),
            screen: Some(area),
            random: false,
            argb_fps: None,
        });
        let (user, worker) = Simulated::start(area);
        player.ambient.capture = Capture::Sharing(user);
        Ok((panel, player, worker))
    }

    #[test]
    fn mapped_and_uniform_ports_request_only_their_own_slices() -> Result<()> {
        use crate::{
            catalog::{
                presets::{LINK_PORTS, port_key},
                strips,
            },
            product::Preference,
            studio::quick::{self, FPS_KEY, MAP_KEY},
        };
        let pid = strips::WIRELESS;
        let layout = strips::Wiring::default().layout(
            pid,
            Some(&strips::Ports {
                physical: [12, 12, 10, 0, 0, 0],
                configured: [0; 6],
            }),
        )?;
        let ids = [26, 27, 28];
        let mut prefs = BTreeMap::from([(port_key(None, LINK_PORTS), Preference::Toggle(false))]);
        for (id, left, right, fps) in [(26, 0, 50, 2), (27, 50, 100, 10), (28, 0, 100, 5)] {
            let k = |label| port_key(Some(id), label);
            prefs.insert(k("Quick Effect"), Preference::Choice("Ambient".into()));
            prefs.insert(k("Left"), Preference::Number(left));
            prefs.insert(k("Right"), Preference::Number(right));
            prefs.insert(k(FPS_KEY), Preference::Number(fps));
            prefs.insert(k(MAP_KEY), Preference::Toggle(id != 28));
        }
        let mut program = quick::make(pid, &ids, Some(&layout), |k| prefs.get(k))?;
        let (user, mut worker) = Simulated::start(Area([0, 0, 100, 100]));
        let mut ambient = Ambient {
            capture: Capture::Sharing(user),
            ..Default::default()
        };
        let at = Instant::now();
        let tick = |ms| Batch {
            now: at + Duration::from_millis(ms),
            ..Default::default()
        };
        assert!(!ambient.refresh(&mut program, 7, &mut tick(0))?);
        worker.row(&[[10; 3], [20; 3], [60; 3], [70; 3]]);
        assert!(ambient.refresh(&mut program, 7, &mut tick(0))?);
        let verify = |program: &Program, colors: [u8; 5]| -> Result<()> {
            let Program::Layers(t) = program else {
                unreachable!()
            };
            for id in ids {
                let lights = || layout.visible().filter(|c| c.region == id);
                let shade = |c| t.pixel(0, id, &layout, c, 0.);
                let lo = 2 * usize::from(id - 26);
                assert_eq!(shade(lights().next().unwrap())?, [colors[lo]; 3]);
                assert_eq!(
                    shade(lights().last().unwrap())?,
                    [colors[(lo + 1).min(4)]; 3]
                );
            }
            Ok(())
        };
        verify(&program, [10, 20, 60, 70, 40])?;
        worker.row(&[[50; 3], [70; 3], [80; 3], [120; 3]]);
        for (ms, colors) in [
            (100, [10, 20, 80, 120, 40]),
            (200, [10, 20, 80, 120, 80]),
            (500, [50, 70, 80, 120, 80]),
        ] {
            assert!(ambient.refresh(&mut program, 7, &mut tick(ms))?);
            verify(&program, colors)?;
        }
        ambient.interrupt();
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn unlinked_ports_share_the_source_but_paint_on_their_own_clocks() -> Result<()> {
        let (_, mut player, worker) = playing()?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        let first = &mut t.layers[0];
        first.quick.as_mut().unwrap().rate = Rate::TWO;
        let mut second = first.clone();
        second.quick.as_mut().unwrap().rate = Rate::TEN;
        t.layers.push(second);
        let mut batch = Batch::default();
        let start = batch.now;
        // Install both requests while there is no access to pixels.
        assert!(!player.ambient.refresh(&mut player.program, 7, &mut batch)?);
        for (at, source, expected) in [
            (0, 10, [10, 10]),
            (99, 20, [10, 10]),
            (100, 20, [10, 20]),
            (200, 30, [10, 30]),
            (400, 40, [10, 40]),
            (500, 50, [50, 50]),
        ] {
            batch.now = start + Duration::from_millis(at);
            worker.frame([source; 3]);
            assert!(player.ambient.refresh(&mut player.program, 7, &mut batch)?);
            let Program::Layers(t) = &player.program else {
                unreachable!()
            };
            assert!(
                t.layers
                    .iter()
                    .map(|l| l.ambient_average)
                    .eq(expected.map(|v| Some([v; 3]))),
                "{at}"
            );
        }
        // Losing the source is observable even if no port would be due.
        worker.fail("The desktop closed the session.");
        assert!(player.ambient.refresh(&mut player.program, 7, &mut batch)?);
        assert!(player.ambient.take_warning().is_some());
        assert!(player.ambient.take_warning().is_none());
        Ok(())
    }

    #[test]
    fn one_group_start_cannot_prompt_again_after_the_first_player_loses_permission() -> Result<()> {
        let area = Area([0, 0, 100, 100]);
        let mut batch = Batch::default();
        let (first, worker) = Simulated::start_in(&mut batch.wayland, area, None)?;
        let mut worker = worker.unwrap();
        let (second, extra) = Simulated::start_in(&mut batch.wayland, area, None)?;
        assert!(extra.is_none());
        assert!(first.read().unwrap().is_none() && second.read().unwrap().is_none());
        let denied = "Desktop permission denied or cancelled.";
        worker.fail(denied);
        let later = Simulated::start_in(&mut batch.wayland, area, None);
        assert_eq!(later.err().unwrap().to_string(), denied);
        drop((first, second));
        assert!(worker.stopped());
        let mut retry = Batch::default();
        let (user, worker) = Simulated::start_in(&mut retry.wayland, area, None)?;
        worker.as_ref().unwrap().frame([10, 20, 30]);
        assert_eq!(user.read().unwrap().unwrap()[&area], [10, 20, 30]);
        Ok(())
    }

    #[test]
    fn an_incomplete_or_changed_wayland_feed_never_paints_part_of_a_frame() {
        let mut program =
            spatial_sample(Area([0, 0, 100, 100]), crate::studio::ambient::Rate::FIVE);
        let Program::Layers(t) = &mut program else {
            unreachable!()
        };
        let mut mean = t.layers[0].clone();
        mean.projection = None;
        t.layers.insert(0, mean);
        let original = t.clone();
        let mut batch = Batch::default();
        for count in [1, 2] {
            let readings = std::array::from_fn(|i| {
                (i < count).then_some(crate::screencast::Reading::Mean([255, 255, 255]))
            });
            assert!(
                Ambient::default()
                    .apply_readings(t, 1, &mut batch, &[true; 32], readings)
                    .is_err()
            );
            assert!(t == &original && batch.grids.is_empty());
        }
    }

    #[test]
    fn spatial_projection_waits_for_wayland_consent_and_does_not_reopen() -> Result<()> {
        let area = Area([25, 25, 75, 75]);
        let (user, mut worker) = Simulated::start(area);
        let mut ambient = Ambient {
            capture: Capture::Sharing(user),
            ..Default::default()
        };
        let mut program = spatial_sample(area, crate::studio::ambient::Rate::FIVE);
        let original = program.clone();
        let mut batch = Batch::default();
        assert!(!ambient.refresh(&mut program, 1, &mut batch)?);
        assert!(program == original && batch.grids.is_empty());
        worker.frame([32, 64, 128]);
        assert!(ambient.refresh(&mut program, 1, &mut batch)?);
        let Program::Layers(t) = &program else {
            unreachable!()
        };
        assert_eq!(t.layers[0].ambient_average, Some([32, 64, 128]));
        worker.fail("The desktop closed the session.");
        let last = program.clone();
        batch.now += Duration::from_secs(1);
        assert!(ambient.refresh(&mut program, 1, &mut batch)?);
        assert!(worker.stopped());
        assert!(ambient.take_warning().is_some());
        assert!(ambient.refresh(&mut program, 1, &mut batch)?);
        assert!(program == last && ambient.take_warning().is_none());
        Ok(())
    }

    #[test]
    fn pending_and_denied_capture_do_not_write_placeholder_colors() -> Result<()> {
        let (panel, mut player, mut worker) = playing()?;
        let region = panel.zones[&26];
        let before = region.read(&mut player.link)?;
        player.frame()?;
        assert_eq!(region.read(&mut player.link)?, before);
        worker.fail("Desktop permission denied or cancelled.");
        let error = player.frame().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Ambient screen capture failed. Desktop permission denied or cancelled."
        );
        assert_eq!(region.read(&mut player.link)?, before);
        assert!(worker.stopped());
        Ok(())
    }

    #[test]
    fn pending_stop_and_lost_permission_never_overwrite_external_changes() -> Result<()> {
        for pending in [true, false] {
            let (panel, mut player, mut worker) = playing()?;
            let region = panel.zones[&26];
            if !pending {
                worker.frame([25, 40, 50]);
            }
            player.frame()?;
            let level = region.read(&mut player.link)?.level;
            let changed = Value::Brightness(230);
            region
                .level()
                .write_at(&mut player.link, 0, level, changed)?;
            if pending {
                player.scale = 0;
            } else {
                player.ambient.sampled = Some(Instant::now() - Duration::from_secs(1));
                worker.fail("The desktop closed the session.");
            }
            assert_eq!(player.frame().is_err(), pending);
            assert!(worker.stopped());
            assert_eq!(region.read(&mut player.link)?.level, changed);
        }
        Ok(())
    }

    #[test]
    fn lost_permission_freezes_only_screen_colors_reports_once_and_never_reopens() -> Result<()> {
        let (panel, mut player, mut worker) = playing()?;
        let target = Output::Product(panel.pid);
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        let mut unrelated = t.layers[0].clone();
        unrelated.quick = None;
        unrelated.mask = [28].into();
        let saved = unrelated.stops.clone();
        t.layers.push(unrelated);

        worker.frame([12, 34, 56]);
        player.frame()?;
        let Program::Layers(t) = &player.program else {
            unreachable!()
        };
        assert_eq!(t.layers[0].ambient_average, Some([12, 34, 56]));
        assert_eq!(t.layers[1].stops, saved);
        player.ambient.sampled = Some(Instant::now() - Duration::from_secs(1));
        worker.fail("The desktop closed the session.");
        let mut bank = Bank::default();
        bank.players.insert(target, player);
        assert_eq!(
            bank.tick().unwrap_err().to_string(),
            "Ambient screen capture failed. The desktop closed the session."
        );
        assert!(worker.stopped());
        worker.frame([220, 220, 220]);
        bank.tick()?;
        let Program::Layers(t) = &bank.players[&target].program else {
            unreachable!()
        };
        assert_eq!(t.layers[0].ambient_average, Some([12, 34, 56]));
        assert_eq!(t.layers[1].stops, saved);
        assert!(matches!(
            bank.players[&target].ambient.capture,
            Capture::Stopped(None)
        ));
        Ok(())
    }

    #[test]
    fn opt_out_between_players_releases_a_pending_portal_request() -> Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (panel, player, mut worker) = playing()?;
        let mut bank = Bank::default();
        bank.players.insert(Output::Product(panel.pid), player);
        let blocked = Arc::new(AtomicBool::new(false));
        crate::catalog::scenes::with_management(&blocked, || {
            assert!(!worker.stopped());
            // The worker entered its lighting tick with permission. It
            // was revoked before this player's turn to poll the portal.
            blocked.store(true, Ordering::Release);
            assert!(bank.tick().is_err());
            assert!(worker.stopped());
            assert!(bank.tokens().next().is_none());
        });
        Ok(())
    }

    #[test]
    fn stop_disable_removal_and_hidden_layers_release_pending_user() -> Result<()> {
        for action in ["stop", "disable", "unplug", "hidden"] {
            let (panel, player, mut worker) = playing()?;
            let mut bank = Bank::default();
            let target = Output::Product(panel.pid);
            bank.players.insert(target, player);
            bank.stop(Some(22), Some(target), None)?;
            assert!(!worker.stopped());
            match action {
                "stop" => bank.stop(Some(7), Some(target), None)?,
                "disable" => bank.relinquish(),
                "unplug" => bank.retain(&[]),
                _ => {
                    let player = bank.players.get_mut(&target).unwrap();
                    let Program::Layers(t) = &mut player.program else {
                        unreachable!()
                    };
                    t.layers[0].visible = false;
                    assert!(player.ambient.refresh(
                        &mut player.program,
                        player.token,
                        &mut Batch::default()
                    )?);
                }
            }
            assert!(worker.stopped(), "{action}");
        }
        Ok(())
    }

    #[test]
    fn darkening_the_player_ends_capture_until_a_new_explicit_start() -> Result<()> {
        let (_, mut player, mut worker) = playing()?;
        worker.frame([1, 2, 3]);
        player.frame()?;
        player.scale = 0;
        player.frame()?;
        assert!(worker.stopped());
        player.scale = 100;
        player.frame()?;
        assert!(matches!(player.ambient.capture, Capture::Stopped(None)));
        Ok(())
    }
}

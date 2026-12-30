//! Opt-in camera preview. Only the live product page can start and keep a
//! session alive. Frames go directly to one bounded in-memory slot.
use crate::catalog::units::{self, Scope, Unit};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Cursor,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Format {
    Mjpeg,
    Yuy2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    num: u32,
    den: u32,
    format: Format,
}
impl Mode {
    fn new(width: u32, height: u32, num: u32, den: u32, format: Format) -> Option<Self> {
        if !(80..=4096).contains(&width)
            || !(60..=2160).contains(&height)
            || !width.is_multiple_of(2)
            || den == 0
            || num < den
            || u64::from(num) > u64::from(den) * 240
        {
            return None;
        }
        Some(Self {
            width,
            height,
            num,
            den,
            format,
        })
    }
    fn fps(self) -> u32 {
        (f64::from(self.num) / f64::from(self.den)).round() as u32
    }
    pub fn label(self) -> String {
        format!(
            "{} × {}  ·  {} fps  ·  {}",
            self.width,
            self.height,
            self.fps(),
            match self.format {
                Format::Mjpeg => "MJPEG",
                Format::Yuy2 => "YUY2",
            }
        )
    }
    fn bytes(self) -> usize {
        (self.width * self.height * 2) as usize
    }
}
pub struct Frame {
    pub size: [usize; 2],
    pub rgb: Vec<u8>,
}
const LIMIT: usize = 24 * 1024 * 1024;

fn decode(mode: Mode, stride: usize, raw: &[u8]) -> Result<Frame> {
    ensure!(
        !raw.is_empty() && raw.len() <= LIMIT,
        "Unexpected camera frame size"
    );
    let (w, h) = (mode.width as usize, mode.height as usize);
    let scale = w.div_ceil(960).max(h.div_ceil(540));
    let size = [w.div_ceil(scale), h.div_ceil(scale)];
    let mut rgb = Vec::with_capacity(size[0] * size[1] * 3);
    match mode.format {
        Format::Mjpeg => {
            let mut reader =
                image::ImageReader::with_format(Cursor::new(raw), image::ImageFormat::Jpeg);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(mode.width);
            limits.max_image_height = Some(mode.height);
            limits.max_alloc = Some(64 * 1024 * 1024);
            reader.limits(limits);
            let img = reader.decode()?;
            ensure!(
                (img.width(), img.height()) == (mode.width, mode.height),
                "Camera changed frame size"
            );
            let source = img.into_rgb8();
            for y in (0..h).step_by(scale) {
                let line = &source.as_raw()[y * w * 3..(y + 1) * w * 3];
                for pixel in line.chunks_exact(3).step_by(scale) {
                    rgb.extend_from_slice(pixel);
                }
            }
        }
        Format::Yuy2 => {
            ensure!(
                (2 * w..=2 * w + 4096).contains(&stride) && raw.len() >= h * stride,
                "Incomplete camera frame"
            );
            for y in (0..h).step_by(scale) {
                let line = &raw[y * stride..(y + 1) * stride];
                for x in (0..w).step_by(scale) {
                    let i = (x & !1) * 2;
                    let luma = (i32::from(line[x * 2]) - 16) * 298;
                    let u = i32::from(line[i + 1]) - 128;
                    let v = i32::from(line[i + 3]) - 128;
                    let components = [luma + 409 * v, luma - 100 * u - 208 * v, luma + 516 * u];
                    rgb.extend(components.map(|c| ((c + 128) >> 8).clamp(0, 255) as u8));
                }
            }
        }
    }
    Ok(Frame { size, rgb })
}

struct Feed {
    last_view: Instant,
    closed: bool,
    mode: Option<Mode>,
    modes: Vec<Mode>,
    frame: Option<Frame>,
    error: Option<String>,
}
impl Feed {
    fn active(&self) -> bool {
        !self.closed && self.last_view.elapsed() <= Duration::from_secs(2)
    }
}
type Shared = Arc<Mutex<Feed>>;

/// A source is bound to one USB arrival in the editor that requested it.
/// Recheck that editor before and after discovery and opening. Scope only
/// the actual lookup to this unit so a replacement can never fill its role.
struct Selection<'a> {
    unit: Unit,
    shared: &'a Shared,
    resolve: &'a dyn Fn(u16) -> Result<Unit>,
}
impl Selection<'_> {
    fn check(&self) -> Result<()> {
        ensure!(
            self.shared.lock().is_ok_and(|s| s.active()),
            "Camera preview stopped"
        );
        ensure!(
            super::supported(self.unit.pid)
                && !self.unit.bluetooth
                && self.unit != self.unit.persistent()
                && units::accepts(self.unit.pid, || Some(self.unit))
                && (self.resolve)(self.unit.pid)? == self.unit,
            "Camera disconnected"
        );
        Ok(())
    }

    fn pinned<T>(&self, run: impl FnOnce() -> Result<T>) -> Result<T> {
        self.check()?;
        let result = Scope::Device(self.unit).run(run)?;
        self.check()?;
        Ok(result)
    }
}
pub struct View(Shared);
impl View {
    pub fn snapshot(&self) -> Result<(Vec<Mode>, Option<Mode>, Option<Frame>)> {
        let mut data = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Camera preview stopped"))?;
        if let Some(ref e) = data.error {
            bail!("{e}");
        }
        ensure!(data.active(), "Camera preview stopped");
        data.last_view = Instant::now();
        Ok((data.modes.clone(), data.mode, data.frame.take()))
    }
    pub fn select(&self, mode: Mode) {
        if let Ok(mut d) = self.0.lock()
            && d.modes.contains(&mode)
            && d.mode != Some(mode)
        {
            d.frame = None;
            d.mode = Some(mode);
        }
    }
}
impl Drop for View {
    fn drop(&mut self) {
        if let Ok(mut d) = self.0.lock() {
            d.closed = true;
            d.frame = None;
        }
    }
}

struct Producer {
    shared: Shared,
    last_image: Option<Instant>,
}
impl Producer {
    fn offer(&self, mut list: Vec<Mode>) -> Result<()> {
        list.sort_by_key(|m| (m.width, m.height, m.fps(), m.format));
        list.dedup_by_key(|m| (m.width, m.height, m.fps(), m.format));
        let best = list
            .iter()
            .min_by_key(|m| {
                (
                    m.width.abs_diff(1280) + m.height.abs_diff(720),
                    m.fps().abs_diff(30),
                    m.format,
                )
            })
            .copied()
            .context("No supported MJPEG or YUY2 video format")?;
        let mut d = self
            .shared
            .lock()
            .map_err(|_| anyhow::anyhow!("Preview closed"))?;
        d.mode = Some(best);
        d.modes = list;
        Ok(())
    }
    fn desired(&self) -> Option<Mode> {
        let d = self.shared.lock().ok()?;
        if !d.active() {
            return None;
        }
        d.mode
    }
    fn needed(&self) -> bool {
        self.last_image
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(49))
            && self
                .shared
                .lock()
                .is_ok_and(|d| d.active() && d.frame.is_none())
    }
    fn image(&mut self, mode: Mode, stride: usize, raw: &[u8]) -> Result<()> {
        if !self.needed() {
            return Ok(());
        }
        let frame = decode(mode, stride, raw)?;
        if let Ok(mut d) = self.shared.lock()
            && d.active()
            && d.mode == Some(mode)
        {
            d.frame = Some(frame);
            self.last_image = Some(Instant::now());
        }
        Ok(())
    }
}
fn channel() -> (View, Producer) {
    let shared = Arc::new(Mutex::new(Feed {
        last_view: Instant::now(),
        closed: false,
        frame: None,
        modes: Vec::new(),
        mode: None,
        error: None,
    }));

    (
        View(shared.clone()),
        Producer {
            shared,
            last_image: None,
        },
    )
}
pub fn start(unit: Unit) -> Result<View> {
    ensure!(
        !crate::TEST_SUPPORT
            && super::supported(unit.pid)
            && !unit.bluetooth
            && unit != unit.persistent()
            && units::accepts(unit.pid, || Some(unit)),
        "Camera preview is unavailable"
    );
    let (view, mut output) = channel();
    std::thread::Builder::new()
        .name("camera preview".into())
        .spawn(crate::catalog::units::scoped(move || {
            let shared = output.shared.clone();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let source = Selection {
                    unit,
                    shared: &shared,
                    resolve: &units::unique_usb,
                };
                let device =
                    source.pinned(|| super::unique(unit.pid, super::platform::devices()?))?;
                capture::run(device, &source, &mut output)
            }))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Camera preview interrupted")));
            if let Ok(mut d) = shared.lock() {
                d.closed = true;
                d.frame = None;
                d.error = result.err().map(|e| format!("{e:#}"));
            }
        }))?;
    Ok(view)
}

#[cfg(windows)]
#[path = "preview/windows.rs"]
mod capture;
#[cfg(target_os = "linux")]
#[path = "preview/linux.rs"]
mod capture;

#[cfg(test)]
mod tests {
    use super::*;
    fn input(format: Format) -> Mode {
        Mode::new(128, 64, 30, 1, format).unwrap()
    }
    #[test]
    fn preview_opens_only_the_selected_arrival_and_never_falls_back() {
        use std::cell::Cell;
        let pid = 0xe0b;
        let a = Unit::new(pid, b"left", 1);
        let b = Unit::new(pid, b"right", 2);
        let replacement = Unit::new(pid, b"left", 3);
        let (view, output) = channel();
        let live = Cell::new(a);
        let lookup = |id| {
            assert_eq!(id, pid);
            Ok(live.get())
        };
        let choice = Selection {
            unit: a,
            shared: &output.shared,
            resolve: &lookup,
        };
        let cameras = [a, b];
        let sources = || {
            cameras
                .into_iter()
                .filter(|&unit| units::accepts(pid, || Some(unit)))
                .map(|unit| (pid, unit))
                .collect()
        };
        assert!(super::super::unique(pid, sources()).is_err());
        assert_eq!(
            choice
                .pinned(|| super::super::unique(pid, sources()))
                .unwrap(),
            a
        );
        assert!(
            Scope::Device(b)
                .run(|| choice.pinned::<()>(|| panic!("other editor")))
                .is_err()
        );
        for unit in [b, replacement] {
            live.set(unit);
            assert!(choice.pinned::<()>(|| panic!("new camera")).is_err());
        }
        live.set(a);
        assert!(
            choice
                .pinned(|| {
                    assert_eq!(units::selected(), Some(a));
                    live.set(replacement);
                    Ok("opened")
                })
                .is_err()
        );
        live.set(a);
        for unit in [
            a.persistent(),
            Unit::paired(pid, b"radio"),
            Unit::new(0x524, b"microphone", 1),
        ] {
            let invalid = Selection { unit, ..choice };
            assert!(
                invalid
                    .pinned::<()>(|| panic!("not an attached camera"))
                    .is_err()
            );
        }
        assert!(start(a).is_err());
        drop(view);
        assert!(choice.pinned::<()>(|| panic!("closed")).is_err());
    }

    #[test]
    fn yuy2_checks_stride_and_chroma_before_display() {
        let m = input(Format::Yuy2);
        let mut data = vec![0; 264 * 64];
        for row in data.chunks_exact_mut(264) {
            for px in row[..256].chunks_exact_mut(4) {
                px.copy_from_slice(&[16, 128, 235, 128]);
            }
        }
        let v = decode(m, 264, &data).unwrap();
        assert_eq!(v.size, [128, 64]);
        assert!(v.rgb.chunks_exact(6).all(|p| p == [0, 0, 0, 255, 255, 255]));
        assert!(decode(m, 264, &data[1..]).is_err());
        assert!(decode(m, 1, &data).is_err());
        assert!(decode(m, usize::MAX, &data).is_err());
    }
    #[test]
    fn jpeg_is_bounded_by_the_negotiated_size() {
        let mut data = vec![];
        let m = input(Format::Mjpeg);
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode(
                &vec![46; 128 * 64 * 3],
                128,
                64,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let v = decode(m, 0, &data).unwrap();
        assert_eq!(v.size, [128, 64]);
        assert_eq!(v.rgb.len(), 3 * 128 * 64);
        assert!(decode(Mode { width: 126, ..m }, 0, &data).is_err());
        assert!(decode(Mode { width: 130, ..m }, 0, &data).is_err());
        assert!(decode(m, 0, &data[..8]).is_err());
    }
    #[test]
    fn only_the_current_mode_can_send_a_frame_and_view_owns_the_session() {
        let (ui, mut worker) = channel();
        let m = input(Format::Yuy2);
        let other = Mode::new(1280, 720, 30000, 1001, Format::Mjpeg).unwrap();
        worker.offer(vec![m, m, other]).unwrap();
        assert_eq!(worker.desired(), Some(other));
        assert_eq!(ui.snapshot().unwrap().0.len(), 2);
        ui.select(Mode { width: 92, ..m });
        assert_eq!(worker.desired(), Some(other));
        let bytes = vec![128; m.bytes()];
        worker.image(m, 256, &bytes).unwrap();
        assert!(ui.snapshot().unwrap().2.is_none());
        ui.select(m);
        worker.image(m, 256, &bytes).unwrap();
        assert!(!worker.needed());
        assert!(ui.snapshot().unwrap().2.is_some());
        assert!(ui.snapshot().unwrap().2.is_none());
        drop(ui);
        assert!(worker.desired().is_none());
        assert!(!worker.needed());
    }
    #[test]
    fn unattended_previews_time_out_even_when_the_window_stops_drawing() {
        let (view, worker) = channel();
        worker.offer(vec![input(Format::Mjpeg)]).unwrap();
        worker.shared.lock().unwrap().last_view = Instant::now() - Duration::from_secs(4);
        assert!(worker.desired().is_none());
        assert!(!worker.needed());
        assert!(view.snapshot().is_err());
        assert!(worker.desired().is_none());
        assert!(Mode::new(0, 0, 30, 1, Format::Yuy2).is_none());
        assert!(Mode::new(1920, 1080, 30, 0, Format::Mjpeg).is_none());
    }
}

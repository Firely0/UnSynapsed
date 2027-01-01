//! The long ARGB frame reports use interface 1. Only one complete batch
//! commits the image. Ordinary controls keep using interface 0.
use super::*;
use crate::catalog::strips::Ports;
use std::cell::RefCell;
#[cfg(windows)]
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};

#[cfg(not(target_os = "macos"))]
type Device = hidapi::HidDevice;
#[cfg(target_os = "macos")]
type Device = crate::mac::StripOutput;

pub(super) struct OutputPort {
    #[cfg(not(windows))]
    device: Device,
    #[cfg(windows)]
    device: Arc<Mutex<Device>>,
    pid: u16,
    // Explicit opt-in; never add a per-frame log to normal playback.
    stats: Option<RefCell<FrameStats>>,
}

struct FrameStats {
    window: Option<Instant>,
    last: Option<Instant>,
    batches: u32,
    send_time: Duration,
    max_gap: Duration,
    max_send: Duration,
}
impl FrameStats {
    fn new() -> Self {
        Self {
            window: None,
            last: None,
            batches: 0,
            send_time: Duration::ZERO,
            max_gap: Duration::ZERO,
            max_send: Duration::ZERO,
        }
    }
    fn record(&mut self, start: Instant, end: Instant) {
        let (Some(window), Some(last)) = (self.window, self.last) else {
            self.window = Some(end);
            self.last = Some(end);
            return;
        };
        let send = end - start;
        self.send_time += send;
        self.max_send = self.max_send.max(send);
        self.max_gap = self.max_gap.max(end.duration_since(last));
        self.last = Some(end);
        self.batches += 1;
        let elapsed = end.duration_since(window);
        if elapsed >= Duration::from_secs(5) {
            // This is host-side batch throughput, not LED refresh readback.
            let count = f64::from(self.batches);
            eprintln!(
                "[ARGB 0F1F frames] {:.1} batches/s | avg send {:.1} ms | max send {:.1} ms | max gap {:.1} ms",
                count / elapsed.as_secs_f64(),
                self.send_time.as_secs_f64() * 1000. / count,
                self.max_send.as_secs_f64() * 1000.,
                self.max_gap.as_secs_f64() * 1000.,
            );
            *self = Self::new();
            self.window = Some(end);
            self.last = Some(end);
        }
    }
}
impl OutputPort {
    pub(super) fn open(pid: u16) -> Result<Self> {
        ensure!(
            strips::spec(pid).is_some(),
            "No long LED report on this device"
        );
        #[cfg(not(target_os = "macos"))]
        let device = {
            let hid = crate::catalog::units::usb_hid_api()?;
            let mut frames = hid
                .device_list()
                .filter(|d| crate::catalog::units::hid(d))
                .filter(|d| {
                    d.vendor_id() == 0x1532
                        && d.product_id() == pid
                        && d.interface_number() == 1
                        && matches!(d.bus_type(), hidapi::BusType::Usb)
                });
            let one = frames.next().context("Missing the ARGB frame interface")?;
            ensure!(
                frames.all(|d| d.path() == one.path()),
                "Multiple ARGB controllers. Connect one at a time."
            );
            crate::catalog::units::open_usb_hid(one, &hid)?
        };
        #[cfg(target_os = "macos")]
        let device = Device::open(pid)?;
        let stats =
            (pid == strips::USB && frame_stats(pid)).then(|| RefCell::new(FrameStats::new()));
        #[cfg(windows)]
        let device = Arc::new(Mutex::new(device));
        Ok(Self { device, pid, stats })
    }
    pub(super) fn send(&self, p: &Ports, frame: &[u8]) -> Result<()> {
        self.send_checked(p, frame, || Ok(()))
    }

    fn send_checked(
        &self,
        p: &Ports,
        frame: &[u8],
        mut permit: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let start = self.stats.as_ref().map(|_| Instant::now());
        #[cfg(windows)]
        let device = self
            .device
            .lock()
            .map_err(|_| anyhow::anyhow!("ARGB output unavailable"))?;
        #[cfg(not(windows))]
        let device = &self.device;
        batch(self.pid, p, frame, |bytes| {
            permit()?;
            #[cfg(not(target_os = "macos"))]
            device.send_feature_report(bytes)?;
            #[cfg(target_os = "macos")]
            device.send(bytes)?;
            Ok(())
        })?;
        if let (Some(stats), Some(start)) = (&self.stats, start) {
            stats.borrow_mut().record(start, Instant::now());
        }
        Ok(())
    }
}
// Only the direct, verified Windows 0F1F stream uses a separate clock.
// The main worker still owns all controls and can revoke the output at any
// moment. A stale verification never grants an indefinite frame lease.
#[cfg(windows)]
pub(super) struct Animation {
    stop: Arc<AtomicBool>,
    verified: Arc<Mutex<Instant>>,
    task: Option<JoinHandle<Result<()>>>,
}

#[cfg(windows)]
const MAX_FRAME_LEASE: Duration = Duration::from_secs(2);

// A process-local high resolution timer is not tied to the visibility of
// the desktop window. Older Windows versions fall back to park_timeout.
#[cfg(windows)]
struct FrameTimer(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl FrameTimer {
    fn new() -> Self {
        use windows_sys::Win32::System::Threading::CreateWaitableTimerExW;
        // CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_MODIFY_STATE | SYNCHRONIZE.
        Self(unsafe { CreateWaitableTimerExW(std::ptr::null(), std::ptr::null(), 2, 0x0010_0002) })
    }
    fn wait(&self, duration: Duration) {
        use windows_sys::Win32::System::Threading::{SetWaitableTimer, WaitForSingleObject};
        let ticks = -(duration.as_nanos().div_ceil(100).min(i64::MAX as u128) as i64).max(1);
        if !self.0.is_null()
            && unsafe { SetWaitableTimer(self.0, &ticks, 0, None, std::ptr::null(), 0) } != 0
        {
            // At most one frame interval before checking the stop flag again.
            if unsafe { WaitForSingleObject(self.0, 50) } == 0 {
                return;
            }
        }
        thread::park_timeout(duration);
    }
}
#[cfg(windows)]
impl Drop for FrameTimer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
impl Animation {
    pub(super) fn launch(
        output: &OutputPort,
        ports: Ports,
        timeline: crate::studio::Timeline,
        layout: Arc<crate::studio::layout::Layout>,
        ids: Vec<u8>,
        start: Instant,
        fps: u8,
    ) -> Result<Option<Self>> {
        if crate::TEST_SUPPORT || output.pid != strips::USB {
            return Ok(None);
        }
        let Some(blocked) = management::frame_lease() else {
            return Ok(None);
        };
        let Some((policy, unit)) = device_management::frame_context(output.pid) else {
            return Ok(None);
        };
        crate::link::start_shortcut_write(output.pid)?;
        require_management()?;
        ensure!((30..=60).contains(&fps), "Invalid lighting frame rate");
        let stop = Arc::new(AtomicBool::new(false));
        let verified = Arc::new(Mutex::new(Instant::now()));
        let done = stop.clone();
        let checked = verified.clone();
        let device = output.device.clone();
        let stats = output.stats.is_some();
        if stats {
            eprintln!("[ARGB 0F1F frames] independent output target {fps} FPS");
        }
        let task = thread::Builder::new()
            .name("ARGB 0F1F frames".into())
            .spawn(move || {
                with_device_lighting(policy, || {
                    device_lighting_routes([(strips::USB, unit)].into());
                    with_management(&blocked, || {
                        with_device_target(strips::USB, || {
                            let output = OutputPort {
                                device,
                                pid: strips::USB,
                                stats: stats.then(|| RefCell::new(FrameStats::new())),
                            };
                            let interval =
                                Duration::from_nanos(1_000_000_000u64.div_ceil(u64::from(fps)));
                            // Normal Stop is not an error. Check between individual
                            // reports too; never latch another batch after revocation.
                            let permitted = || -> Result<()> {
                                ensure!(!done.load(Ordering::Acquire), "ARGB stream stopped");
                                require_management()?;
                                let stamp = checked.lock().map_err(|_| {
                                    anyhow::anyhow!("ARGB verification unavailable")
                                })?;
                                ensure!(
                                    stamp.elapsed() < MAX_FRAME_LEASE,
                                    "ARGB verification expired"
                                );
                                Ok(())
                            };
                            let timer = FrameTimer::new();
                            if stats {
                                eprintln!(
                                    "[ARGB 0F1F timer] high resolution: {}",
                                    !timer.0.is_null()
                                );
                            }
                            let mut last = Vec::new();
                            let mut due = Instant::now();
                            loop {
                                if done.load(Ordering::Acquire) {
                                    return Ok(());
                                }
                                if let Err(e) = permitted() {
                                    if done.load(Ordering::Acquire) {
                                        return Ok(());
                                    }
                                    return Err(e);
                                }
                                let now = Instant::now();
                                if now < due {
                                    timer.wait(due - now);
                                    continue;
                                }
                                let elapsed = (start.elapsed().as_millis()
                                    % u128::from(timeline.length.max(1)))
                                    as u32;
                                let image =
                                    super::matrix::render_argb(&timeline, &layout, &ids, elapsed)?;
                                if image != last {
                                    if let Err(e) = output.send_checked(&ports, &image, &permitted)
                                    {
                                        if done.load(Ordering::Acquire) {
                                            return Ok(());
                                        }
                                        return Err(e);
                                    }
                                    last = image;
                                }
                                // No catch-up bursts after OS scheduling delays.
                                due =
                                    (now + interval).max(Instant::now() + Duration::from_millis(1));
                            }
                        })
                    })
                })
            })?;
        Ok(Some(Self {
            stop,
            verified,
            task: Some(task),
        }))
    }

    pub(super) fn check(&mut self) -> Result<()> {
        if self.task.as_ref().is_some_and(|t| t.is_finished()) {
            self.join()?;
            bail!("ARGB frame worker stopped");
        }
        Ok(())
    }

    pub(super) fn renew(&mut self) -> Result<()> {
        self.check()?;
        let mut stamp = self
            .verified
            .lock()
            .map_err(|_| anyhow::anyhow!("ARGB verification unavailable"))?;
        ensure!(
            stamp.elapsed() < MAX_FRAME_LEASE,
            "ARGB verification expired"
        );
        *stamp = Instant::now();
        Ok(())
    }

    fn join(&mut self) -> Result<()> {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = self.task.take() {
            task.thread().unpark();
            task.join()
                .map_err(|_| anyhow::anyhow!("ARGB frame worker failed"))??;
        }
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for Animation {
    fn drop(&mut self) {
        if let Err(e) = self.join()
            && frame_debug(strips::USB)
        {
            eprintln!("[FRAME 0F1F] independent ARGB sender ended: {e:#}");
        }
    }
}

fn batch(
    pid: u16,
    p: &Ports,
    frame: &[u8],
    mut send: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    p.limits(pid)?;
    let (_, rows, max) = strips::spec(pid).context("Unknown lighting output")?;
    let stride = usize::from(max) * 3;
    ensure!(
        p.total() > 0 && frame.len() == usize::from(rows) * stride,
        "Invalid port frame"
    );
    let mut report = vec![0; if pid == strips::USB { 321 } else { 381 }];
    for i in 0..rows {
        // Unnumbered report. The final row latches even when that port is
        // physically empty. Always zero unused pixels before sending.
        report.fill(0);
        report[1..6].copy_from_slice(&[if i + 1 == rows { 132 } else { 4 }, i, i, 0, max - 1]);
        let start = usize::from(i) * stride;
        let length = usize::from(p.length(usize::from(i))) * 3;
        report[6..6 + length].copy_from_slice(&frame[start..start + length]);
        crate::link::start_shortcut_write(pid)?;
        require_management()?;
        send(&report)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn independent_argb_stop_joins_and_expired_lease_cannot_renew() {
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let finished = ended.clone();
        let task = thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                thread::park();
            }
            finished.store(true, Ordering::Release);
            Ok(())
        });
        let mut animation = Animation {
            stop,
            verified: Arc::new(Mutex::new(Instant::now() - MAX_FRAME_LEASE)),
            task: Some(task),
        };
        assert!(animation.renew().is_err());
        drop(animation);
        assert!(ended.load(Ordering::Acquire));
    }

    #[test]
    fn frame_stats_measure_completed_batches_and_send_time() {
        let mut stats = FrameStats::new();
        let t = Instant::now();
        stats.record(t, t + Duration::from_millis(5));
        stats.record(t + Duration::from_millis(40), t + Duration::from_millis(48));
        stats.record(
            t + Duration::from_millis(100),
            t + Duration::from_millis(110),
        );
        assert_eq!(stats.batches, 2);
        assert_eq!(stats.send_time, Duration::from_millis(18));
        assert_eq!(stats.max_send, Duration::from_millis(10));
        assert_eq!(stats.max_gap, Duration::from_millis(62));
    }
    #[test]
    fn a_canceled_dial_cannot_begin_an_argb_batch() -> Result<()> {
        let ports = Ports {
            physical: [1; 6],
            configured: [0; 6],
        };
        let mut sent = vec![];
        let mut show = || {
            batch(strips::USB, &ports, &[33; 6 * 80 * 3], |row| {
                sent.push(row[1]);
                Ok(())
            })
        };
        let result = crate::link::with_shortcut_write(strips::USB, || bail!("resumed"), &mut show);
        assert_eq!(result.unwrap_err().to_string(), "resumed");
        show()?;
        assert_eq!(sent, [4, 4, 4, 4, 4, 132]);
        Ok(())
    }

    #[test]
    fn opt_out_before_the_second_row_never_latches_the_batch() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let blocked = Arc::new(AtomicBool::new(false));
        let ports = Ports {
            physical: [1; 6],
            configured: [0; 6],
        };
        let mut sent = vec![];
        let result = with_management(&blocked, || {
            batch(strips::USB, &ports, &[33; 6 * 80 * 3], |row| {
                sent.push(row[1]);
                blocked.store(true, Ordering::Release);
                Ok(())
            })
        });
        assert!(result.is_err());
        assert_eq!(sent, [4]);
    }

    #[test]
    fn both_sizes_clear_spare_pixels_and_latch_with_the_last_row() -> Result<()> {
        let p = Ports {
            physical: [1, 8, 0, 0, 0, 0],
            configured: [0; 6],
        };
        for (pid, rows, limit, size) in [(strips::USB, 6, 80, 321), (strips::WIRELESS, 3, 120, 381)]
        {
            let mut output = vec![];
            let data = vec![33; rows * limit * 3];
            batch(pid, &p, &data, |x| {
                output.push(x.to_vec());
                Ok(())
            })?;
            assert_eq!(output.len(), rows);
            for (i, r) in output.iter().enumerate() {
                assert_eq!(r.len(), size);
                assert_eq!(
                    r[..6],
                    [
                        0,
                        if i + 1 == rows { 132 } else { 4 },
                        i as u8,
                        i as u8,
                        0,
                        limit as u8 - 1
                    ]
                );
                let n = usize::from(p.physical[i]) * 3;
                assert!(r[6..6 + n].iter().all(|&v| v == 33));
                assert!(r[6 + n..].iter().all(|&v| v == 0));
            }
            assert!(
                batch(pid, &p, &data[..data.len() - 3], |_| panic!(
                    "invalid batch"
                ))
                .is_err()
            );
        }
        Ok(())
    }
}

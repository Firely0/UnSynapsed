//! Read only on demand. A reviewed curve gets its own bounded request and
//! fresh measurement. The chart and optional menu share a separate reader
//! so a slow provider on the display path never delays a fan command.
use super::profile::{Sensor, Temperatures};
use crate::wake::Wake;
use anyhow::{Context, Result, ensure};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod history;
pub use history::{Figures, Provider, Summary, TemperatureHistory};
#[cfg(any(windows, target_os = "linux"))]
use history::{Probe, Sample};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
mod macos;
#[cfg(windows)]
mod windows;

/// Match one discrete NVIDIA display adapter, never a similarly named
/// HDMI audio function. There is no GPU detection in a simulated session.
pub(super) fn discrete_id() -> Option<u32> {
    if crate::TEST_SUPPORT {
        return None;
    }
    #[cfg(windows)]
    return windows::adapter(false).map(|(id, _)| id);
    #[cfg(target_os = "linux")]
    return linux::discrete_id(std::path::Path::new("/sys/bus/pci/devices"));
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}

const TIMEOUT: Duration = Duration::from_millis(1200);

pub(super) fn video_bios() -> Option<(u32, String)> {
    if crate::TEST_SUPPORT {
        return None;
    }
    #[cfg(windows)]
    return windows::video_bios();
    #[cfg(target_os = "linux")]
    return linux::video_bios(
        std::path::Path::new("/sys/bus/pci/devices"),
        std::path::Path::new("/proc/driver/nvidia/gpus"),
    );
    #[cfg(not(any(windows, target_os = "linux")))]
    None
}

fn for_curve(sensor: Sensor) -> Temperatures {
    if crate::TEST_SUPPORT {
        return Temperatures::default();
    }
    #[cfg(windows)]
    return windows::sample(sensor);
    #[cfg(target_os = "linux")]
    return linux::sample(sensor, std::path::Path::new("/sys/class/hwmon"));
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return macos::sample(sensor, false);
    #[cfg(not(any(
        windows,
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    {
        let _ = sensor;
        Temperatures::default()
    }
}

// One outstanding request per owner. Keep display samples and fan-control
// temperatures on distinct channels, even when both use the same provider.
struct Worker<T> {
    tx: mpsc::SyncSender<mpsc::Sender<(Instant, T)>>,
}
impl<T: Send + 'static> Worker<T> {
    fn start(wake: Option<Wake>, sample: impl Fn() -> T + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<mpsc::Sender<(Instant, T)>>(1);
        thread::Builder::new()
            .name(
                if wake.is_some() {
                    "cooling-display"
                } else {
                    "fan-sensors"
                }
                .into(),
            )
            .spawn(move || {
                // Release idle display readers (including any OS handles) even
                // when the window is hidden and there are no more UI frames.
                let next = || {
                    if wake.is_some() {
                        rx.recv_timeout(Duration::from_secs(10)).ok()
                    } else {
                        rx.recv().ok()
                    }
                };
                while let Some(send) = next() {
                    let value = sample();
                    if send.send((Instant::now(), value)).is_err() {
                        break;
                    }
                    if let Some(wake) = &wake {
                        wake.now();
                    }
                }
            })?;
        Ok(Self { tx })
    }
    fn request(&self) -> Result<mpsc::Receiver<(Instant, T)>> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .try_send(tx)
            .map_err(|_| anyhow::anyhow!("Temperature reader unavailable"))?;
        Ok(rx)
    }
}

pub(in crate::catalog) struct Reader {
    worker: Worker<Temperatures>,
    last: Option<(Temperatures, Instant)>,
}
impl Reader {
    pub fn new(sensor: Sensor) -> Result<Self> {
        Ok(Self {
            worker: Worker::start(None, move || for_curve(sensor))?,
            last: None,
        })
    }
    pub fn read(&mut self) -> Result<Temperatures> {
        let start = Instant::now();
        let (_, v) = self
            .worker
            .request()?
            .recv_timeout(TIMEOUT)
            .context("Temperature request timed out")?;
        self.accept(start, Instant::now(), v)
    }

    fn accept(&mut self, start: Instant, now: Instant, v: Temperatures) -> Result<Temperatures> {
        // A thread may resume late with the reply already in the channel.
        ensure!(
            now.duration_since(start) <= TIMEOUT,
            "Temperature request timed out"
        );
        // An external monitor can freeze on the last number without
        // disconnecting. A stationary reading eventually yields to Auto.
        if let Some((last, when)) = self.last
            && last == v
        {
            ensure!(
                now.duration_since(when) < Duration::from_secs(90),
                "Temperature readings stopped changing"
            );
        } else {
            self.last = Some((v, now));
        }
        Ok(v)
    }
}

#[cfg(any(
    windows,
    target_os = "linux",
    all(target_os = "macos", target_arch = "aarch64"),
    test
))]
fn deci(n: f64) -> Option<u16> {
    ((1.0..=125.).contains(&n)).then(|| (n * 10.).round() as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_cannot_use_a_late_or_frozen_reading() {
        let (tx, _) = mpsc::sync_channel(1);
        let value = Temperatures {
            cpu: Some(654),
            gpu: None,
        };
        let mut reader = Reader {
            worker: Worker { tx },
            last: None,
        };
        let first = Instant::now();
        let later = first + Duration::from_secs(91);
        assert_eq!(reader.accept(first, first, value).unwrap(), value);
        assert_eq!(
            reader
                .accept(first, first + TIMEOUT * 2, value)
                .unwrap_err()
                .to_string(),
            "Temperature request timed out"
        );
        assert_eq!(
            reader.accept(later, later, value).unwrap_err().to_string(),
            "Temperature readings stopped changing"
        );
        let fresh = Temperatures {
            cpu: Some(653),
            gpu: None,
        };
        assert_eq!(reader.accept(later, later, fresh).unwrap(), fresh);
    }
}

//! Observe the controller's own left bumper only while the stick wizard
//! is visible. Other controllers, keyboards and virtual pads cannot advance it.
use anyhow::Result;
#[cfg(not(target_os = "macos"))]
use anyhow::{Context, ensure};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Default)]
struct ListenerState {
    released: AtomicBool,
    error: Mutex<Option<String>>,
}
pub struct Listener(Arc<ListenerState>);
impl Listener {
    pub fn start(pid: u16) -> Result<Option<Self>> {
        if super::spec(pid).is_none() {
            return Ok(None);
        }
        if crate::TEST_SUPPORT {
            return Ok(None);
        }
        let state = Arc::new(ListenerState::default());
        let handle = Arc::downgrade(&state);
        std::thread::Builder::new()
            .name("Controller bumper".into())
            .spawn(crate::catalog::units::scoped(move || {
                if let Err(error) = watch(pid, handle.clone())
                    && let Some(state) = handle.upgrade()
                {
                    *state.error.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(format!("{error:#}"));
                }
            }))?;
        Ok(Some(Self(state)))
    }
    pub fn error(&self) -> Option<String> {
        self.0
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn released(&self) -> bool {
        self.0.released.swap(false, Ordering::AcqRel)
    }
}

fn decode(pid: u16, buf: &[u8]) -> Option<bool> {
    // Unnumbered PC-mode report. Some APIs retain its leading zero.
    let n = if matches!(pid, 0xa75 | 0xa7d) { 15 } else { 14 };
    let buf = if buf.len() == n + 1 && buf[0] == 0 {
        &buf[1..]
    } else {
        buf
    };
    (buf.len() == n).then(|| buf[10] & 16 != 0)
}
fn watch(pid: u16, handle: Weak<ListenerState>) -> Result<()> {
    #[cfg(not(target_os = "macos"))]
    let device = {
        let api = hidapi::HidApi::new()?;
        let mut candidates = api
            .device_list()
            .filter(|d| crate::catalog::units::hid(d))
            .filter(|d| {
                d.vendor_id() == 0x1532
                    && d.product_id() == pid
                    && matches!(d.bus_type(), hidapi::BusType::Usb)
                    && d.usage_page() == 1
                    && matches!(d.usage(), 4 | 5)
            });
        let input = candidates.next().context("No gamepad collection")?;
        ensure!(
            candidates.all(|d| cfg!(target_os = "linux") && d.path() == input.path()),
            "More than one gamepad"
        );
        crate::catalog::units::open_hid(input, &api)?
    };
    #[cfg(target_os = "macos")]
    let device = crate::mac::LocalInput::controller(pid)?;
    let mut data = [0; 256];
    let mut previous = None;
    while handle.strong_count() > 0 {
        #[cfg(not(target_os = "macos"))]
        let n = device.read_timeout(&mut data, 24)?;
        #[cfg(target_os = "macos")]
        let n = device.read(&mut data)?;
        if n == 0 {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        if let Some(down) = decode(pid, &data[..n]) {
            if previous == Some(true)
                && !down
                && let Some(value) = handle.upgrade()
            {
                value.released.store(true, Ordering::Release);
            }
            previous = Some(down);
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_window_and_native_report_lengths() {
        let mut input = [0_u8; 16];
        input[11] = 0x11;
        assert_eq!(decode(0xa74, &input[1..15]), Some(true));
        assert_eq!(decode(0xa74, &input[..15]), Some(true));
        assert_eq!(decode(0xa75, &input), Some(true));
        assert_eq!(decode(0xa74, &input), None);
        input[0] = 5;
        assert_eq!(decode(0xa75, &input), None);
    }
}

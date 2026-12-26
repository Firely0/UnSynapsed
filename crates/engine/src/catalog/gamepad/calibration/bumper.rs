//! Observe the controller's own left bumper only while the stick wizard
//! is visible. Other controllers, keyboards and virtual pads cannot advance it.
use crate::catalog::units::{Scope, Unit};
use anyhow::Result;
#[cfg(not(target_os = "macos"))]
use anyhow::{Context, ensure};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Event {
    #[default]
    Idle,
    Released,
    Unavailable,
}
pub struct Listener(Arc<Mutex<Event>>);
impl Listener {
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated() -> (Self, impl Fn() -> bool) {
        // Mirror the input thread's weak handle without opening a collection.
        let listener = Self(Arc::new(Mutex::new(Event::Idle)));
        let handle = Arc::downgrade(&listener.0);
        (listener, move || handle.strong_count() > 0)
    }

    pub fn start(unit: Unit) -> Result<Option<Self>> {
        if unit.bluetooth || super::spec(unit.pid).is_none() || crate::TEST_SUPPORT {
            return Ok(None);
        }
        let state = Arc::new(Mutex::new(Event::Idle));
        let handle = Arc::downgrade(&state);
        std::thread::Builder::new()
            .name("Controller bumper".into())
            .spawn(move || {
                if Scope::Device(unit)
                    .run(|| watch(unit.pid, handle.clone()))
                    .is_err()
                    && let Some(state) = handle.upgrade()
                {
                    *state.lock().unwrap_or_else(|e| e.into_inner()) = Event::Unavailable;
                }
            })?;
        Ok(Some(Self(state)))
    }
    pub fn poll(&self) -> Event {
        let mut event = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if *event == Event::Released {
            *event = Event::Idle;
            Event::Released
        } else {
            *event
        }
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
// Require a complete press and release since the wizard opened. A held
// button on entry or a gap in the input stream cannot advance a step.
fn released(previous: &mut Option<bool>, down: Option<bool>) -> bool {
    let released = *previous == Some(true) && down == Some(false);
    if previous.is_some() || down != Some(true) {
        *previous = down;
    }
    released
}

fn watch(pid: u16, handle: Weak<Mutex<Event>>) -> Result<()> {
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
        if released(&mut previous, decode(pid, &data[..n]))
            && let Some(value) = handle.upgrade()
        {
            *value.lock().unwrap_or_else(|e| e.into_inner()) = Event::Released;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bumper_needs_an_uninterrupted_press_and_release() {
        let mut previous = None;
        let reports = [
            Some(true),
            Some(false),
            Some(true),
            None,
            Some(false),
            Some(true),
            Some(true),
            Some(false),
            Some(false),
        ];
        let edges = reports.map(|down| released(&mut previous, down));
        assert_eq!(
            edges,
            [false, false, false, false, false, false, false, true, false]
        );
    }

    #[test]
    fn a_release_is_consumed_once_and_disconnect_supersedes_it() {
        let state = Arc::new(Mutex::new(Event::Released));
        let listener = Listener(state.clone());
        assert_eq!(listener.poll(), Event::Released);
        assert_eq!(listener.poll(), Event::Idle);
        *state.lock().unwrap() = Event::Released;
        *state.lock().unwrap() = Event::Unavailable;
        assert_eq!(listener.poll(), Event::Unavailable);
        assert_eq!(listener.poll(), Event::Unavailable);
    }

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

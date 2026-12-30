//! User-initiated snapshots from the system controller driver. No Sage
//! commands, calibration, device mode changes, grabbing or input replay.
use crate::catalog::{
    PRODUCTS,
    units::{self, Unit},
};
use std::{
    sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(super) mod windows;
#[cfg(windows)]
use windows::Controller;
#[cfg(target_os = "linux")]
pub(super) mod linux;
#[cfg(target_os = "macos")]
use crate::mac::gamepad::Controller;
#[cfg(target_os = "linux")]
use linux::Controller;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod hid;
#[cfg(any(test, target_os = "linux"))]
mod xpad;

/// Class drivers can own every interface. A USB arrival still identifies the controller.
pub(in crate::catalog) fn usb_candidate(pid: u16) -> bool {
    PRODUCTS
        .get(&pid)
        .is_some_and(|p| !p.bluetooth && matches!(p.family, "Gamepad" | "Arcade controller"))
}

/// The native driver must expose the same vendor, product and current arrival.
pub fn supported(pid: u16) -> bool {
    // Wolverine V2 Pro PC modes have USB identity evidence only (docs/controller-input.md).
    usb_candidate(pid) && !matches!(pid, 0x1010 | 0x1011)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    Changed,
    Access,
}

type Result<T> = std::result::Result<T, Failure>;

/// Only from the selected controller's semantic driver API or an exact
/// driver layout. Missing elements keep their original numbered readout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mapped {
    /// Left, right in -1..=1 with positive X to the right and positive Y up.
    pub sticks: Option<[[f32; 2]; 2]>,
    /// Left, right from released (0) to fully depressed (1).
    pub triggers: Option<[f32; 2]>,
    /// Up, down, left, right. Keep opposing button presses independent.
    pub dpad: Option<[bool; 4]>,
}

/// OS indices, independent of button legends and hardware assignment IDs.
/// Axes are normalized to 0..=1. Hats use 0 for center and 1..=8 clockwise
/// from up (Windows.Gaming.Input.GameControllerSwitchPosition).
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub buttons: Vec<bool>,
    pub axes: Vec<f32>,
    pub hats: Vec<u8>,
    pub mapped: Mapped,
}

impl Reading {
    pub(crate) fn empty(buttons: usize, axes: usize, hats: usize) -> Result<Self> {
        if buttons > 128 || axes > 32 || hats > 8 || buttons + axes + hats == 0 {
            return Err(Failure::Unavailable);
        }
        Ok(Self {
            buttons: vec![false; buttons],
            axes: vec![0.; axes],
            hats: vec![0; hats],
            mapped: Mapped::default(),
        })
    }
    fn checked(self) -> Result<Self> {
        if self.axes.iter().any(|x| !(0.0..=1.0).contains(x))
            || self.hats.iter().any(|&h| h > 8)
            || self
                .mapped
                .triggers
                .is_some_and(|v| v.iter().any(|x| !(0.0..=1.0).contains(x)))
            || self
                .mapped
                .sticks
                .is_some_and(|v| v.iter().flatten().any(|x| !(-1.0..=1.0).contains(x)))
        {
            return Err(Failure::Unavailable);
        }
        Ok(self)
    }
}

#[cfg(any(test, target_os = "linux", target_os = "macos"))]
pub(crate) fn normalize(value: i64, low: i64, high: i64) -> Result<f32> {
    if high <= low || !(low..=high).contains(&value) {
        return Err(Failure::Unavailable);
    }
    Ok(
        ((i128::from(value) - i128::from(low)) as f64 / (i128::from(high) - i128::from(low)) as f64)
            as f32,
    )
}

pub struct Session {
    pub unit: Unit,
    requests: SyncSender<()>,
    samples: Receiver<Result<Reading>>,
    pending: bool,
}

impl Session {
    #[cfg(any(test, feature = "test-support"))]
    pub fn simulated(unit: Unit, reading: Reading) -> Self {
        Self::spawn(unit, move || Ok(move || reading.clone().checked())).unwrap()
    }

    pub fn start(unit: Unit) -> Result<Self> {
        if crate::TEST_SUPPORT || unit.bluetooth || !supported(unit.pid) {
            return Err(Failure::Unavailable);
        }
        Self::spawn(unit, move || {
            current(unit)?;
            let mut device = Controller::open(unit)?;
            current(unit)?;
            let mut check = Instant::now();
            Ok(move || {
                if check.elapsed() >= Duration::from_millis(500) {
                    current(unit)?;
                    check = Instant::now();
                }
                device.read()?.checked()
            })
        })
    }

    fn spawn<F, Read>(unit: Unit, open: F) -> Result<Self>
    where
        F: FnOnce() -> Result<Read> + Send + 'static,
        Read: FnMut() -> Result<Reading>,
    {
        // A rendezvous has no queued polls to execute after closing the
        // card. Expire even if the desktop stops painting while minimized.
        let (requests, rx) = sync_channel(0);
        let (tx, samples) = sync_channel(1);
        std::thread::Builder::new()
            .name("Controller test".into())
            .spawn(units::scoped(move || {
                let timeout = Duration::from_secs(1);
                if rx.recv_timeout(timeout).is_err() {
                    return;
                }
                let mut read = match open() {
                    Ok(read) => read,
                    Err(e) => {
                        let _ = tx.try_send(Err(e));
                        return;
                    }
                };
                // Opening can take longer than the user spends on this
                // page. Recheck for teardown before reading any input.
                while !matches!(rx.try_recv(), Err(TryRecvError::Disconnected)) {
                    let result = read();
                    let stop = result.is_err();
                    if tx.try_send(result).is_err() || stop || rx.recv_timeout(timeout).is_err() {
                        break;
                    }
                }
            }))
            .map_err(|_| Failure::Unavailable)?;
        Ok(Self {
            unit,
            requests,
            samples,
            pending: false,
        })
    }

    /// Call only while the test is visible and the app has focus.
    pub fn poll(&mut self) -> Result<Option<Reading>> {
        let sample = match self.samples.try_recv() {
            Ok(r) => {
                self.pending = false;
                Some(r?)
            }
            Err(TryRecvError::Empty) if self.pending => return Ok(None),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => return Err(Failure::Changed),
        };
        match self.requests.try_send(()) {
            Ok(()) => self.pending = true,
            Err(TrySendError::Full(())) => (),
            Err(TrySendError::Disconnected(())) => return Err(Failure::Changed),
        }
        Ok(sample)
    }
}

fn current(unit: Unit) -> Result<()> {
    let selected = || units::unique_usb(unit.pid);
    // Windows.Gaming.Input exposes the product and its own app-specific
    // ID, not the USB container. Require a single physical candidate even
    // if two identical controllers have separate editors.
    #[cfg(windows)]
    let physical = units::Scope::Unfiltered.run(selected);
    #[cfg(not(windows))]
    let physical = selected();
    if physical.ok() == Some(unit) {
        Ok(())
    } else {
        Err(Failure::Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_ids_have_no_settings_or_vendor_protocol() {
        for pid in [
            0x0300, 0x0401, 0x0402, 0x0705, 0x0900, 0x0a00, 0x0a03, 0x0a14, 0x0a15, 0x0a29, 0x0a2e,
            0x1000, 0x1004, 0x1007, 0x1008, 0x100b, 0x100c, 0x1100,
        ] {
            let p = &PRODUCTS[&pid];
            assert!(supported(pid));
            assert!(!p.has_hardware() && !p.can_write() && p.controls.is_empty());
            assert_eq!(p.tabs(), ["Overview"]);
            assert!(p.controller_test_only());
            assert!(!p.can_assign());
            assert!(p.interface.is_none());
            assert!(p.separate_actions().is_empty());
            assert!(super::super::layout(pid).is_none());
            #[cfg(target_os = "linux")]
            assert!(units::access::commands(pid).is_none());
        }
        for pid in [0x0a43, 0x0a45, 0x1013, 0x1012, 0x1027] {
            assert!(supported(pid));
            assert!(!PRODUCTS[&pid].controller_test_only());
        }
        for pid in [0x1028, 0x1033, 0x0707, 0x1009, 0x100a, 0x022b, 0xffff] {
            assert!(!supported(pid));
        }
    }

    #[test]
    fn wolverine_v2_pro_pc_ids_do_not_inherit_the_ps5_input_test() {
        for (pid, model) in [(0x1010, 0x100b), (0x1011, 0x100c)] {
            let p = &PRODUCTS[&pid];
            assert_eq!(p.model, model);
            assert_eq!(p.variant, "Other");
            assert!(supported(model));
            assert!(!supported(pid));
            assert_eq!(p.support(), "Identification only");
            assert!(p.interface.is_none() && p.controls.is_empty());
            assert!(!p.has_controls() && !p.can_assign());
            assert!(p.separate_actions().is_empty());
            assert!(super::super::layout(pid).is_none());
        }
    }

    #[test]
    fn reject_empty_invalid_or_excessive_readings() {
        for (buttons, axes, hats) in [(0, 0, 0), (129, 0, 0), (1, 33, 0), (1, 1, usize::MAX)] {
            assert_eq!(
                Reading::empty(buttons, axes, hats),
                Err(Failure::Unavailable)
            );
        }
        let mut reading = Reading::empty(8, 1, 1).unwrap();
        reading.hats[0] = 9;
        assert!(reading.checked().is_err());
        let mut reading = Reading::empty(8, 1, 1).unwrap();
        reading.axes[0] = f32::NAN;
        assert!(reading.checked().is_err());
        let mut reading = Reading::empty(8, 6, 1).unwrap();
        reading.mapped.triggers = Some([0., f32::NAN]);
        assert!(reading.clone().checked().is_err());
        reading.mapped.triggers = Some([0., 1.]);
        reading.mapped.sticks = Some([[-1., 1.], [0., -1.1]]);
        assert!(reading.clone().checked().is_err());
        reading.mapped.sticks = Some([[-1., 1.], [0., -1.]]);
        assert!(reading.checked().is_ok());
        assert_eq!(normalize(0, -127, 127), Ok(0.5));
        assert_eq!(normalize(255, 0, 255), Ok(1.0));
        assert!(normalize(2, 2, 2).is_err());
        assert!(normalize(-1, 0, 255).is_err());
    }

    #[test]
    fn closing_during_controller_open_never_takes_the_first_sample() {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        let (release, wait) = channel();
        let (sample, sampled) = channel();
        let unit = Unit::new(0x0900, b"example", 1);
        let mut session = Session::spawn(unit, move || {
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(move || {
                sample.send(()).unwrap();
                Reading::empty(1, 0, 0)
            })
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while !session.pending {
            assert!(Instant::now() < deadline);
            session.poll().unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(session);
        release.send(()).unwrap();
        assert_eq!(
            sampled.recv_timeout(Duration::from_secs(3)),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn snapshots_are_demand_driven_and_stop_permanently_on_disconnect() {
        let unit = Unit::new(0x0900, b"example", 1);
        assert!(Session::start(unit).is_err()); // native path disabled in tests
        let (opened, ready) = std::sync::mpsc::channel();
        let mut session = Session::spawn(unit, move || {
            opened.send(()).unwrap();
            let mut n = 0;
            Ok(move || {
                n += 1;
                if n == 3 {
                    return Err(Failure::Changed);
                }
                Reading::empty(n, 0, 0)
            })
        })
        .unwrap();
        assert!(ready.try_recv().is_err());
        let end = Instant::now() + Duration::from_secs(3);
        let mut next = || loop {
            assert!(Instant::now() < end);
            match session.poll() {
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                Ok(Some(reading)) => break Ok(reading.buttons.len()),
                Err(e) => break Err(e),
            }
        };
        assert_eq!(next(), Ok(1));
        assert_eq!(next(), Ok(2));
        assert_eq!(next(), Err(Failure::Changed));
        assert_eq!(next(), Err(Failure::Changed));
    }
}

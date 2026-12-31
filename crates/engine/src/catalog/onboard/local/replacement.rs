//! The device mode and the input filter belong to the same test.
//! The filter is acquired first and released last, even on error.
use super::{Control, Listener, Result, Rule, Sample, Signal, Trigger, ensure, keypad};
use crate::input_mode::{Guard, Host, Mode};
use std::sync::atomic::Ordering;
use std::time::Instant;
mod diagonal;

#[cfg(any(windows, test))]
mod accessory;
#[cfg(test)]
#[path = "../../../../../../drivers/windows/policy.rs"]
mod policy;
#[cfg(any(windows, test))]
#[path = "../../../../../../drivers/windows/protocol.rs"]
mod protocol;
#[cfg(windows)]
pub(crate) use windows::check_desktop;
#[cfg(windows)]
pub(super) use windows::missing_wheel_filter;
#[cfg(windows)]
pub use windows::{WindowsSupport, windows_support};

#[cfg(any(not(windows), test))]
mod pad;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Capture as Wheel, Pad};
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::physical;
#[cfg(target_os = "linux")]
use linux::{Capture as Wheel, Pad};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::{Capture as Wheel, Pad};

// A relative packet can contain several detents. Bound a malformed
// delta just like the desktop pointer path, including i32::MIN.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn detents(delta: i32) -> impl ExactSizeIterator<Item = i8> {
    std::iter::repeat_n(delta.signum() as i8, delta.unsigned_abs().min(32) as usize)
}

#[test]
fn replacement_detents_preserve_sign_and_limit_extreme_reports() {
    for (delta, count) in [(-2, 2), (3, 3), (0, 0), (i32::MIN, 32), (i32::MAX, 32)] {
        assert_eq!(
            detents(delta).collect::<Vec<_>>(),
            vec![delta.signum() as i8; count]
        );
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Plan {
    /// Bit 0 is positive *raw* rotation, bit 1 negative. Some product
    /// layouts deliberately map negative rotation to Volume Up.
    directions: u8,
    reversed: bool,
    pub(super) media: bool,
}

impl Plan {
    pub(super) fn new(rules: &[Rule], selected: u32, state: &Control) -> Result<Self> {
        let pulses = state.pulses.load(Ordering::Acquire) & selected;
        let media = state.media.load(Ordering::Acquire) & selected;
        ensure!(
            selected != 0 && (pulses == selected && media == 0 || media == selected && pulses == 0),
            "The wheel reported more than one input type. Stop and test one control at a time."
        );
        let mut directions = 0;
        let mut reversed = None;
        let mut matched = 0;
        for (i, rule) in rules.iter().enumerate() {
            if selected & (1 << i) == 0 {
                continue;
            }
            let Trigger::Volume { up, increment } = rule.trigger else {
                anyhow::bail!("Only keyboard wheel rotations can be replaced")
            };
            let bit = if up { 1 } else { 2 };
            ensure!(
                directions & bit == 0 && reversed.is_none_or(|r| r == (up != increment)),
                "Conflicting wheel directions"
            );
            directions |= bit;
            reversed = Some(up != increment);
            matched |= 1 << i;
        }
        ensure!(matched == selected, "The wheel assignments changed");
        Ok(Self {
            directions,
            reversed: reversed.unwrap_or(false),
            media: media != 0,
        })
    }

    pub(super) fn takes(self, raw: i8) -> bool {
        matches!(raw, -1 | 1) && self.directions & (if raw > 0 { 1 } else { 2 }) != 0
    }

    /// This conversion is its own inverse. Native media usages are already
    /// logical volume directions and must not be reversed twice.
    pub(super) fn convert(self, step: i8) -> i8 {
        if self.reversed { -step } else { step }
    }
}

pub(super) fn wheel_mask(rules: &[Rule]) -> u32 {
    rules.iter().enumerate().fold(0, |bits, (i, rule)| {
        if matches!(rule.trigger, Trigger::Volume { .. }) {
            bits | 1 << i
        } else {
            bits
        }
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub(super) wheel: Option<Plan>,
    pub(super) mode: Option<Mode>,
    keypad_buttons: u32,
    pod: bool,
}
impl Selection {
    pub(super) fn new(rules: &[Rule], selected: u32, state: &Control, eight: bool) -> Result<Self> {
        ensure!(
            selected != 0 && selected.checked_shr(rules.len() as u32).unwrap_or_default() == 0,
            "The selected controls changed"
        );
        let wheels = selected & wheel_mask(rules);
        let mut special = false;
        let mut dynamic = false;
        let mut stick = false;
        let mut keypad_buttons = 0;
        let mut pod = false;
        let mut cooling = super::cooling::Buttons::default();
        for (i, rule) in rules.iter().enumerate() {
            if selected & (1 << i) != 0 {
                match rule.trigger {
                    Trigger::Special(_) => special = true,
                    // Private HID snapshots already contain key presses and
                    // releases. Never change the keyboard's device mode.
                    Trigger::Dynamic(_) => dynamic = true,
                    Trigger::Cooling(button) => cooling.add(button),
                    Trigger::Pod(_) => pod = true,
                    Trigger::Stick(_) => stick = true,
                    Trigger::Keypad(pos) => {
                        ensure!(pos <= keypad::DOWN, "Invalid keypad button");
                        keypad_buttons |= 1 << pos;
                    }
                    Trigger::Volume { .. } => (),
                }
            }
        }
        ensure!(
            !dynamic
                || rules
                    .iter()
                    .all(|r| matches!(r.trigger, Trigger::Dynamic(0x50..=0x59))),
            "Cannot mix Switchblade keys with other inputs"
        );
        ensure!(
            (!stick && keypad_buttons == 0) || (!special && wheels == 0),
            "Cannot mix keyboard and thumbstick inputs"
        );
        ensure!(
            !pod || (selected.count_ones() as usize == rules.len()
                && rules.iter().all(|r| matches!(r.trigger, Trigger::Pod(_)))),
            "Test all Control Pod gestures together"
        );
        let wheel = (wheels != 0)
            .then(|| Plan::new(rules, wheels, state))
            .transpose()?;
        // On Linux the isolated evdev node can handle consumer volume
        // directly. A keyboard mode change can reroute the native wheel.
        let media_wheel = wheel.is_some_and(|p| p.media) && !cfg!(target_os = "linux");
        let mode = if cooling.iter().next().is_some() {
            ensure!(
                !stick && keypad_buttons == 0 && !special && wheels == 0,
                "Cannot mix cooling pad buttons with other inputs"
            );
            Some(Mode::Cooling(cooling))
        } else if stick {
            Some(Mode::Stick { eight })
        } else if special || media_wheel {
            Some(Mode::Buttons {
                special,
                media_wheel,
            })
        } else {
            None
        };
        Ok(Self {
            wheel,
            mode,
            keypad_buttons,
            pod,
        })
    }
}

pub(super) struct Capture {
    mode: Option<Guard>,
    wheel: Option<Wheel>,
    pad: Option<Pad>,
    diagonal: Option<diagonal::Filter>,
}
impl Capture {
    pub(super) fn open(
        pid: u16,
        selection: Selection,
        listener: &mut Listener,
        host: &Host,
    ) -> Result<Self> {
        if selection.pod {
            ensure!(
                pid == super::pod::PID
                    && selection.mode.is_none()
                    && selection.wheel.is_none()
                    && selection.keypad_buttons == 0,
                "Invalid Control Pod input selection"
            );
            return Ok(Self {
                mode: Some(host.enter(pid, Mode::Pod(listener.pod_container()?))?),
                wheel: None,
                pad: None,
                diagonal: None,
            });
        }
        if keypad::supported(pid) {
            if selection.wheel.is_none() {
                let stick = match selection.mode {
                    Some(Mode::Stick { eight }) => Some(eight),
                    None => None,
                    _ => anyhow::bail!("Unsupported keypad mode"),
                };
                let plan = keypad::Plan {
                    pid,
                    buttons: selection.keypad_buttons,
                    stick,
                };
                ensure!(plan.valid_for(pid), "Choose a supported keypad control");
                return Ok(Self {
                    mode: None,
                    wheel: None,
                    pad: Some(Pad::open(pid, plan)?),
                    diagonal: (stick == Some(true)).then(diagonal::Filter::default),
                });
            }
            anyhow::bail!("Unsupported keypad selection")
        }
        ensure!(
            selection.keypad_buttons == 0,
            "Wrong device for keypad controls"
        );
        let wheel = selection
            .wheel
            .map(|plan| Wheel::open(pid, plan, listener))
            .transpose()?;
        let mode = selection
            .mode
            .map(|target| host.enter(pid, target))
            .transpose()?;
        Ok(Self {
            mode,
            wheel,
            pad: None,
            diagonal: None,
        })
    }

    /// The caller already owns the capture, so even a failed mode change
    /// will go through explicit, checked filter cleanup.
    #[cfg(windows)]
    pub(super) fn route_keypad(&mut self, host: &Host) -> Result<()> {
        if let Some(pad) = &self.pad {
            pad.route_keys(host, &mut self.mode)?;
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        let mode = self.mode.as_mut().map(Guard::finish).transpose();
        #[cfg(windows)]
        if let Err(e) = self
            .pad
            .take()
            .map_or(Ok(()), Pad::finish)
            .and(self.wheel.take().map_or(Ok(()), Wheel::finish))
        {
            return match mode {
                Err(other) => Err(e.context(format!("Device mode restoration failed. {other:#}"))),
                Ok(_) => Err(e),
            };
        }
        mode.map(drop)
    }

    pub(super) fn check(&self, sample: Sample<'_>) -> Result<()> {
        if let Some(wheel) = &self.wheel {
            wheel.check(sample)?;
        }
        Ok(())
    }

    pub(super) fn verify(&self) -> Result<()> {
        if let Some(mode) = &self.mode {
            mode.check()?;
        }
        Ok(())
    }

    pub(super) fn discard_pending(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(wheel) = &mut self.wheel {
            wheel.discard_pending();
        }
        if let Some(filter) = &mut self.diagonal {
            filter.reset();
        }
    }

    pub(super) fn drain(
        &mut self,
        mut send: impl FnMut(Signal, Sample<'static>) -> Result<()>,
    ) -> Result<()> {
        if let Some(wheel) = &mut self.wheel {
            wheel.drain(|step| send(Signal::Replaced, Sample::Pulse(step)))?;
        }
        if let Some(pad) = &mut self.pad {
            if let Some(filter) = &mut self.diagonal {
                pad.drain(|kind, sample| filter.dispatch(Instant::now(), kind, sample, &mut send))?;
                filter.flush(Instant::now(), &mut send)?;
            } else {
                pad.drain(send)?;
            }
        }
        Ok(())
    }
}

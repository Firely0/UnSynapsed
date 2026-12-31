//! Never guess an XInput index or leave a sustained vibration command.
//! Only timed WGI feedback on the original wired controller is eligible.
//! <https://learn.microsoft.com/uwp/api/windows.gaming.input.rawgamecontroller.simplehapticscontrollers>
//! <https://learn.microsoft.com/uwp/api/windows.devices.haptics.simplehapticscontroller.sendhapticfeedbackforduration>
use super::{CHANGED, Driver, EXPIRED, LENGTH_MS, Strength, UNAVAILABLE, Unit};
use crate::catalog::{gamepad::input::windows::find, winrt::Runtime};
use ::windows::{
    Devices::Haptics::{
        KnownSimpleHapticsControllerWaveforms as Wave, SimpleHapticsController,
        SimpleHapticsControllerFeedback,
    },
    Foundation::TimeSpan,
    Gaming::Input::{Gamepad, RawGameController},
    core::HSTRING,
};
use anyhow::{Context, Result, anyhow, ensure};
use std::time::{Duration, Instant};

struct Motor {
    controller: SimpleHapticsController,
    feedback: SimpleHapticsControllerFeedback,
    id: HSTRING,
    sent: Option<Instant>,
}
struct Output {
    unit: Unit,
    id: HSTRING,
    motors: Vec<Motor>,
    strength: Strength,
    _runtime: Runtime,
}

fn wired(unit: Unit) -> Result<(RawGameController, HSTRING)> {
    let raw = find(unit).map_err(|_| anyhow!(CHANGED))?;
    let id = raw.NonRoamableId()?;
    let pad = Gamepad::FromGameController(&raw)?;
    ensure!(
        !id.is_empty()
            && !raw.IsWireless()?
            && !pad.IsWireless()?
            && RawGameController::FromGameController(&pad)?.NonRoamableId()? == id,
        CHANGED
    );
    let v = pad.Vibration()?;
    ensure!(
        [v.LeftMotor, v.RightMotor, v.LeftTrigger, v.RightTrigger] == [0.; 4],
        UNAVAILABLE
    );
    Ok((raw, id))
}
fn capable(controller: &SimpleHapticsController) -> Result<()> {
    ensure!(
        controller.IsIntensitySupported()? && controller.IsPlayDurationSupported()?,
        UNAVAILABLE
    );
    Ok(())
}

pub(super) fn open(unit: Unit, strength: Strength) -> Result<Box<dyn Driver>> {
    discover(unit, strength).map_err(|_| anyhow!(UNAVAILABLE))
}
fn discover(unit: Unit, strength: Strength) -> Result<Box<dyn Driver>> {
    let runtime = Runtime::enter()?;
    let (raw, id) = wired(unit)?;
    let controllers = raw.SimpleHapticsControllers()?;
    let count = controllers.Size()?;
    ensure!((1..=4).contains(&count), UNAVAILABLE);
    let rumble = Wave::RumbleContinuous()?;
    let mut motors = Vec::<Motor>::new();
    for i in 0..count {
        let controller = controllers.GetAt(i)?;
        capable(&controller)?;
        let id = controller.Id()?;
        ensure!(
            !id.is_empty() && motors.iter().all(|m| m.id != id),
            UNAVAILABLE
        );
        let supported = controller.SupportedFeedback()?;
        let entries = supported.Size()?;
        ensure!((1..=64).contains(&entries), UNAVAILABLE);
        let mut found = None;
        for k in 0..entries {
            let f = supported.GetAt(k)?;
            if f.Waveform()? == rumble {
                ensure!(found.replace(f).is_none(), UNAVAILABLE);
            }
        }
        motors.push(Motor {
            controller,
            id,
            feedback: found.context(UNAVAILABLE)?,
            sent: None,
        });
    }
    Ok(Box::new(Output {
        unit,
        id,
        motors,
        strength,
        _runtime: runtime,
    }))
}

fn parameters(strength: Strength) -> (f64, TimeSpan) {
    (
        f64::from(strength.percent()) / 100.,
        TimeSpan {
            Duration: i64::from(LENGTH_MS) * 10_000,
        },
    )
}
impl Output {
    fn send(&mut self, allowed: &dyn Fn() -> bool) -> Result<()> {
        let (raw, id) = wired(self.unit)?;
        ensure!(id == self.id, CHANGED);
        let controllers = raw.SimpleHapticsControllers()?;
        ensure!(controllers.Size()? as usize == self.motors.len(), CHANGED);
        for (i, motor) in self.motors.iter().enumerate() {
            let current = controllers.GetAt(i as u32)?;
            ensure!(
                current.Id()? == motor.id && current == motor.controller,
                CHANGED
            );
            capable(&current)?;
        }
        let (intensity, duration) = parameters(self.strength);
        for motor in &mut self.motors {
            ensure!(allowed(), EXPIRED);
            motor.sent = Some(Instant::now());
            motor
                .controller
                .SendHapticFeedbackForDuration(&motor.feedback, intensity, duration)?;
        }
        Ok(())
    }
}

impl Driver for Output {
    fn pulse(&mut self, allowed: &dyn Fn() -> bool) -> Result<()> {
        self.send(allowed).map_err(|_| anyhow!(UNAVAILABLE))
    }
    fn stop(&mut self) -> Result<()> {
        // Don't interrupt feedback from another client after the OS
        // duration has expired. Stop only our in-flight timed pulse.
        let mut stopped = true;
        for motor in &mut self.motors {
            if motor
                .sent
                .take()
                .is_some_and(|sent| sent.elapsed() < Duration::from_millis(u64::from(LENGTH_MS)))
            {
                stopped &= motor.controller.StopFeedback().is_ok();
            }
        }
        ensure!(stopped, UNAVAILABLE);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_timed_feedback_never_uses_full_strength_or_unbounded_time() {
        for (strength, n) in Strength::ALL.into_iter().zip([0.05, 0.1, 0.15]) {
            let (intensity, duration) = parameters(strength);
            assert_eq!(intensity, n);
            assert_eq!(duration.Duration, 650_000);
        }
    }
}

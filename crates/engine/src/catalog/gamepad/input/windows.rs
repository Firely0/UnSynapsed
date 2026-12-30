//! Read Windows.Gaming.Input snapshots without guessing an XInput slot.
//! <https://learn.microsoft.com/windows/uwp/gaming/raw-game-controller>
use super::{Failure, Mapped, Reading, Result, Unit};
use crate::catalog::winrt::Runtime;
use ::windows::{
    Gaming::Input::{
        ArcadeStick, ArcadeStickButtons, GameControllerSwitchPosition, Gamepad, GamepadButtons,
        GamepadReading, RawGameController,
    },
    core::{Error, HSTRING},
};

fn unavailable(e: Error) -> Failure {
    if e.code() == ::windows::Win32::Foundation::E_ACCESSDENIED {
        Failure::Access
    } else {
        Failure::Unavailable
    }
}

// NonRoamableId pins the WGI controller after the initial unique match.
// It isn't a USB path. Never select an arbitrary entry when two match.
pub(in crate::catalog::gamepad) fn find(unit: Unit) -> Result<RawGameController> {
    let list = RawGameController::RawGameControllers().map_err(unavailable)?;
    let mut selected = None;
    for i in 0..list.Size().map_err(unavailable)? {
        let device = list.GetAt(i).map_err(unavailable)?;
        if device.HardwareVendorId().map_err(unavailable)? != 0x1532
            || device.HardwareProductId().map_err(unavailable)? != unit.pid
        {
            continue;
        }
        // The Serval can also report 0900 on Bluetooth. A connected
        // receiver for a newer product can legitimately report wireless.
        if matches!(unit.pid, 0x0900 | 0x0705) && device.IsWireless().map_err(unavailable)? {
            continue;
        }
        if selected.replace(device).is_some() {
            return Err(Failure::Unavailable);
        }
    }
    selected.ok_or(Failure::Unavailable)
}

pub(super) struct Controller {
    unit: Unit,
    id: HSTRING,
    _runtime: Runtime,
}

impl Controller {
    pub(super) fn open(unit: Unit) -> Result<Self> {
        let runtime = Runtime::enter().map_err(|_| Failure::Unavailable)?;
        let id = find(unit)?.NonRoamableId().map_err(unavailable)?;
        if id.is_empty() {
            return Err(Failure::Unavailable);
        }
        Ok(Self {
            unit,
            id,
            _runtime: runtime,
        })
    }

    pub(super) fn read(&mut self) -> Result<Reading> {
        let device = find(self.unit).map_err(|_| Failure::Changed)?;
        if device.NonRoamableId().map_err(unavailable)? != self.id {
            return Err(Failure::Changed);
        }
        let mut result = Reading::empty(
            device.ButtonCount().map_err(unavailable)? as usize,
            device.AxisCount().map_err(unavailable)? as usize,
            device.SwitchCount().map_err(unavailable)? as usize,
        )?;
        let mut axes = vec![0.0; result.axes.len()];
        let mut hats = vec![GameControllerSwitchPosition::Center; result.hats.len()];
        device
            .GetCurrentReading(&mut result.buttons, &mut hats, &mut axes)
            .map_err(unavailable)?;
        for (dest, raw) in result.axes.iter_mut().zip(axes) {
            *dest = raw as f32;
        }
        for (dest, raw) in result.hats.iter_mut().zip(hats) {
            *dest = u8::try_from(raw.0).map_err(|_| Failure::Unavailable)?;
        }
        result.mapped = mapped(self.unit.pid, &device, &self.id)?;
        Ok(result)
    }
}

// WGI provides its own normalized fields. Never associate them with
// RawGameController axis numbers, a controller list index or an XInput slot.
// <https://learn.microsoft.com/windows/uwp/gaming/gamepad-and-vibration>
// <https://learn.microsoft.com/uwp/api/windows.gaming.input.arcadestickbuttons>
fn mapped(pid: u16, raw: &RawGameController, id: &HSTRING) -> Result<Mapped> {
    let Some(layout) = super::super::layout(pid) else {
        return Ok(Mapped::default());
    };
    let check = |back: RawGameController| {
        if back.NonRoamableId().map_err(unavailable)? == *id
            && back.HardwareVendorId().map_err(unavailable)? == 0x1532
            && back.HardwareProductId().map_err(unavailable)? == pid
        {
            Ok(())
        } else {
            Err(Failure::Changed)
        }
    };
    if layout.model == 0x1013
        && let Ok(stick) = ArcadeStick::FromGameController(raw)
    {
        check(RawGameController::FromGameController(&stick).map_err(unavailable)?)?;
        let state = stick.GetCurrentReading().map_err(unavailable)?;
        return Ok(Mapped {
            dpad: Some(arcade(state.Buttons)),
            ..Default::default()
        });
    }
    let Ok(pad) = Gamepad::FromGameController(raw) else {
        return Ok(Mapped::default());
    };
    check(RawGameController::FromGameController(&pad).map_err(unavailable)?)?;
    Ok(standard(
        layout,
        pad.GetCurrentReading().map_err(unavailable)?,
    ))
}

fn arcade(buttons: ArcadeStickButtons) -> [bool; 4] {
    use ArcadeStickButtons as B;
    [B::StickUp, B::StickDown, B::StickLeft, B::StickRight].map(|b| buttons.contains(b))
}

fn standard(layout: super::super::Layout, reading: GamepadReading) -> Mapped {
    use GamepadButtons as B;
    let dpad = [B::DPadUp, B::DPadDown, B::DPadLeft, B::DPadRight]
        .map(|key| reading.Buttons.contains(key));
    Mapped {
        sticks: (layout.model != 0x1013).then_some([
            [
                reading.LeftThumbstickX as f32,
                reading.LeftThumbstickY as f32,
            ],
            [
                reading.RightThumbstickX as f32,
                reading.RightThumbstickY as f32,
            ],
        ]),
        triggers: layout
            .has_triggers()
            .then_some([reading.LeftTrigger as f32, reading.RightTrigger as f32]),
        dpad: Some(dpad),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::gamepad::layout;
    #[test]
    fn wgi_uses_named_controls_and_preserves_simultaneous_directions() {
        let reading = GamepadReading {
            LeftTrigger: 0.5,
            RightTrigger: 1.,
            LeftThumbstickX: -0.5,
            LeftThumbstickY: 0.25,
            RightThumbstickX: 0.75,
            RightThumbstickY: -1.,
            Buttons: GamepadButtons::DPadLeft
                | GamepadButtons::DPadDown
                | GamepadButtons::DPadRight
                | GamepadButtons::X,
            ..Default::default()
        };
        for pid in [
            0xa45, 0xa4c, 0xa57, 0xa59, 0xa5a, 0xa74, 0xa75, 0xa78, 0xa79, 0xa7c, 0xa7d, 0x1025,
            0x1027, 0x1030, 0x1032,
        ] {
            let sample = standard(layout(pid).unwrap(), reading);
            // The V3 Tournament Edition 8K exposes stick settings only.
            assert_eq!(sample.triggers, (pid != 0xa5a).then_some([0.5, 1.]));
            assert_eq!(sample.sticks, Some([[-0.5, 0.25], [0.75, -1.]]));
            assert_eq!(sample.dpad, Some([false, true, true, true]));
        }
        let kitsune = standard(layout(0x1013).unwrap(), reading);
        assert!(kitsune.dpad.is_some() && kitsune.sticks.is_none() && kitsune.triggers.is_none());
        assert_eq!(
            arcade(ArcadeStickButtons::StickRight | ArcadeStickButtons::StickUp),
            [true, false, false, true]
        );
    }
}

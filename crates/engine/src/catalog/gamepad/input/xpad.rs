//! Linux reports the D-pad either as buttons or as a hat. Only use Z / RZ
//! as trigger pressure when the selected USB interface is bound to xpad
//! and all six axes match its driver layout. Generic HID devices can use
//! the same codes for different controls.
//! <https://docs.kernel.org/input/gamepad.html>
//! <https://github.com/torvalds/linux/blob/master/drivers/input/joystick/xpad.c>
use super::{Mapped, Reading};

pub(super) fn mapped(
    pid: u16,
    xpad: bool,
    axes: &[(u8, i32, i32)],
    hats: &[u8],
    buttons: &[usize],
    reading: &Reading,
) -> Mapped {
    let Some(layout) = super::super::layout(pid) else {
        return Mapped::default();
    };
    if axes.len() != reading.axes.len()
        || buttons.len() != reading.buttons.len()
        || hats.len() != reading.hats.len()
    {
        return Mapped::default();
    }
    let mut out = Mapped::default();
    // BTN_DPAD_UP, DOWN, LEFT, RIGHT are semantic button codes. A lone
    // hat on a named xpad interface is ABS_HAT0X/Y normalized by evdev.
    let directions = [0x220, 0x221, 0x222, 0x223].map(|key| buttons.iter().position(|&b| b == key));
    if let [Some(up), Some(down), Some(left), Some(right)] = directions {
        out.dpad = Some([up, down, left, right].map(|i| reading.buttons[i]));
    } else if xpad && hats == [16] && directions.iter().all(Option::is_none) {
        let h = reading.hats[0];
        out.dpad = Some([
            matches!(h, 8 | 1 | 2),
            matches!(h, 4..=6),
            matches!(h, 6..=8),
            matches!(h, 2..=4),
        ]);
    }
    if !xpad || layout.model == 0x1013 {
        return out;
    }
    // ABS_X, Y, Z, RX, RY, RZ, sorted by code at open. Trigger max
    // is 255 on Xbox 360 and 1023 on Xbox One class controllers.
    let &[
        (0, -32768, 32767),
        (1, -32768, 32767),
        (2, 0, lt @ (255 | 1023)),
        (3, -32768, 32767),
        (4, -32768, 32767),
        (5, 0, rt),
    ] = axes
    else {
        return out;
    };
    if lt == rt {
        let [lx, ly, left, rx, ry, right] = reading.axes[..] else {
            return out;
        };
        out.sticks = Some([[lx * 2. - 1., 1. - ly * 2.], [rx * 2. - 1., 1. - ry * 2.]]);
        out.triggers = layout.has_triggers().then_some([left, right]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpad_requires_the_driver_codes_and_complete_axis_ranges() {
        let mut r = Reading::empty(1, 6, 1).unwrap();
        r.axes = vec![0., 1., 0.25, 0.5, 0.75, 0.875];
        r.hats[0] = 8;
        for max in [255, 1023] {
            let axes = [
                (0, -32768, 32767),
                (1, -32768, 32767),
                (2, 0, max),
                (3, -32768, 32767),
                (4, -32768, 32767),
                (5, 0, max),
            ];
            let map = |pid, driver, ranges: &[_]| mapped(pid, driver, ranges, &[16], &[0x130], &r);
            for pid in [0xa4c, 0xa57, 0xa59, 0xa75, 0xa78, 0x1025, 0x1032] {
                let m = map(pid, true, &axes);
                assert_eq!(m.sticks, Some([[-1., -1.], [0., -0.5]]));
                assert_eq!(m.triggers, Some([0.25, 0.875]));
                assert_eq!(m.dpad, Some([true, false, true, false]));
            }
            assert_eq!(map(0xa57, false, &axes), Mapped::default());
            assert_eq!(map(0xa43, true, &axes), Mapped::default());
            assert!(map(0x1013, true, &axes).sticks.is_none());
            let te = map(0xa5a, true, &axes);
            assert!(te.sticks.is_some() && te.triggers.is_none());
            assert!(map(0xa57, true, &axes[..5]).triggers.is_none());
            let mut changed = axes;
            changed[2].2 = 4095;
            assert!(map(0xa57, true, &changed).triggers.is_none());
            changed = axes;
            changed.swap(3, 4);
            assert!(map(0xa57, true, &changed).sticks.is_none());
        }
    }

    #[test]
    fn named_dpad_keys_require_all_directions_and_keep_opposing_inputs() {
        let mut r = Reading::empty(5, 0, 0).unwrap();
        r.buttons = vec![false, true, true, false, true];
        let map = |buttons: &[usize]| mapped(0x1013, false, &[], &[], buttons, &r).dpad;
        assert_eq!(
            map(&[0x130, 0x220, 0x221, 0x222, 0x223]),
            Some([true, true, false, true])
        );
        assert_eq!(map(&[0x130, 0x220, 0x221, 0x222, 0x224]), None);
    }
}

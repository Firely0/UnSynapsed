//! Decide what a single channel can do after the session and availability
//! checks. The editor still validates all selected channels before dispatch.
use super::{Mode, PAD, Program, Reading, dashboard};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChannelAction {
    Local,
    Apply,
    OfferSaved(Reading),
    Review { open: bool },
}

pub(super) fn channel(
    pid: u16,
    current: Option<Reading>,
    base: &Program,
    program: &Program,
    activated: bool,
) -> ChannelAction {
    let Some(current) = current.filter(|v| v.allows(program.mode) && program.mode != Mode::Curve)
    else {
        // The review row also holds warnings and the connected-fans button.
        return ChannelAction::Review { open: false };
    };
    let target = current.target(program, None).ok();
    // Filling an absent speed is a local edit. A separate click can apply it
    // once it has been saved and compared with the live target.
    let filling =
        pid == PAD && program.mode == Mode::Fixed && base.unset[usize::from(program.fixed)];
    let requested = activated
        && !filling
        && target
            .is_some_and(|next| (pid == PAD && program.mode == Mode::Off) || !current.same(next));

    if pid != PAD || !matches!(current, Reading::Pad { .. } | Reading::PadTargets { .. }) {
        return ChannelAction::Review { open: requested };
    }
    // A click can reassert either selector on a dual-target pad. Simply
    // opening the editor should offer only a setting that differs.
    if requested {
        ChannelAction::Apply
    } else if let Some(target) = target.filter(|next| !dashboard::reported(current, *next)) {
        ChannelAction::OfferSaved(target)
    } else {
        ChannelAction::Local
    }
}

#[cfg(test)]
mod tests {
    use super::{ChannelAction::*, *};
    use crate::catalog::vent::{CORE, PWM};

    const FIXED: Reading = Reading::Pad {
        software: true,
        mode: 1,
        step: 44,
    };
    const OFF: Reading = Reading::Pad {
        software: false,
        mode: 6,
        step: 0,
    };

    #[test]
    fn the_live_controller_and_the_gesture_determine_the_action() {
        let dual = Reading::PadTargets {
            firmware: [0, 32],
            software: [1, 44],
        };
        let unknown = Reading::PadUnknown([9, 9, 0]);
        let pwm = Reading::Pwm {
            port: 1,
            mode: 5,
            duty: 60,
        };
        let enclosure = |rpm| Reading::Core {
            manual: true,
            low: 1000,
            high: 3000,
            rpm,
        };
        for (pid, current, mode, activated, expected) in [
            (PAD, FIXED, Mode::Fixed, true, Local),
            (PAD, FIXED, Mode::Auto, true, Apply),
            (PAD, OFF, Mode::Off, true, Apply),
            (PAD, OFF, Mode::Fixed, true, Apply),
            (PAD, OFF, Mode::Fixed, false, OfferSaved(FIXED)),
            (PAD, dual, Mode::Fixed, false, Local),
            (PAD, dual, Mode::Fixed, true, Apply),
            (PAD, unknown, Mode::Off, true, Review { open: true }),
            (PAD, FIXED, Mode::Curve, true, Review { open: false }),
            (PWM, pwm, Mode::Fixed, true, Review { open: true }),
            (
                CORE,
                enclosure(1200),
                Mode::Auto,
                true,
                Review { open: true },
            ),
            (
                CORE,
                enclosure(800),
                Mode::Auto,
                true,
                Review { open: false },
            ),
        ] {
            let base = current.initial(pid);
            let program = Program {
                mode,
                ..base.clone()
            };
            assert_eq!(
                channel(pid, Some(current), &base, &program, activated),
                expected,
                "{current:?} {mode:?} {activated}"
            );
        }
    }

    #[test]
    fn filling_a_missing_speed_or_losing_readback_cannot_send_the_edit() {
        let program = FIXED.initial(PAD);
        let mut base = program.clone();
        base.unset[1] = true;
        base.levels[1] = 0;
        assert_eq!(
            channel(PAD, Some(OFF), &base, &program, true),
            OfferSaved(FIXED)
        );
        assert_eq!(channel(PAD, Some(OFF), &base, &base, true), Local);
        assert_eq!(
            channel(PAD, None, &base, &program, true),
            Review { open: false }
        );
    }
}

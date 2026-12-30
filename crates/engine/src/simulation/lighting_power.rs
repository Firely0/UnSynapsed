//! Inject changes between acknowledged live reports. No host sleep or
//! display APIs participate in these tests.
use super::*;
use crate::lighting::{Lighting, PowerEvent, SleepCheck};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    BeforeFirstZone,
    BetweenZones,
    BeforeMask,
    AfterMask,
    AfterRestore,
    NewChild,
    MoveChild,
    ReuseBank,
    MissingHeader,
    ChargeReload,
    ReloadAfterLostReply,
    ReloadAgain,
    ReloadAndSwitch,
    CoalescedWake,
    CoalescedSwitch,
    ColorBeforeMask,
    ColorBeforeRestore,
    NewEffect,
    NewLevel,
    LostReceipt,
    WakeAndSleepAgain,
}

#[derive(Default)]
struct State {
    active: bool,
    waking: bool,
    changed: bool,
    masked: bool,
    restored: bool,
    zero_sent: bool,
    writes: Vec<(u8, u8, u8)>,
}

struct ResultLog {
    writes: Vec<(u8, u8, u8)>,
    check: Option<SleepCheck>,
    raw: u8,
}

fn simulate(change: Change) -> Result<ResultLog> {
    use Change::*;
    let state = Rc::new(RefCell::new(State::default()));
    let seen = state.clone();
    let blue = Light {
        effect: 1,
        rgb: [2, 8, 252],
        ..Default::default()
    };
    let mut initial = Some(crate::device::effect_data(0, 4, blue));
    let mut l = intercept(move |dev, d| {
        let mut s = seen.borrow_mut();
        if let Some(light) = initial.take() {
            dev.values.insert((MOUSE, 15, 2, vec![0, 4]), light);
        }
        if change == MoveChild {
            dev.slots = Some(if s.changed {
                [2, 0, 255, 255, 1, 0, DONGLE as u8]
            } else {
                [2, 1, 0, DONGLE as u8, 0, 255, 255]
            });
        }
        if change == NewChild && s.changed {
            dev.paired = 0x00a8;
        }
        if matches!(change, CoalescedWake | CoalescedSwitch) && s.waking && !s.changed {
            s.changed = true;
            dev.values
                .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, 100]);
        }
        dev.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb) => dev.reply = response(d, &[1]),
            (7, 0x84) => dev.reply = response(d, &[0, 1]),
            (5, 0x84) => {
                let named = matches!(change, ReuseBank | MissingHeader)
                    || (s.changed
                        && matches!(
                            change,
                            BeforeFirstZone
                                | BetweenZones
                                | BeforeMask
                                | AfterMask
                                | AfterRestore
                                | ReloadAndSwitch
                                | CoalescedSwitch
                        ));
                dev.reply = response(d, &[if named { 2 } else { 1 }]);
            }
            (5, 0x88) => {
                if change == MissingHeader && !s.active {
                    bail!("Header temporarily unavailable");
                }
                let key = Slot {
                    id: 2,
                    label: "Work".into(),
                    identity: Some([if s.changed { 8 } else { 4 }; 16]),
                };
                dev.reply = response(d, &header_page(d, &key));
            }
            (15, 0x84) if s.active && d[9] == 4 => match change {
                BeforeFirstZone | NewChild | MoveChild => s.changed = true,
                ChargeReload | ReloadAfterLostReply | ReloadAgain | ReloadAndSwitch
                    if s.zero_sent && !s.changed =>
                {
                    // The zero acknowledgement is in flight.
                    assert_eq!(dev.reply[10], 0);
                    s.changed = true;
                    dev.values
                        .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, 100]);
                }
                LostReceipt if s.changed => bail!("No final brightness reading"),
                _ => {}
            },
            (15, 0x82) if s.active => match change {
                BeforeMask => s.changed = true,
                AfterMask | LostReceipt if s.masked => s.changed = true,
                ColorBeforeMask | ColorBeforeRestore | AfterRestore | NewEffect | NewLevel
                    if s.restored
                        || change == ColorBeforeMask
                        || s.waking && change == ColorBeforeRestore =>
                {
                    // The readback in flight belongs to this rule, but
                    // the next reading may belong to someone else.
                    s.changed = true;
                    if matches!(change, ColorBeforeMask | ColorBeforeRestore | NewEffect) {
                        let other = Light {
                            rgb: [20, 30, 40],
                            ..blue
                        };
                        dev.values.insert(
                            (MOUSE, 15, 2, vec![0, 4]),
                            crate::device::effect_data(0, 4, other),
                        );
                    } else if change == NewLevel {
                        dev.values
                            .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, 77]);
                    }
                }
                _ => {}
            },
            (15, 4 | 2) => {
                assert!(!s.changed, "Unexpected write after {change:?}");
                assert_eq!((d[1], d[8]), (MOUSE, 0));
                s.writes.push((d[7], d[9], d[10]));
                if d[7] == 4 && d[10] == 0 {
                    s.zero_sent = true;
                    s.changed = change == BetweenZones;
                    if change == ReloadAfterLostReply {
                        bail!("Lost brightness reply");
                    }
                } else if d[7] == 2 {
                    s.masked = d[10] == 0;
                    s.restored = !s.masked;
                }
            }
            _ => assert!(d[7] >= 128, "Unexpected SET"),
        }
        Ok(())
    });
    let mut lights = BTreeMap::from([(4, blue)]);
    if change == ReuseBank {
        lights.get_mut(&4).unwrap().effect = 0;
    }
    if change == BetweenZones {
        lights.insert(5, Light { effect: 0, ..blue });
    }
    let profile = Profile {
        target: Target::Mouse,
        options: LightOptions {
            sleep_off: true,
            ..Default::default()
        },
        lights,
        ..Default::default()
    };
    let mut rules = Lighting::default();
    rules.enable(&mut l, &profile)?;
    state.borrow_mut().active = true;
    state.borrow_mut().changed = change == ReuseBank;
    let result = rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()));
    match change {
        BeforeFirstZone | NewChild | MoveChild | ReuseBank | BetweenZones => {
            assert!(result.is_err(), "{change:?}")
        }
        _ => result?,
    }
    if matches!(change, CoalescedWake | CoalescedSwitch) {
        let check = rules.before_sleep().unwrap();
        assert_eq!((check.zero_levels, check.confirmed), (1, 1));
        state.borrow_mut().waking = true;
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| unreachable!())?;
    }
    if change == ReloadAgain {
        // A second transition has a fresh shutdown deadline. That does
        // not identify which controller reloaded the original level.
        assert_eq!(rules.before_sleep().unwrap().zero_levels, 0);
        rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
        state.borrow_mut().changed = false;
        state.borrow_mut().zero_sent = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        crate::catalog::scenes::with_recovery_deadline(deadline, || {
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))
        })?;
    }
    if matches!(
        change,
        ColorBeforeRestore | AfterRestore | NewEffect | NewLevel | WakeAndSleepAgain
    ) {
        assert_eq!(rules.before_sleep().unwrap().confirmed, 1);
        state.borrow_mut().waking = true;
        let wake = rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()));
        assert_eq!(rules.before_sleep(), None);
        if change == WakeAndSleepAgain {
            wake?;
            rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        } else {
            assert!(wake.is_err(), "{change:?}");
        }
    }
    state.borrow_mut().active = false;
    let raw = crate::link::commands::BRIGHTNESS.read_on(&mut l, MOUSE, 3, &[0, 4])?[2];
    Ok(ResultLog {
        writes: state.borrow().writes.clone(),
        check: rules.before_sleep(),
        raw,
    })
}

#[test]
fn dock_power_checks_the_radio_slot_and_bank_even_without_an_effect() -> Result<()> {
    use Change::*;
    assert!(simulate(MissingHeader).is_err());
    for change in [BeforeFirstZone, NewChild, MoveChild, ReuseBank] {
        let log = simulate(change)?;
        assert!(log.writes.is_empty(), "{change:?}");
        assert_eq!((log.raw, log.check), (100, None), "{change:?}");
    }
    Ok(())
}

#[test]
fn dock_power_rechecks_each_level_mask_and_receipt() -> Result<()> {
    use Change::*;
    for change in [BetweenZones, BeforeMask, AfterMask, LostReceipt] {
        let log = simulate(change)?;
        assert_eq!((log.raw, log.check), (0, None), "{change:?}");
        assert_eq!(log.writes[0], (4, 4, 0));
        assert_eq!(
            log.writes.len(),
            if matches!(change, AfterMask | LostReceipt) {
                2
            } else {
                1
            }
        );
    }
    Ok(())
}

#[test]
fn dock_reports_a_reloaded_level_without_repeating_the_zero() -> Result<()> {
    use Change::*;
    for change in [
        ChargeReload,
        ReloadAfterLostReply,
        ReloadAgain,
        ReloadAndSwitch,
    ] {
        let log = simulate(change)?;
        let transitions = if change == ReloadAgain { 2 } else { 1 };
        assert_eq!(log.writes, vec![(4, 4, 0); transitions], "{change:?}");
        assert_eq!(log.raw, 100);
        if change == ReloadAndSwitch {
            assert_eq!(log.check, None);
        } else {
            let check = log.check.unwrap();
            assert_eq!((check.zero_levels, check.attempted), (0, 0));
        }
    }
    Ok(())
}

#[test]
fn a_coalesced_wake_and_shutdown_can_only_refresh_the_mouse_reading() -> Result<()> {
    for change in [Change::CoalescedWake, Change::CoalescedSwitch] {
        let log = simulate(change)?;
        assert_eq!(log.writes, [(4, 4, 0), (2, 4, 0)]);
        assert_eq!(log.raw, 100);
        if change == Change::CoalescedSwitch {
            assert_eq!(log.check, None);
        } else {
            let check = log.check.unwrap();
            assert_eq!(
                (check.zero_levels, check.attempted, check.confirmed),
                (0, 0, 0)
            );
        }
    }
    Ok(())
}

#[test]
fn dock_power_never_brightens_a_replacement_after_returning_the_effect() -> Result<()> {
    use Change::*;
    let foreign = simulate(ColorBeforeMask)?;
    assert_eq!(foreign.writes, [(4, 4, 0)]);
    assert_eq!(foreign.check.unwrap().attempted, 0);
    let foreign = simulate(ColorBeforeRestore)?;
    assert_eq!(foreign.writes, [(4, 4, 0), (2, 4, 0)]);
    assert_eq!(foreign.raw, 0);
    for change in [AfterRestore, NewLevel, NewEffect] {
        let log = simulate(change)?;
        assert_eq!(log.raw, if change == NewLevel { 77 } else { 0 });
        assert_eq!(log.writes, [(4, 4, 0), (2, 4, 0), (2, 4, 1)]);
    }
    Ok(())
}

#[test]
fn dock_power_blanks_again_on_a_second_sleep_after_wake() -> Result<()> {
    let log = simulate(Change::WakeAndSleepAgain)?;
    assert_eq!(log.raw, 0);
    assert_eq!(log.check.unwrap().confirmed, 1);
    assert_eq!(
        log.writes,
        [
            (4, 4, 0),
            (2, 4, 0),
            (2, 4, 1),
            (4, 4, 100),
            (4, 4, 0),
            (2, 4, 0),
        ]
    );
    Ok(())
}

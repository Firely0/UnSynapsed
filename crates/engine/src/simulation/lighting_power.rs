//! Inject changes between acknowledged live reports. No host sleep or
//! display APIs participate in these tests.
use super::*;
use crate::lighting::{Lighting, PowerEvent, SleepCheck};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

fn sleep_profile(target: Target, lights: BTreeMap<u8, Light>) -> Profile {
    Profile {
        target,
        options: LightOptions {
            sleep_off: true,
            ..Default::default()
        },
        lights,
        ..Default::default()
    }
}

#[test]
fn suspend_recognizes_a_charge_that_starts_while_the_sensor_parks() -> Result<()> {
    let blue = Light {
        effect: 1,
        rgb: [0, 0, 255],
        ..Light::default()
    };
    // The mouse can stop answering the sensor, or report a final valid
    // DPI and start charging as the host lowers the brightness.
    for (during_sensor, slot_changed) in [(true, false), (true, true), (false, false)] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let log = writes.clone();
        let mut parked = false;
        let mut original = Some(crate::device::effect_data(0, 4, blue));
        let mut l = intercept(move |mouse, d| {
            if let Some(effect) = original.take() {
                mouse.values.insert((MOUSE, 15, 2, vec![0, 4]), effect);
            }
            mouse.send(d)?;
            match (d[6], d[7]) {
                (0, 0xbb) => mouse.reply = response(d, &[0]),
                (7, 0x84) => mouse.reply = response(d, &[0, parked.into()]),
                (4, 0x85) if during_sensor => {
                    parked = true;
                    mouse.reply = response(d, &[0; 7]);
                }
                (5, 0x84) if parked && slot_changed => mouse.reply = response(d, &[2]),
                (15, 4 | 2) => {
                    assert_eq!((d[1], d[8], d[9]), (MOUSE, 0, 4));
                    if d[7] == 4 && d[10] == 0 {
                        parked = true;
                    }
                    log.borrow_mut().push((d[7], d[10]));
                }
                _ => assert!(d[7] >= 128),
            }
            Ok(())
        });
        let mut rules = Lighting::default();
        rules.enable(&mut l, &sleep_profile(Target::Mouse, [(4, blue)].into()))?;
        let result = rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()));
        if slot_changed {
            assert!(result.is_err());
            assert!(writes.borrow().is_empty());
            assert_eq!(rules.before_sleep(), None);
        } else {
            result?;
            let check = rules.before_sleep().unwrap();
            assert!(check.charging);
            assert_eq!((check.zero_levels, check.confirmed), (Some(1), 1));
            rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
            assert_eq!(
                writes.borrow().as_slice(),
                [(4, 0), (2, 0), (2, 1), (4, 100)]
            );
        }
    }
    Ok(())
}

#[test]
fn wake_can_pause_between_zones_without_repeating_a_restore() -> Result<()> {
    for missing in [(15, 0x84), (0, 0xbf), (5, 0x84)] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let trace = writes.clone();
        let paused = Rc::new(Cell::new(false));
        let in_gap = paused.clone();
        let mut l = intercept(move |mouse, d| {
            let op = (d[6], d[7]);
            if in_gap.get() && op == missing && (op.0 != 15 || d[9] == 4) {
                anyhow::bail!("Radio still waking");
            }
            mouse.send(d)?;
            match op {
                (0, 0xbb) => mouse.reply = response(d, &[0]),
                (7, 0x84) => mouse.reply = response(d, &[0, 0]),
                (15, 4) => {
                    assert_eq!((d[1], d[8]), (MOUSE, 0));
                    trace.borrow_mut().push((d[9], d[10]));
                    if (d[9], d[10]) == (1, 100) {
                        in_gap.set(true);
                    }
                }
                _ => assert!(d[7] >= 128),
            }
            Ok(())
        });
        let mut rules = Lighting::default();
        let lights = [1, 4].map(|id| (id, Light::for_zone(id))).into();
        rules.enable(&mut l, &sleep_profile(Target::Mouse, lights))?;
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        writes.borrow_mut().clear();
        rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
        assert_eq!(&*writes.borrow(), &[(1, 100)]);
        assert!(rules.needs_sleep() && rules.overriding(Target::Mouse));
        paused.set(false);
        rules.tick(&mut l, |_, _| Ok(()))?;
        rules.tick(&mut l, |_, _| Ok(()))?;
        assert_eq!(&*writes.borrow(), &[(1, 100), (4, 100)]);
        assert!(rules.needs_sleep() && !rules.overriding(Target::Mouse));
    }
    Ok(())
}

#[test]
fn wake_checks_lost_readback_without_sending_the_set_twice() -> Result<()> {
    for accepted in [true, false] {
        let writes = Rc::new(Cell::new(0));
        let seen = writes.clone();
        let blocked = Rc::new(Cell::new(true));
        let missing = blocked.clone();
        let mut l = intercept(move |mouse, d| {
            if (d[6], d[7], d[10]) == (15, 4, 100) {
                assert_eq!(seen.replace(1), 0, "duplicate restore");
                if !accepted {
                    anyhow::bail!("Missing ACK");
                }
            }
            if seen.get() != 0 && missing.get() && (d[6], d[7]) == (15, 0x84) {
                anyhow::bail!("Missing readback");
            }
            mouse.send(d)
        });
        let mut rules = Lighting::default();
        rules.enable(
            &mut l,
            &sleep_profile(Target::Mouse, [(4, Light::default())].into()),
        )?;
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
        rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
        assert_eq!(writes.get(), 1);
        assert!(rules.overriding(Target::Mouse));
        blocked.set(false);
        let result = rules.tick(&mut l, |_, _| Ok(()));
        assert_eq!(result.is_ok(), accepted, "{result:?}");
        assert_eq!(rules.needs_sleep(), accepted);
        assert!(!rules.overriding(Target::Mouse));
    }
    Ok(())
}

#[test]
fn a_dock_replug_during_the_last_profile_check_prevents_the_write() -> Result<()> {
    use crate::catalog::{scenes, units::Unit};
    let _guard = scenes::install_device_lighting(Default::default());
    let dock = |arrival| [(DOCK, Unit::new(DOCK, b"one", arrival))].into();
    scenes::device_lighting_routes(dock(1));
    let sleeping = Rc::new(Cell::new(false));
    let active = sleeping.clone();
    let mut level_read = false;
    let mut l = intercept(move |mouse, d| {
        assert!(d[7] >= 128, "A new USB arrival received a SET");
        mouse.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb) => mouse.reply = response(d, &[1]),
            (15, 0x84) if active.get() => level_read = true,
            // Replace the dock as it answers the last profile check
            // after the starting level was verified.
            (5, 0x84) if level_read => scenes::device_lighting_routes(dock(2)),
            _ => {}
        }
        Ok(())
    });
    let mut rules = Lighting::default();
    rules.enable(
        &mut l,
        &sleep_profile(Target::Mouse, [(4, Light::default())].into()),
    )?;
    sleeping.set(true);
    assert!(
        rules
            .power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))
            .is_err()
    );
    assert_eq!(
        scenes::lighting_arrival(DOCK),
        Some(Unit::new(DOCK, b"one", 2))
    );
    assert_eq!(rules.before_sleep(), None);
    Ok(())
}

#[test]
fn a_missing_dock_contact_report_does_not_consume_the_suspend_delay() -> Result<()> {
    // Count actual transport polls. The commands below use the six-ms
    // interval in Link::request. Simulated transports skip those sleeps.
    struct Count(Box<dyn Transport>, Rc<Cell<u32>>);
    impl Transport for Count {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.0.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.1.set(self.1.get() + 1);
            self.0.recv()
        }
    }
    let blue = Light {
        effect: 1,
        rgb: [0, 0, 255],
        ..Light::default()
    };
    let parked = Rc::new(Cell::new(false));
    let asleep = parked.clone();
    let mut initial = true;
    let mut l = intercept(move |mouse, d| {
        if std::mem::take(&mut initial) {
            for id in [1, 4, 5] {
                mouse.values.insert(
                    (MOUSE, 15, 2, vec![0, id]),
                    crate::device::effect_data(0, id, blue),
                );
            }
        }
        mouse.slots = Some([2, u8::from(!asleep.get()), 0, DONGLE as u8, 0, 255, 255]);
        mouse.send(d)?;
        match (d[6], d[7]) {
            // The contact request never gets a matching response.
            (0, 0xbb) => mouse.reply[1] ^= 1,
            (7, 0x84) => mouse.reply = response(d, &[0, 1]),
            (4, 0x85) => panic!("A charging mouse does not need a sensor probe"),
            (15, 4 | 2) => {
                assert_eq!(d[8], 0);
                assert_eq!(d[1], if d[9] == DOCK_ZONE { BASE } else { MOUSE });
            }
            _ => assert!(d[7] >= 128),
        }
        Ok(())
    });
    let polls = Rc::new(Cell::new(0));
    l.io = Box::new(Count(l.io, polls.clone()));
    let mut rules = Lighting::default();
    for (target, ids) in [
        (Target::Mouse, &[1, 4, 5][..]),
        (Target::Dock, &[DOCK_ZONE][..]),
    ] {
        let lights = ids.iter().map(|&id| (id, blue)).collect();
        rules.enable(&mut l, &sleep_profile(target, lights))?;
    }
    parked.set(true);
    polls.set(0);
    rules.power_event(&mut l, PowerEvent::Sleep, |_, _| Ok(()))?;
    let check = rules.before_sleep().unwrap();
    assert_eq!((check.zero_levels, check.confirmed), (Some(3), 3));
    let wait_ms = polls.get() * 6;
    assert!(wait_ms < 1500, "{wait_ms} ms of protocol waits");
    for id in [1, 4, 5, DOCK_ZONE] {
        assert_eq!(l.read_light_raw(id, 0)?.1, 0);
    }
    rules.power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))?;
    for id in [1, 4, 5] {
        let (color, raw) = l.read_light_raw(id, 0)?;
        assert_eq!(raw, 100);
        assert!(color.matches_effect(&blue));
    }
    assert_eq!(l.read_light_raw(DOCK_ZONE, 0)?.1, 100);
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    BeforeFirstZone,
    BetweenZones,
    BeforeMask,
    AfterMask,
    AfterRestore,
    RefusedRestore,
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
    ColorBeforeMaskAndWake,
    ColorAfterMaskAndOff,
    ColorBeforeRestore,
    NewEffect,
    NewLevel,
    LostReceipt,
    LostReceiptAndSwitch,
    WakeAndSleepAgain,
    Late(Delayed),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delayed {
    Contact,
    CurrentOnly,
    Quit,
    Unplugged,
    LiftedAfterCheck,
    ForeignLevel,
    ForeignColor,
    NewBank,
    FailedMask,
    Native,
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
    let delayed = if let Change::Late(event) = change {
        Some(event)
    } else {
        None
    };
    let mut initial = Some(crate::device::effect_data(0, 4, blue));
    let mut reloaded = false;
    let mut lifted = false;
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
        if change == ColorAfterMaskAndOff && s.masked && s.waking && !s.changed {
            s.changed = true;
            dev.values.insert(
                (MOUSE, 15, 2, vec![0, 4]),
                crate::device::effect_data(0, 4, Light { effect: 0, ..blue }),
            );
        }
        if matches!(change, CoalescedWake | CoalescedSwitch) && s.waking && !s.changed {
            s.changed = true;
            dev.values
                .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, 100]);
        }
        if let Some(event) = delayed
            && s.waking
            && !reloaded
        {
            reloaded = true;
            let raw = if event == Delayed::ForeignLevel {
                78
            } else {
                100
            };
            dev.values
                .insert((MOUSE, 15, 4, vec![0, 4]), vec![0, 4, raw]);
            if matches!(event, Delayed::ForeignColor | Delayed::Native) {
                let color = if event == Delayed::Native {
                    blue
                } else {
                    Light {
                        rgb: [103, 5, 2],
                        ..blue
                    }
                };
                dev.values.insert(
                    (MOUSE, 15, 2, vec![0, 4]),
                    crate::device::effect_data(0, 4, color),
                );
            }
            s.changed = !matches!(
                event,
                Delayed::Contact | Delayed::CurrentOnly | Delayed::Quit
            );
        }
        dev.send(d)?;
        match (d[6], d[7]) {
            (0, 0xbb)
                if lifted
                    || s.waking
                        && matches!(delayed, Some(Delayed::Unplugged | Delayed::CurrentOnly)) =>
            {
                dev.reply = response(d, &[0])
            }
            (7, 0x84) if lifted || s.waking && delayed == Some(Delayed::Unplugged) => {
                dev.reply = response(d, &[0, 0])
            }
            (0, 0xbb) => dev.reply = response(d, &[1]),
            (7, 0x84) => dev.reply = response(d, &[0, 1]),
            (5, 0x84) => {
                let named = matches!(change, ReuseBank | MissingHeader)
                    || delayed == Some(Delayed::NewBank)
                    || (s.changed
                        && matches!(
                            change,
                            BeforeFirstZone
                                | BetweenZones
                                | BeforeMask
                                | AfterMask
                                | LostReceiptAndSwitch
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
                LostReceipt | LostReceiptAndSwitch if s.changed => {
                    bail!("No final brightness reading")
                }
                _ => {}
            },
            (15, 0x82) if s.masked && !s.waking && delayed == Some(Delayed::FailedMask) => {
                bail!("Off not confirmed")
            }
            (15, 0x82) if s.waking && delayed == Some(Delayed::LiftedAfterCheck) => {
                lifted = true;
            }
            (15, 0x82) if s.active => match change {
                BeforeMask => s.changed = true,
                AfterMask | LostReceipt | LostReceiptAndSwitch if s.masked => s.changed = true,
                ColorBeforeMask
                | ColorBeforeMaskAndWake
                | ColorBeforeRestore
                | AfterRestore
                | NewEffect
                | NewLevel
                    if s.restored
                        || matches!(change, ColorBeforeMask | ColorBeforeMaskAndWake)
                        || s.waking && change == ColorBeforeRestore =>
                {
                    // The readback in flight belongs to this rule, but
                    // the next reading may belong to someone else.
                    s.changed = true;
                    if matches!(
                        change,
                        ColorBeforeMask | ColorBeforeMaskAndWake | ColorBeforeRestore | NewEffect
                    ) {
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
                    if s.restored && change == RefusedRestore {
                        // Another controller selected the saved effect as
                        // our wake SET was rejected. Leave its level alone.
                        dev.reply[0] = 3;
                    }
                    if s.masked && change == ColorAfterMaskAndOff {
                        let red = Light {
                            rgb: [252, 8, 2],
                            ..blue
                        };
                        dev.values.insert(
                            (MOUSE, 15, 2, vec![0, 4]),
                            crate::device::effect_data(0, 4, red),
                        );
                    }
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
    let profile = sleep_profile(Target::Mouse, lights);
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
        assert_eq!((check.zero_levels, check.confirmed), (Some(1), 1));
        state.borrow_mut().waking = true;
        rules.power_event(&mut l, PowerEvent::Sleep, |_, _| unreachable!())?;
    }
    if let Some(event) = delayed {
        assert_eq!(
            rules.before_sleep().unwrap().confirmed,
            usize::from(event != Delayed::FailedMask)
        );
        state.borrow_mut().waking = true;
        let wake = rules.late_display(&mut l, event == Delayed::Quit);
        if matches!(
            event,
            Delayed::Contact | Delayed::CurrentOnly | Delayed::Quit | Delayed::Native
        ) {
            wake?;
        } else {
            assert!(wake.is_err(), "{event:?}");
        }
    }
    if change == ColorAfterMaskAndOff {
        let check = rules.before_sleep().unwrap();
        assert_eq!((check.attempted, check.confirmed), (1, 0));
    }
    if matches!(change, ColorBeforeMaskAndWake | ColorAfterMaskAndOff) {
        state.borrow_mut().waking = true;
        assert!(
            rules
                .power_event(&mut l, PowerEvent::Wake, |_, _| Ok(()))
                .is_err()
        );
    }
    if change == ReloadAgain {
        // A second transition has a fresh shutdown deadline. That does
        // not identify which controller reloaded the original level.
        assert_eq!(rules.before_sleep().unwrap().zero_levels, Some(0));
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
        ColorBeforeRestore
            | AfterRestore
            | RefusedRestore
            | NewEffect
            | NewLevel
            | WakeAndSleepAgain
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
fn a_rejected_sleep_effect_cannot_claim_a_later_off() -> Result<()> {
    let blue = Light {
        effect: 1,
        rgb: [2, 8, 252],
        ..Default::default()
    };
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Other {
        Unchanged,
        OffBeforeRead,
        OffWithNoRead,
        OffOnWake,
    }
    // Status 4 is a timeout. A delayed Off can still be ours in that case.
    for (status, other) in [
        (5, Other::OffOnWake),
        (3, Other::OffOnWake),
        (5, Other::Unchanged),
        (4, Other::OffOnWake),
        (5, Other::OffWithNoRead),
        (3, Other::OffBeforeRead),
    ] {
        let wake = Rc::new(Cell::new(false));
        let waking = wake.clone();
        let writes = Rc::new(RefCell::new(Vec::new()));
        let seen = writes.clone();
        let mut initial = Some(crate::device::effect_data(0, 4, blue));
        let mut pending = false;
        let mut link = intercept(move |dev, d| {
            if let Some(effect) = initial.take() {
                dev.values.insert((MOUSE, 15, 2, vec![0, 4]), effect);
            }
            if pending && (waking.get() || other == Other::OffBeforeRead) {
                if other != Other::Unchanged {
                    dev.values
                        .insert((MOUSE, 15, 2, vec![0, 4]), vec![0, 4, 0, 0, 0, 0]);
                }
                pending = false;
            }
            if pending && other == Other::OffWithNoRead && d[6..8] == [15, 0x82] {
                anyhow::bail!("No readback");
            }
            if d[7] < 128 {
                assert_eq!((d[1], d[6], d[8]), (MOUSE, 15, 0));
                seen.borrow_mut().push((d[7], d[9], d[10]));
                if d[7] == 2 && d[10] == 0 {
                    assert_eq!(&d[8..8 + usize::from(d[5])], &[0, 4, 0, 0, 0, 0]);
                    pending = true;
                    dev.reply = response(d, &[]);
                    dev.reply[0] = status;
                    return Ok(());
                }
            }
            dev.send(d)?;
            if d[6..8] == [0, 0xbb] {
                dev.reply = response(d, &[1]);
            }
            Ok(())
        });
        let mut rules = Lighting::default();
        let lights = [(4, blue), (5, Light { effect: 0, ..blue })].into();
        rules.enable(&mut link, &sleep_profile(Target::Mouse, lights))?;
        rules.power_event(&mut link, PowerEvent::Sleep, |_, _| Ok(()))?;
        let check = rules.before_sleep().unwrap();
        assert_eq!(
            (check.zero_levels, check.attempted, check.confirmed),
            (Some(2), 1, 0)
        );
        wake.set(true);
        let result = rules.power_event(&mut link, PowerEvent::Wake, |_, _| Ok(()));
        let mut expected = vec![(4, 4, 0), (4, 5, 0), (2, 4, 0)];
        if status == 4 {
            expected.push((2, 4, 1));
        }
        if status == 4 || other == Other::Unchanged {
            expected.push((4, 4, 100));
        }
        expected.push((4, 5, 100));
        assert_eq!(*writes.borrow(), expected, "status {status}, {other:?}");
        assert_eq!(result.is_err(), other != Other::Unchanged && status != 4);
    }
    Ok(())
}

#[test]
fn a_competing_color_after_the_mask_cannot_make_a_later_off_ours() -> Result<()> {
    let log = simulate(Change::ColorAfterMaskAndOff)?;
    assert_eq!(log.writes, [(4, 4, 0), (2, 4, 0)]);
    assert_eq!(log.raw, 0);
    Ok(())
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
    for change in [BetweenZones, BeforeMask, AfterMask, LostReceiptAndSwitch] {
        let log = simulate(change)?;
        assert_eq!((log.raw, log.check), (0, None), "{change:?}");
        assert_eq!(log.writes[0], (4, 4, 0));
        assert_eq!(
            log.writes.len(),
            if matches!(change, AfterMask | LostReceiptAndSwitch) {
                2
            } else {
                1
            }
        );
    }
    Ok(())
}

#[test]
fn an_unreadable_final_level_drops_the_count_without_undoing_the_blackout() -> Result<()> {
    let log = simulate(Change::LostReceipt)?;
    assert_eq!(log.raw, 0);
    assert_eq!(log.writes, [(4, 4, 0), (2, 4, 0)]);
    let check = log.check.unwrap();
    assert_eq!((check.zero_levels, check.confirmed), (None, 1));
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
            assert_eq!((check.zero_levels, check.attempted), (Some(0), 0));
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
                (Some(0), 0, 0)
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
    for change in [AfterRestore, RefusedRestore, NewLevel, NewEffect] {
        let log = simulate(change)?;
        assert_eq!(log.raw, if change == NewLevel { 77 } else { 0 });
        assert_eq!(log.writes, [(4, 4, 0), (2, 4, 0), (2, 4, 1)]);
    }
    Ok(())
}

#[test]
fn delayed_display_releases_only_the_confirmed_off_effect_on_a_charging_mouse() -> Result<()> {
    use Delayed::*;
    for change in [
        Contact,
        CurrentOnly,
        Quit,
        Native,
        Unplugged,
        LiftedAfterCheck,
        ForeignLevel,
        ForeignColor,
        NewBank,
        FailedMask,
    ] {
        let log = simulate(Change::Late(change))?;
        let mut expected = vec![(4, 4, 0), (2, 4, 0)];
        if matches!(change, Contact | CurrentOnly | Quit) {
            expected.push((2, 4, 1));
        }
        assert_eq!(log.writes, expected, "{change:?}");
        assert_eq!(log.raw, if change == ForeignLevel { 78 } else { 100 });
    }
    Ok(())
}

#[test]
fn waking_does_not_brighten_a_color_replaced_before_the_off_write() -> Result<()> {
    let log = simulate(Change::ColorBeforeMaskAndWake)?;
    assert_eq!(log.writes, [(4, 4, 0)]);
    assert_eq!(log.raw, 0);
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

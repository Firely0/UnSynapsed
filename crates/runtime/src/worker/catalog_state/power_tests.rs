//! Restore a temporary laptop blackout only while lighting access is ours.
use super::*;
use crate::catalog::system::banks::{Banks, Source};
use crate::simulation::{blade_backlight, with_control_links};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[test]
fn blade_key_keeps_power_and_idle_rules_without_restoring_stored_brightness() -> Result<()> {
    use crate::catalog::{Control, Value, system::banks::Brightness};
    for handoff in [false, true] {
        let pid = 0x02b7;
        let unit = Unit::new(pid, b"blade", 1);
        let mut state = Session::default();
        state.usb.push(pid);
        state.arrivals.insert(pid, unit);
        let writes = Rc::new(RefCell::new(Vec::new()));
        let seen = writes.clone();
        let mut link = crate::simulation::blade_levels(127, 128, move |d| {
            if d[7] < 128 {
                seen.borrow_mut().push([d[8], d[9], d[10]]);
            }
        });
        link.pid = pid;
        let ac = Supply {
            source: Some(Source::Plugged),
            percent: Some(80),
        };
        let battery = Supply {
            source: Some(Source::Battery),
            ..ac
        };
        let mut banks = Banks {
            linked: false,
            ..Default::default()
        };
        let level = |level| {
            Some(Brightness {
                enabled: true,
                level,
            })
        };
        banks.plugged.lights.keyboard = level(50);
        banks.battery.lights.keyboard = level(20);
        banks.shared.off.low = Some(15);
        let request = follow::Request {
            pid,
            profile: "Travel".into(),
            banks,
            action: follow::Action::Follow,
            expected: vec![(Control::BladeBrightness, Value::Brightness(128))],
        };
        let editor = state.extra.get(pid);
        let rule = on_unit(Some(unit), || -> Result<_> {
            with_control_links(vec![link], || editor.read_via(pid, &Default::default()))?;
            follow::Rule::change(None, editor, request, ac, Default::default())
        })?
        .unwrap();
        state.extra.power.insert(pid, rule);
        let press = |s: &mut Session, arrival, power| -> Result<u8> {
            let key = backlight::Request {
                pid,
                action: backlight::Action::Up,
                expected: None,
                identity: None,
            };
            s.before_lighting_change(&Job::Backlight(
                key,
                ShortcutPress {
                    at: DevicePress::Key(PressTime::now()),
                    generation: 0,
                },
            ))?;
            // A following rule must use its verified editor, never open a fresh link.
            on_unit(Some(arrival), || {
                with_control_links(Vec::new(), || {
                    s.extra
                        .backlight(key, &mut s.backlight, &s.radios, || power)
                })
            })
        };
        assert!(press(&mut state, unit, battery).is_err());
        assert!(press(&mut state, Unit::new(pid, b"blade", 2), ac).is_err());
        assert!(writes.borrow().is_empty());
        assert_eq!(press(&mut state, unit, ac)?, 56);
        assert!(state.extra.power_status()[&pid].shutoff);
        assert_eq!(*writes.borrow(), [[1, 5, 144]]);

        let changed = |r| assert!(matches!(r, Reply::PowerChanged(p, _) if p == pid));
        state.update_power(|| (battery, Default::default()), &changed);
        assert_eq!(press(&mut state, unit, battery)?, 26);
        let quiet = |_: Reply| panic!("unexpected power event");
        let low = Supply {
            percent: Some(10),
            ..battery
        };
        state.update_power(|| (low, Default::default()), &quiet);
        assert!(press(&mut state, unit, low).is_err());
        state.update_power(|| (battery, Default::default()), &quiet);
        state.update_power(|| (ac, Default::default()), &changed);
        assert_eq!(press(&mut state, unit, ac)?, 56);
        if handoff {
            state.retain_lighting(&[]);
        } else {
            state
                .extra
                .stop_all(None, &state.lighting_revoked, &|_| None, &quiet)?;
        }
        assert!(!state.extra.has_power_rule(pid));
        assert_eq!(
            *writes.borrow(),
            [
                [1, 5, 144],
                [1, 5, 51],
                [1, 5, 67],
                [0, 5, 0],
                [0, 5, 127],
                [1, 5, 128],
                [1, 5, 144],
            ]
        );
    }
    Ok(())
}

#[test]
fn stopping_a_laptop_idle_rule_respects_a_lighting_handoff() -> Result<()> {
    #[derive(Clone, Copy, Debug)]
    enum End {
        Shutdown,
        Stop,
        Wake,
    }
    #[derive(Clone, Copy, Debug)]
    enum Access {
        Keep,
        Revoked,
        DuringRead,
    }
    for end in [End::Shutdown, End::Stop, End::Wake] {
        for access in [Access::Keep, Access::Revoked, Access::DuringRead] {
            let mut state = Session::default();
            let blocked = state.lighting_revoked.clone();
            let stopping = Rc::new(Cell::new(false));
            let armed = stopping.clone();
            let writes = Rc::new(RefCell::new(Vec::new()));
            let seen = writes.clone();
            let link = blade_backlight(127, move |d| {
                if d[7] < 128 {
                    seen.borrow_mut()
                        .push([d[1], d[6], d[7], d[8], d[9], d[10]]);
                } else if matches!(access, Access::DuringRead)
                    && armed.get()
                    && d[6..10] == [3, 0x83, 0, 5]
                {
                    blocked.store(true, Ordering::Release);
                }
            });
            let pid = link.pid;
            let editor = state.extra.get(pid);
            with_control_links(vec![link], || editor.read_via(pid, &Default::default()))?;
            let mut banks = Banks::default();
            banks.shared.off.low = Some(20);
            let power = Supply {
                source: Some(Source::Battery),
                percent: Some(15),
            };
            let mut request = follow::Request {
                pid,
                profile: "Travel".into(),
                banks,
                action: follow::Action::Off,
                expected: Vec::new(),
            };
            let mut rule =
                follow::Rule::change(None, editor, request.clone(), power, Default::default())?
                    .unwrap();
            rule.tick(editor, power, Default::default())?;
            state.extra.power.insert(pid, rule);
            assert_eq!(*writes.borrow(), [[31, 3, 3, 0, 5, 0]]);
            stopping.set(true);
            if matches!(access, Access::Revoked) {
                state.lighting_revoked.store(true, Ordering::Release);
            }
            let quiet = |_: Reply| panic!("unexpected event on {end:?} with {access:?}");
            match end {
                End::Shutdown => {
                    state
                        .extra
                        .stop_all(None, &state.lighting_revoked, &|_| None, &quiet)?
                }
                End::Stop => {
                    request.action = follow::Action::Stop;
                    let job = Job::PowerLight(Box::new(request));
                    let level = if matches!(access, Access::Keep) {
                        127
                    } else {
                        0
                    };
                    let panel = blade_backlight(level, |d| assert!(d[7] >= 128));
                    let reply =
                        with_control_links(vec![panel], || state.dispatch_editor(job, &quiet).0)?;
                    assert!(matches!(reply, Reply::Controls(p, Ok(_)) if p == pid));
                }
                End::Wake => state.update_power(
                    || {
                        assert!(!matches!(access, Access::Revoked));
                        (
                            Supply {
                                percent: Some(80),
                                ..power
                            },
                            Default::default(),
                        )
                    },
                    &quiet,
                ),
            }
            assert_eq!(
                state.extra.power_status().contains_key(&pid),
                matches!((end, access), (End::Wake, Access::Keep))
            );
            let mut expected = vec![[31, 3, 3, 0, 5, 0]];
            if matches!(access, Access::Keep) {
                expected.push([31, 3, 3, 0, 5, 127]);
            }
            assert_eq!(*writes.borrow(), expected, "{end:?} with {access:?}");
        }
    }
    Ok(())
}

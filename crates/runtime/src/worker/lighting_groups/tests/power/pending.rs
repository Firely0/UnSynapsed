//! A prepare notification is drained after receiving a job but before
//! its preflight. The queued job must not undo a confirmed blackout.
use super::*;
use crate::{
    catalog::scenes::adaptive,
    device::{EditTarget, Fields},
};
use std::{cell::RefCell, rc::Rc};

fn preflight(s: &Session, job: Job, blocked: bool) -> Option<Reply> {
    let request = crate::worker::Request {
        id: RequestId(14),
        arrival: job.arrival_pid().and_then(|pid| s.arrival(pid)),
        job,
    };
    assert!(s.current_request(&request));
    let (tx, rx) = channel();
    let accepted = s.preflight(request, (blocked, 0), &|id, reply| {
        assert_eq!(id, RequestId(14));
        tx.send(reply).unwrap();
    });
    let result = rx.try_recv().ok();
    assert!(rx.try_recv().is_err());
    assert_eq!(result.is_none(), accepted.is_some());
    result
}

fn apply(target: Target, area: Area, sleep_off: bool) -> Job {
    Job::Apply(
        area,
        Box::new(Profile {
            target,
            options: LightOptions {
                sleep_off,
                ..Default::default()
            },
            ..Default::default()
        }),
        crate::worker::ApplyInputs {
            bank: (target == Target::Mouse).then(|| (DOCK, Slot::named(1, "Default"))),
            ..Default::default()
        },
    )
}

fn edit(target: Target, disarm: bool) -> Job {
    let zone = if target == Target::Mouse {
        4
    } else {
        DOCK_ZONE
    };
    Job::Edit(
        DOCK,
        if target == Target::Dock {
            EditTarget::Dock(1)
        } else {
            EditTarget::Live(Slot::named(1, "Default"))
        },
        Area::Lights,
        Box::new(Profile {
            target,
            lights: [(zone, Light::for_zone(zone))].into(),
            ..Default::default()
        }),
        Fields {
            zones: if disarm { 0 } else { 1 << zone },
            sleep_off: disarm,
            ..Default::default()
        },
    )
}

#[test]
fn pending_sleep_rejects_a_queued_profile_or_lighting_edit_before_release() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        let mut s = sleeping()?;
        for target in [Target::Mouse, Target::Dock] {
            for job in [apply(target, Area::Lights, false), edit(target, false)] {
                assert!(matches!(
                    preflight(&s, job, true), Some(Reply::Error(e)) if e == LIGHTING_PAUSED
                ));
            }
            // A deliberate opt-out, a read and unrelated settings remain usable.
            assert!(preflight(&s, edit(target, true), true).is_none());
        }
        assert!(matches!(
            preflight(&s, apply(Target::Mouse, Area::All, false), true),
            Some(Reply::Error(_))
        ));
        assert!(preflight(&s, apply(Target::Mouse, Area::Wheel, true), true).is_none());
        assert!(preflight(&s, Job::ReadSlots(DOCK), true).is_none());
        assert!(matches!(
            preflight(&s, Job::Open(0), true),
            Some(Reply::Error(e)) if e == LIGHTING_PAUSED
        ));
        assert!(preflight(&s, Job::StopScene(1, None), true).is_none());
        let (_, group) = ambient_pair()?;
        assert!(matches!(
            preflight(&s, Job::Scene(group, s.arrivals.clone()), true),
            Some(Reply::Scene(Err(_)))
        ));
        let startup = || -> Result<_> {
            let (_, group) = ambient_pair()?;
            Ok(Job::StartupScene(group, s.arrivals.clone(), None))
        };
        assert!(matches!(
            preflight(&s, startup()?, true),
            Some(Reply::Scene(Err(e))) if e == LIGHTING_PAUSED
        ));
        for id in [4, DOCK_ZONE] {
            assert_eq!(s.link.as_mut().unwrap().read_light_raw(id, 0)?.1, 0);
        }
        s.lighting
            .power_event(s.link.as_mut().unwrap(), PowerEvent::Wake, |_, _| Ok(()))?;
        assert!(preflight(&s, apply(Target::Mouse, Area::Lights, true), false).is_none());
        assert!(preflight(&s, startup()?, false).is_none());
        assert!(preflight(&s, Job::Open(0), false).is_none());
        Ok(())
    })
}

#[test]
fn pending_sleep_keeps_the_other_output_and_original_dial_level() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        let mut s = awake()?;
        s.lighting.stop(s.link.as_mut().unwrap(), Target::Dock)?;
        s.lighting
            .power_event(s.link.as_mut().unwrap(), PowerEvent::Sleep, |_, _| Ok(()))?;
        assert!(preflight(&s, apply(Target::Dock, Area::Lights, false), true).is_none());
        assert!(matches!(
            preflight(&s, apply(Target::Dock, Area::Lights, true), true),
            Some(Reply::Error(_))
        ));
        let mut turns = Turns::default();
        assert!(turns.push(backlight::Action::Toggle));
        let request = Request {
            targets: Targets {
                dedicated: Some((DOCK, 1, s.arrival(DOCK).unwrap())),
                ..Default::default()
            },
            turns,
        };
        let queued = crate::worker::Request {
            id: RequestId(14),
            arrival: None,
            job: Job::GlobalBrightness(
                request,
                ShortcutPress {
                    at: DevicePress::Brightness(PressTime::now()),
                    generation: 0,
                },
            ),
        };
        let accepted = s
            .preflight(queued, (true, 1), &|_, _| unreachable!())
            .unwrap();
        let Reply::GlobalBrightness(report) = s
            .dispatch_with_power(accepted.job, &|_| unreachable!(), |press| {
                press.generation == 0
            })
            .0?
        else {
            panic!("missing brightness report")
        };
        assert_eq!(report.applied.len(), 1, "{}", report.message());
        assert_eq!(report.errors.len(), 1, "{}", report.message());
        assert!(report.message().ends_with(LIGHTING_PAUSED));
        let link = s.link.as_mut().unwrap();
        assert_eq!(link.read_light_raw(4, 0)?.1, 0);
        s.lighting
            .power_event(link, PowerEvent::Wake, |_, _| Ok(()))?;
        assert_eq!(link.read_light_raw(4, 0)?.1, 100);
        assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?.1, 0);
        Ok(())
    })
}

#[test]
fn pending_sleep_rejects_keyboard_edits_but_allows_an_explicit_stop() -> Result<()> {
    use crate::simulation::{live_keyboard, with_control_links};
    const PID: u16 = 0x0228;
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        let unit = Unit::new(PID, b"keyboard", 1);
        let mut s = Session {
            usb: vec![PID],
            arrivals: [(PID, unit)].into(),
            ..Default::default()
        };
        s.reconcile_device_lighting();
        let baseline = crate::simulation::keyboard(2, 127, |d| assert!(d[7] >= 128));
        let Reply::Controls(PID, Ok(rows)) =
            with_control_links(vec![baseline], || s.dispatch(Job::Inspect(PID)))?
        else {
            panic!("Missing keyboard controls")
        };
        let values = rows
            .into_iter()
            .filter_map(|(c, v)| Some((c, v.ok()?)))
            .collect::<Vec<_>>();
        let plan = crate::catalog::quick_lighting::Plan::build(PID, &values, Some(56), None)?;
        #[cfg(target_os = "linux")]
        let post = s.adaptive.simulate_power();
        #[cfg(any(windows, target_os = "macos"))]
        s.adaptive.set_desktop_capabilities(
            unsynapsed_base::power_events::Capabilities {
                sleep: true,
                shutdown: false,
            },
            &mut s.panels,
        )?;
        let settings = adaptive::Settings {
            profile: "Work".into(),
            slot: Some(Slot {
                id: 2,
                label: "Work".into(),
                identity: Some([2; 16]),
            }),
            options: adaptive::Options {
                sleep: true,
                ..Default::default()
            },
        };
        let start = adaptive::Request {
            pid: PID,
            target: Some(settings),
            scene: None,
        };
        let writes = Rc::new(RefCell::new(vec![]));
        let captured = writes.clone();
        let link = live_keyboard(2, 127, move |d| {
            if d[7] < 128 {
                captured.borrow_mut().push(d[6..11].to_vec());
            }
        });
        with_control_links(vec![link], || {
            s.adaptive.change(start.clone(), &mut s.panels, &s.radios)
        })?;
        #[cfg(target_os = "linux")]
        {
            let (delay, _) = std::os::unix::net::UnixStream::pair()?;
            post(Some(delay.into()));
            s.linux_power(false, PowerCheck::Running, &|_| unreachable!())?;
        }
        #[cfg(any(windows, target_os = "macos"))]
        s.adaptive
            .desktop_power_event(&mut s.panels, true, false, false)?;
        assert_eq!(*writes.borrow(), [vec![15, 4, 0, 5, 0]]);
        let key = || {
            Job::Backlight(
                backlight::Request {
                    pid: PID,
                    action: backlight::Action::Toggle,
                    expected: Some(2),
                    identity: Some([2; 16]),
                },
                ShortcutPress {
                    at: DevicePress::Key(PressTime::now()),
                    generation: 0,
                },
            )
        };
        // Linux has no desktop power generation. Its logind transition is
        // recorded by the rules themselves before the request reaches us.
        let desktop = cfg!(any(windows, target_os = "macos"));
        assert!(matches!(
            preflight(&s, key(), desktop),
            Some(Reply::Backlight(PID, Err(e))) if e == LIGHTING_PAUSED
        ));
        let slot = start.target.as_ref().unwrap().slot.clone().unwrap();
        assert!(matches!(
            preflight(&s, Job::Change(plan.live_edits()[0]), desktop),
            Some(Reply::Controls(PID, Err(e))) if e == LIGHTING_PAUSED
        ));
        assert!(matches!(
            preflight(&s, Job::QuickLighting(plan), desktop),
            Some(Reply::QuickLighting(PID, None, Err(e))) if e == LIGHTING_PAUSED
        ));
        assert!(matches!(
            preflight(&s, Job::Switch(profiles::Switch {
                pid: PID, overlay: None, from: None, target: slot,
                mouse: false, temporary: false, resume_only: false, rule: None
            }), desktop),
            Some(Reply::Switched(Err(e))) if e == LIGHTING_PAUSED
        ));
        let mut turns = Turns::default();
        assert!(turns.push(backlight::Action::Toggle));
        let report = s.global_brightness(Request {
            targets: Targets {
                products: [(PID, (unit, Some(2)))].into(),
                ..Default::default()
            },
            turns,
        });
        assert!(report.applied.is_empty() && report.message().ends_with(LIGHTING_PAUSED));
        assert!(matches!(
            preflight(&s, Job::LightingRule(start.clone()), true),
            Some(Reply::LightingRule(PID, Err(_)))
        ));
        let stop = adaptive::Request {
            target: None,
            ..start
        };
        assert!(preflight(&s, Job::LightingRule(stop.clone()), true).is_none());
        assert_eq!(*writes.borrow(), [vec![15, 4, 0, 5, 0]]);
        s.adaptive.change(stop, &mut s.panels, &s.radios)?;
        assert_eq!(
            *writes.borrow(),
            [vec![15, 4, 0, 5, 0], vec![15, 4, 0, 5, 127]]
        );
        assert!(preflight(&s, key(), true).is_none());
        Ok(())
    })
}

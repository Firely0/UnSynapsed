//! Dedicated sleep rules are also active when there is no game or Studio overlay.
use super::*;

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod pending;

fn awake() -> Result<Session> {
    let mut s = Session {
        link: Some(crate::live_effects::LiveEffects::lit_mock()?),
        usb: vec![DOCK],
        arrivals: [(DOCK, Unit::new(DOCK, b"dock", 1))].into(),
        observed_slot: Some(1),
        ..Default::default()
    };
    s.reconcile_device_lighting();
    let link = s.link.as_mut().unwrap();
    for (target, id) in [(Target::Mouse, 4), (Target::Dock, DOCK_ZONE)] {
        s.lighting.enable(
            link,
            &Profile {
                target,
                options: LightOptions {
                    sleep_off: true,
                    ..Default::default()
                },
                lights: [(
                    id,
                    Light {
                        effect: 0,
                        ..Light::for_zone(id)
                    },
                )]
                .into(),
                ..Default::default()
            },
        )?;
    }
    Ok(s)
}

fn sleeping() -> Result<Session> {
    let mut s = awake()?;
    let link = s.link.as_mut().unwrap();
    s.lighting
        .power_event(link, PowerEvent::Sleep, |_, _| Ok(()))?;
    assert!(!s.live.has_sessions());
    for id in [4, DOCK_ZONE] {
        assert_eq!(link.read_light_raw(id, 0)?.1, 0);
    }
    Ok(s)
}

#[cfg(target_os = "linux")]
#[test]
fn final_logind_sample_holds_the_delay_through_the_mouse_and_dock_blackout() -> Result<()> {
    use std::{
        cell::Cell,
        io::{ErrorKind, Read},
        os::unix::net::UnixStream,
    };
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for pairing in [false, true] {
            let mut s = awake()?;
            let post = s.adaptive.simulate_power();
            s.linux_power(pairing, PowerCheck::Running, &|_| unreachable!())?;
            // The shutdown signal arrives during worker cleanup after the last poll.
            let (delay, mut probe) = UnixStream::pair()?;
            probe.set_nonblocking(true)?;
            post(Some(delay.into()));
            let receipts = Cell::new(0);
            s.linux_power(pairing, PowerCheck::Exit, &|reply| {
                assert_eq!(
                    (&probe).read(&mut [0]).unwrap_err().kind(),
                    ErrorKind::WouldBlock
                );
                let Reply::DockSleep(Some((_, reading))) = reply else {
                    panic!("Expected a final dock reading");
                };
                assert_eq!(reading.zero_levels, 1);
                receipts.set(receipts.get() + 1);
            })?;
            assert_eq!(probe.read(&mut [0])?, 0);
            assert_eq!(receipts.get(), usize::from(!pairing));
            s.restore_live_lighting()?;
            for id in [4, DOCK_ZONE] {
                let raw = s.link.as_mut().unwrap().read_light_raw(id, 0)?.1;
                assert_eq!(raw, if pairing { 100 } else { 0 });
            }
        }
        Ok(())
    })
}

#[cfg(target_os = "linux")]
#[test]
fn final_logind_sample_honors_cancellation_without_repeating_a_blackout() -> Result<()> {
    use std::os::unix::net::UnixStream;
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for (cancelled, renewed, replaced) in [
            (true, false, false),
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let mut s = awake()?;
            let post = s.adaptive.simulate_power();
            let (delay, _) = UnixStream::pair()?;
            post(Some(delay.into()));
            s.linux_power(false, PowerCheck::Running, &|reply| {
                assert!(matches!(reply, Reply::DockSleep(Some(_))));
            })?;
            if cancelled {
                post(None);
            }
            if renewed {
                let (delay, _) = UnixStream::pair()?;
                post(Some(delay.into()));
            }
            if replaced {
                s.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
                s.reconcile_device_lighting();
            }
            let (tx, rx) = channel();
            s.linux_power(false, PowerCheck::Exit, &|reply| tx.send(reply).unwrap())?;
            if renewed {
                let Reply::DockSleep(Some((_, reading))) = rx.try_recv()? else {
                    panic!("Expected one refreshed reading");
                };
                assert_eq!((reading.zero_levels, reading.attempted), (1, 0));
            } else if replaced {
                assert!(matches!(rx.try_recv()?, Reply::LightingStopped(..)));
            }
            assert!(rx.try_recv().is_err());
            s.restore_live_lighting()?;
            for id in [4, DOCK_ZONE] {
                let raw = s.link.as_mut().unwrap().read_light_raw(id, 0)?.1;
                let restore = cancelled && !renewed && !replaced;
                assert_eq!(raw, if restore { 100 } else { 0 });
            }
        }
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn wake_rechecks_native_brightness_ownership_even_without_a_game_overlay() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for change in ["same", "dock", "mouse", "lost", "replaced"] {
            let mut s = sleeping()?;
            s.owners = [(DOCK, Owner::App), (DONGLE, Owner::App)].into();
            let mut fresh = crate::catalog::units::Discovery {
                usb: s.usb.clone(),
                arrivals: s.arrivals.clone(),
                ..Default::default()
            };
            let mut owners = s.owners.clone();
            match change {
                "dock" => {
                    owners.insert(DOCK, Owner::Windows);
                }
                "mouse" => {
                    owners.insert(DONGLE, Owner::Windows);
                }
                "lost" => {
                    owners.remove(&DONGLE);
                }
                "replaced" => {
                    fresh.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
                }
                _ => {}
            }
            let safe = s.recheck_lighting(&fresh, |_, _| owners);
            s.retain_lighting(&safe);
            let link = s.link.as_mut().unwrap();
            s.lighting
                .power_event(link, PowerEvent::Wake, |_, _| Ok(()))?;
            for id in [4, DOCK_ZONE] {
                assert_eq!(
                    link.read_light_raw(id, 0)?.1,
                    if change == "same" { 100 } else { 0 },
                    "{change} zone {id}"
                );
            }
            assert_eq!(s.lighting.has_sessions(), change == "same");
        }
        Ok(())
    })
}

#[test]
fn a_missing_dock_clears_the_previous_sleep_receipt() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        let mut s = sleeping()?;
        let dock = s.arrival(DOCK);
        for attached in [true, false] {
            let (tx, rx) = channel();
            if !attached {
                s.link = None;
            }
            dedicated_lighting(
                &mut s.lighting,
                s.link.as_mut(),
                &mut s.live,
                &mut s.games,
                Some((PowerEvent::Sleep, dock)),
                &|reply| tx.send(reply).unwrap(),
            );
            let Reply::DockSleep(sample) = rx.try_recv()? else {
                panic!("Expected one sleep receipt");
            };
            assert_eq!(
                sample.map(|(unit, _)| unit),
                if attached { dock } else { None }
            );
            assert!(rx.try_recv().is_err());
        }
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn shutdown_after_wake_does_not_reverse_the_last_blackout() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for handoff in [None, Some(DOCK), Some(DONGLE)] {
            let mut s = sleeping()?;
            let link = s.link.as_mut().unwrap();
            s.lighting
                .power_event(link, PowerEvent::Wake, |_, _| Ok(()))?;
            for id in [4, DOCK_ZONE] {
                assert_eq!(link.read_light_raw(id, 0)?.1, 100);
            }
            if let Some(pid) = handoff {
                s.owners.insert(pid, Owner::Windows);
            }
            s.end_session_lighting(Instant::now() + Duration::from_secs(10), false, &|_| ())?;
            assert!(s.session_ended && s.lighting_disabled && !s.lighting.has_sessions());
            s.restore_live_lighting()?;
            for id in [4, DOCK_ZONE] {
                assert_eq!(
                    s.link.as_mut().unwrap().read_light_raw(id, 0)?.1,
                    if handoff.is_some() { 100 } else { 0 }
                );
            }
        }
        Ok(())
    })
}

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
        observed_key: Some(Slot::named(1, "Default")),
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

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn only_one_matching_desktop_resume_keeps_a_dock_reading() {
    use crate::worker::lighting_power::keeps_reading;
    assert!(keeps_reading((true, 1), (false, 2)));
    assert!(!keeps_reading((true, 1), (false, 1))); // cancelled
    assert!(!keeps_reading((false, 2), (false, 3))); // unmatched resume
    assert!(!keeps_reading((true, 3), (false, 6))); // missed another cycle
    assert!(!keeps_reading((false, 6), (true, 7))); // pairing may block sampling
}

#[cfg(target_os = "linux")]
#[test]
fn a_missed_sleep_clears_an_older_dock_reading_without_a_late_blackout() -> Result<()> {
    use std::os::unix::net::UnixStream;
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for pairing in [false, true] {
            let mut s = awake()?;
            let post = s.adaptive.simulate_power();
            let (tx, rx) = channel();
            let send = |reply| tx.send(reply).unwrap();
            let delay = || UnixStream::pair().map(|(fd, _)| fd.into());
            post(Some(delay()?));
            s.linux_power(false, PowerCheck::Running, &send)?;
            assert!(matches!(rx.try_recv()?, Reply::DockSleep(Some(_))));
            post(None);
            s.linux_power(false, PowerCheck::Running, &send)?;
            assert!(rx.try_recv().is_err());

            // A complete cycle can pass while the worker is busy.
            post(Some(delay()?));
            post(None);
            s.linux_power(pairing, PowerCheck::Running, &send)?;
            assert!(matches!(rx.try_recv()?, Reply::DockSleep(None)));
            s.linux_power(false, PowerCheck::Running, &send)?;
            assert!(rx.try_recv().is_err());
            for id in [4, DOCK_ZONE] {
                assert_eq!(s.link.as_mut().unwrap().read_light_raw(id, 0)?.1, 100);
            }
        }
        Ok(())
    })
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
                assert_eq!(reading.zero_levels, Some(1));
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
                assert_eq!((reading.zero_levels, reading.attempted), (Some(1), 0));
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

#[cfg(windows)]
fn verify_normal_exit(mut s: Session, owner: Option<Owner>, native: bool) -> Result<()> {
    let edited = s.link.as_mut().unwrap().read_light_raw(4, 0)?;
    s.owners = [(DOCK, Owner::App), (DONGLE, Owner::App)].into();
    // Exercise the ordinary Quit gate, owner update and final restoration.
    // No USB discovery or LampArray query is made in the simulator.
    if s.has_lighting_restorations() {
        let fresh = crate::catalog::units::Discovery {
            usb: s.usb.clone(),
            arrivals: s.arrivals.clone(),
            ..Default::default()
        };
        let safe = s.recheck_lighting(&fresh, |_, _| {
            [(DOCK, Owner::App)]
                .into_iter()
                .chain(owner.map(|o| (DONGLE, o)))
                .collect()
        });
        s.retain_lighting(&safe);
    }
    s.restore()?;
    let after = s.link.as_mut().unwrap().read_light_raw(4, 0)?;
    if owner == Some(Owner::App) {
        assert_eq!(after.0.rgb, [4, 5, 6]);
        assert_eq!(after.1, 100);
        assert_ne!(after, edited);
    } else {
        assert_eq!(
            after, edited,
            "normal exit restored over {owner:?}, native={native}"
        );
    }
    assert!(!s.has_lighting_restorations());
    Ok(())
}

#[cfg(windows)]
#[test]
fn normal_exit_rechecks_a_pending_native_restore_after_a_late_wake() -> Result<()> {
    use crate::link::Transport;
    struct Resuming;
    impl Transport for Resuming {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            assert!(packet[7] >= 128);
            anyhow::bail!("Receiver still asleep")
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            unreachable!()
        }
    }
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        assert!(
            !awake()?.has_lighting_restorations(),
            "the armed rule never dimmed"
        );
        for owner in [Some(Owner::App), Some(Owner::Windows), None] {
            let mut s = sleeping()?;
            // No early restoration while sleep is pending. The radio can be
            // unavailable on wake and answer again by the time the app exits.
            assert!(!s.has_lighting_restorations());
            let mut resuming = Link {
                pid: DOCK,
                io: Box::new(Resuming),
            };
            s.lighting
                .power_event(&mut resuming, PowerEvent::Wake, |_, _| Ok(()))?;
            assert!(!s.lighting.sleeping(Target::Mouse) && s.lighting.overriding(Target::Mouse));
            assert_eq!(s.link.as_mut().unwrap().read_light_raw(4, 0)?.1, 0);
            verify_normal_exit(s, owner, true)?;
        }
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn normal_exit_rechecks_a_local_native_color_without_a_game_or_studio_owner() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || -> Result<()> {
        for owner in [Some(Owner::App), Some(Owner::Windows), None] {
            let mut s = awake()?;
            let link = s.link.as_mut().unwrap();
            for target in [Target::Mouse, Target::Dock] {
                s.lighting.stop(link, target)?;
            }
            assert!(!s.lighting.has_sessions());
            let profile = Profile {
                lights: [(
                    4,
                    Light {
                        effect: 1,
                        rgb: [23; 3],
                        ..Light::for_zone(4)
                    },
                )]
                .into(),
                ..Default::default()
            };
            s.live
                .start_with_local_zones(link, &profile, None, 1 << 4)?;
            assert_eq!(link.read_light_raw(4, 0)?.0.rgb, [23; 3]);
            assert!(s.live.has_sessions() && s.scene_tokens().is_empty());
            verify_normal_exit(s, owner, false)?;
        }
        Ok(())
    })
}

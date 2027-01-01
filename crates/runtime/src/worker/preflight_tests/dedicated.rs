//! Inject a competing value after normal write verification. These tests
//! exercise the same session, route guards and refresh as a desktop request.
use super::*;
use crate::device::{
    Difference,
    SaveResult::{self, *},
};
use crate::simulation::mock_with_inventory;

mod queued;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Before,
    Check,
    Refresh,
}

struct Port<F> {
    io: Box<dyn Transport>,
    command: [u8; 4],
    phase: Phase,
    change: F,
}

impl<F: FnMut(Phase, [u8; 4], &mut [u8; 90]) -> Result<()>> Transport for Port<F> {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        self.command.copy_from_slice(&packet[6..10]);
        if packet[7] < 128 {
            self.phase = Phase::Check;
        } else if packet[6..8] == [11, 0x80] {
            // Tracking is the first optional reading in a full snapshot.
            self.phase = Phase::Refresh;
        }
        self.io.send(packet)
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.io.recv()?;
        (self.change)(self.phase, self.command, &mut reply)?;
        reply[88] = reply[2..88].iter().fold(0, |x, b| x ^ b);
        Ok(reply)
    }
}

fn inject(
    s: &mut Session,
    change: impl FnMut(Phase, [u8; 4], &mut [u8; 90]) -> Result<()> + 'static,
) {
    let Link { pid, io } = s.link.take().unwrap();
    s.link = Some(Link {
        pid,
        io: Box::new(Port {
            io,
            command: [0; 4],
            phase: Phase::Before,
            change,
        }),
    });
}

fn stored(area: Area, profile: Profile, fields: Fields) -> Job {
    Job::Edit(
        DOCK,
        EditTarget::Stored(Slot::named(1, "Default")),
        area,
        Box::new(profile),
        fields,
    )
}

fn updated(s: &mut Session, job: Job, expected: SaveResult) -> Result<Box<Snapshot>> {
    let (reply, _, write) = s.dispatch_editor(job, &|_| panic!("Unexpected reply"));
    let Reply::Updated(snapshot, message, ..) = reply? else {
        panic!("Expected refresh")
    };
    assert_eq!(write, None);
    assert_eq!(snapshot.save, Some(expected), "{message}");
    if !expected.verified() {
        assert!(
            !message.contains("verified") && !message.contains("checked"),
            "{message}"
        );
    }
    Ok(snapshot)
}

#[test]
fn live_edits_recheck_identity_after_the_last_setting_read() {
    for read in [[4, 0x86], [7, 0x83], [7, 0x81]] {
        let identity = Rc::new(std::cell::Cell::new(47));
        let (mut session, writes) = recording_session(two_slot_mouse_with_identity(
            Rc::new(std::cell::Cell::new(2)),
            false,
            identity.clone(),
        ));
        let replacement = identity.clone();
        inject(&mut session, move |_, command, _| {
            if command[..2] == read {
                replacement.set(48);
            }
            Ok(())
        });
        let job = Job::Edit(
            DOCK,
            EditTarget::Live(session.observed_key.clone().unwrap()),
            if read[0] == 4 {
                Area::Sensor
            } else {
                Area::Power
            },
            Box::new(Profile {
                stages: vec![[1600; 2]],
                active: 0,
                sleep: 420,
                low: 20,
                ..Default::default()
            }),
            Fields {
                dpi: read[0] == 4,
                sleep: read[1] == 0x83,
                low: read[1] == 0x81,
                ..Default::default()
            },
        );
        let (result, _, evidence) = session.dispatch_report(job);
        assert_eq!(identity.get(), 48);
        assert!(writes.borrow().is_empty(), "{read:?}: {writes:?}");
        assert!(result.is_err());
        assert_eq!(evidence, Some(WriteEvidence::NotSent));
    }
}

#[test]
fn dock_lighting_needs_no_mouse_header_and_cannot_authorize_a_mouse_edit() -> Result<()> {
    let (mut session, writes) =
        recording_session(two_slot_mouse(Rc::new(std::cell::Cell::new(2)), false));
    session.observed_key = None;
    inject(&mut session, |_, command, _| {
        if command[..2] == [5, 0x88] {
            anyhow::bail!("Mouse header unavailable")
        }
        Ok(())
    });
    let mut assignment = local_assignment(65);
    assignment.target = EditTarget::Dock(2);
    assert!(session.dispatch(Job::Assign(assignment, true)).is_err());
    let wrong = Job::Edit(
        DOCK,
        EditTarget::Dock(2),
        Area::Sensor,
        Box::default(),
        Fields {
            dpi: true,
            ..Default::default()
        },
    );
    assert!(session.dispatch(wrong).is_err());
    assert!(writes.borrow().is_empty());

    let snap = session.link.as_mut().unwrap().snapshot(false)?;
    assert!(snap.active_key().is_none());
    let mut profile = snap.editor(Target::Dock);
    let mut baseline = [(0, Light::default()); 4];
    baseline[0] = (DOCK_ZONE, snap.stored_lights[&DOCK_ZONE]);
    profile.lights.get_mut(&DOCK_ZONE).unwrap().level = 23;
    let job = Job::Edit(
        DOCK,
        EditTarget::Dock(2),
        Area::Lights,
        Box::new(profile),
        Fields {
            zones: 1 << DOCK_ZONE,
            baseline: Some(baseline),
            ..Default::default()
        },
    );
    assert!(matches!(session.dispatch(job)?, Reply::Updated(..)));
    assert_eq!(*writes.borrow(), [[15, 2], [15, 4]]);
    Ok(())
}

#[test]
fn power_uses_only_the_current_requested_fields_and_never_reuses_a_receipt() -> Result<()> {
    for pid in [WIRED, DONGLE, DOCK] {
        for (low, sleep, expected) in [
            (true, false, Different(Difference::Threshold(20, 5))),
            (false, true, Different(Difference::Sleep(420, 300))),
            (true, true, Unconfirmed),
        ] {
            let mut link = mock_with_inventory();
            link.pid = pid;
            let (mut session, _) = recording_session(link);
            inject(&mut session, move |phase, command, reply| {
                if phase == Phase::Refresh {
                    match command {
                        [7, 0x81 | 0x83, ..] if low && sleep => {
                            anyhow::bail!("Missing power value")
                        }
                        [7, 0x81, ..] => reply[8] = 13,
                        [7, 0x83, ..] => reply[8..10].copy_from_slice(&300u16.to_be_bytes()),
                        _ => {}
                    }
                }
                Ok(())
            });
            let profile = Profile {
                sleep: 420,
                low: 20,
                ..Default::default()
            };
            let job = Job::Edit(
                pid,
                EditTarget::Live(Slot::named(1, "Default")),
                Area::Power,
                Box::new(profile),
                Fields {
                    low,
                    sleep,
                    ..Default::default()
                },
            );
            let mut snap = updated(&mut session, job, expected)?;
            snap.update_polling(session.rate.map(PollingReading::Live));
            assert_eq!(snap.save, None);
            let Reply::Updated(fresh, ..) =
                session.dispatch(Job::ReadKeys(pid, BTreeMap::new()))?
            else {
                panic!("Expected button scan")
            };
            assert_eq!(fresh.save, None);
        }
    }
    Ok(())
}

#[test]
fn receiver_requires_the_requested_selectors_and_ignores_unrelated_banks() -> Result<()> {
    for (fault, expected) in [
        (0, Stored(1)),
        (1, Unconfirmed),
        (
            2,
            Different(Difference::Polling {
                requested: 500,
                live: 500,
                stored: Some((1, 1000)),
            }),
        ),
        (
            3,
            Different(Difference::Polling {
                requested: 500,
                live: 1000,
                stored: Some((1, 500)),
            }),
        ),
        (4, Live),
        (5, Unconfirmed),
    ] {
        let (mut session, writes) = recording_session(mock_with_inventory());
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh {
                match (fault, command) {
                    (1 | 4, [0, 0xc0, 1, _]) => anyhow::bail!("Saved rate unavailable"),
                    (2, [0, 0xc0, 1, _]) | (3, [0, 0xc0, 0, _]) => reply[9] = 8,
                    (5, [0, 0xc0, 0, _]) => reply[8] = 1,
                    _ => {}
                }
            }
            Ok(())
        });
        let p = Profile {
            hz: 500,
            ..Default::default()
        };
        let f = Fields {
            rate: true,
            stored_hz: Some(1000),
            ..Default::default()
        };
        let job = if fault == 4 {
            Job::Edit(
                DOCK,
                EditTarget::Live(Slot::named(1, "Default")),
                Area::Sensor,
                Box::new(p),
                f,
            )
        } else {
            stored(Area::Sensor, p, f)
        };
        updated(&mut session, job, expected)?;
        assert_eq!(writes.borrow().len(), if fault == 4 { 1 } else { 2 });
    }
    Ok(())
}

#[test]
fn a_policy_must_still_be_active_and_a_disabled_preference_is_not_a_device_save() -> Result<()> {
    for cap in [true, false] {
        for (enabled, stopped, expected) in [
            (true, false, AppRule),
            (true, true, Unconfirmed),
            (false, false, AppOnly),
        ] {
            let (mut session, writes) = recording_session(mock_with_inventory());
            inject(&mut session, move |phase, command, reply| {
                if stopped && phase == Phase::Refresh && command[..3] == [0, 0xc0, 0] {
                    reply[9] = 4;
                }
                Ok(())
            });
            let profile = Profile {
                low: 20,
                eco_hz: 500,
                eco: cap && enabled,
                smart: !cap && enabled,
                game_hz: 2000,
                ..Default::default()
            };
            let job = stored(
                if cap { Area::Power } else { Area::Sensor },
                profile,
                Fields {
                    policy: !cap,
                    cap,
                    ..Default::default()
                },
            );
            let Reply::Updated(s, message, ..) = session.dispatch(job)? else {
                panic!("Missing refresh")
            };
            assert_eq!(s.save, Some(expected));
            assert_eq!(message.contains("Automatic polling stopped"), stopped);
            assert!(!message.contains("verified"));
            assert!(writes.borrow().is_empty());
            if cap && enabled && !stopped {
                assert_eq!(s.profile.low, 5);
                assert_eq!(s.cap_threshold, Some(20));
            }
        }
    }
    Ok(())
}

#[test]
fn immediate_mismatch_does_not_outlive_a_failed_last_read_or_a_new_request() {
    for (fault, expected) in [
        (0, Some(WriteEvidence::NotSent)),
        (1, None),
        (
            2,
            Some(WriteEvidence::Dedicated(Difference::Threshold(20, 5))),
        ),
        (3, Some(WriteEvidence::Sent)),
    ] {
        let (mut session, writes) = recording_session(mock_with_inventory());
        let mut count = 0;
        inject(&mut session, move |phase, command, reply| {
            match (fault, phase, command) {
                (0, Phase::Before, [7, 0x81, ..]) => anyhow::bail!("No threshold baseline"),
                (1, Phase::Check, [7, 1, ..]) => anyhow::bail!("Lost SET acknowledgement"),
                (2 | 3, Phase::Check, [7, 0x81, ..]) => {
                    count += 1;
                    if fault == 3 && count == 5 {
                        anyhow::bail!("Final read failed")
                    }
                    reply[8] = 13;
                }
                _ => {}
            }
            Ok(())
        });
        let job = stored(
            Area::Power,
            Profile {
                low: 20,
                ..Default::default()
            },
            Fields {
                low: true,
                ..Default::default()
            },
        );
        let (result, _, evidence) = session.dispatch_report(job);
        assert!(result.is_err());
        assert_eq!(evidence, expected);
        assert_eq!(writes.borrow().len(), usize::from(fault != 0));
        let (read, _, evidence) = session.dispatch_report(Job::ReadKeys(DOCK, BTreeMap::new()));
        assert!(read.is_ok());
        assert_eq!(evidence, None);
    }
}

#[test]
fn stored_and_live_buttons_and_wheels_use_their_own_destinations() -> Result<()> {
    for stored in [false, true] {
        let target = if stored {
            EditTarget::Stored(Slot::named(1, "Default"))
        } else {
            EditTarget::Live(Slot::named(1, "Default"))
        };
        for button in [false, true] {
            let (mut session, writes) = recording_session(mock_with_inventory());
            inject(&mut session, |phase, command, reply| {
                if phase == Phase::Refresh {
                    match command {
                        [2, 0xa2, 0, _] => reply[9] = 1,
                        [2, 0x8c, 0, 65] => reply[11..18].copy_from_slice(&[2, 2, 0, 30, 0, 0, 0]),
                        _ => {}
                    }
                }
                Ok(())
            });
            let job = if button {
                Job::Assign(
                    Box::new(Assignment {
                        pid: DOCK,
                        target: target.clone(),
                        key: 65,
                        binding: Binding::new(ActionKind::Disabled),
                        name: None,
                        local: None,
                    }),
                    false,
                )
            } else {
                Job::Edit(
                    DOCK,
                    target.clone(),
                    Area::Wheel,
                    Box::new(Profile {
                        speed: 3,
                        ..Default::default()
                    }),
                    Fields {
                        speed: true,
                        ..Default::default()
                    },
                )
            };
            updated(
                &mut session,
                job,
                if stored {
                    Stored(1)
                } else {
                    Different(Difference::Other)
                },
            )?;
            assert_eq!(writes.borrow().len(), 1);
        }
        // A stored Preserve is a no-op. The same action on selector zero
        // resolves the saved report and must still agree with the final read.
        let (mut session, writes) = recording_session(mock_with_inventory());
        inject(&mut session, |phase, command, reply| {
            if phase == Phase::Refresh && command == [2, 0x8c, 0, 65] {
                reply[11..18].fill(0);
            }
            Ok(())
        });
        let job = Job::Assign(
            Box::new(Assignment {
                pid: DOCK,
                target,
                key: 65,
                binding: Binding::new(ActionKind::SavedSetting),
                name: None,
                local: None,
            }),
            false,
        );
        updated(
            &mut session,
            job,
            if stored {
                AppOnly
            } else {
                Different(Difference::Other)
            },
        )?;
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

fn local() -> profiles::Local {
    profiles::Local {
        pid: DOCK,
        from: Slot::named(1, "Default"),
        profile: Profile {
            active: 0,
            stages: vec![[1200; 2]],
            ..Default::default()
        },
        macros: vec![],
    }
}

// Exercise the desktop request boundary as well as the final device checks.
fn dispatch_edit(s: &mut Session, request: Request, sleeping: bool) -> Result<Reply> {
    let id = request.id;
    let (tx, rx) = channel();
    let accepted = s.preflight(request, (sleeping, 0), &|done, reply| {
        assert_eq!(done, id);
        tx.send(reply).unwrap()
    });
    let Some(request) = accepted else {
        let reply = rx.try_recv()?;
        assert!(rx.try_recv().is_err());
        return Ok(reply);
    };
    assert!(rx.try_recv().is_err());
    s.before_lighting_change(&request.job)?;
    on_unit(request.arrival, || {
        s.dispatch_editor(request.job, &|_| unreachable!()).0
    })
}

#[test]
fn local_zone_uses_the_live_read_even_when_the_editor_overlays_the_requested_color() -> Result<()> {
    for (fault, expected) in [
        (0, Live),
        (1, Different(Difference::Brightness(22, 100))),
        (2, Unconfirmed),
    ] {
        let (mut session, writes) = recording_session(mock_with_inventory());
        let Reply::Activated(_, snap, _) =
            session.dispatch(Job::Activate(Box::new(local()), false))?
        else {
            panic!("Local profile was not activated")
        };
        assert_eq!(snap.save, Some(Live));
        writes.borrow_mut().clear();
        let mut p = snap.editor(Target::Mouse);
        let mut baseline = [(0, Light::default()); 4];
        for (entry, (&id, &light)) in baseline.iter_mut().zip(&p.lights) {
            *entry = (id, light);
        }
        let next = Light {
            level: 22,
            effect: 1,
            rgb: [12, 34, 56],
            ..Default::default()
        };
        p.lights.insert(4, next);
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh && command == [15, 0x84, 0, 4] {
                match fault {
                    1 => reply[10] = 255,
                    2 => anyhow::bail!("Live brightness unavailable"),
                    _ => {}
                }
            }
            Ok(())
        });
        let job = Job::Edit(
            DOCK,
            EditTarget::Overlay(local().from),
            Area::Lights,
            Box::new(p),
            Fields {
                zones: 1 << 4,
                baseline: Some(baseline),
                ..Default::default()
            },
        );
        let after = updated(&mut session, job, expected)?;
        assert_eq!(after.profile.lights[&4], next);
        assert_eq!(after.stored_lights, snap.stored_lights);
        assert_eq!(*writes.borrow(), [[15, 2], [15, 4]]);
    }
    Ok(())
}

#[test]
fn live_activation_and_stored_stages_do_not_verify_one_another() -> Result<()> {
    for activation in [true, false] {
        let (mut session, _) = recording_session(mock_with_inventory());
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh {
                match command {
                    [4, 0x85, 0, _] if activation => reply[9..13].copy_from_slice(&[3, 32, 3, 32]),
                    [4, 0x86, 1, _] if !activation => {
                        reply[12..16].copy_from_slice(&[3, 32, 3, 32])
                    }
                    _ => {}
                }
            }
            Ok(())
        });
        let expected = Different(Difference::Dpi([1200; 2], [800; 2]));
        if activation {
            let Reply::Activated(_, snap, _) =
                session.dispatch(Job::Activate(Box::new(local()), false))?
            else {
                panic!("No activation reply")
            };
            assert_eq!(snap.save, Some(expected));
        } else {
            updated(
                &mut session,
                stored(
                    Area::Sensor,
                    local().profile,
                    Fields {
                        dpi: true,
                        ..Default::default()
                    },
                ),
                expected,
            )?;
        }
    }
    let (mut session, _) = recording_session(mock_with_inventory());
    inject(&mut session, |phase, command, _| {
        if phase == Phase::Refresh && command[..2] == [4, 0x86] {
            anyhow::bail!("Missing stage table")
        }
        Ok(())
    });
    updated(
        &mut session,
        stored(
            Area::Sensor,
            local().profile,
            Fields {
                dpi: true,
                ..Default::default()
            },
        ),
        Unconfirmed,
    )?;
    Ok(())
}

#[test]
fn pending_sleep_blocks_the_queued_color_transfer_and_its_early_restoration() -> Result<()> {
    let (mut state, writes) = recording_session(mock_with_inventory());
    let unit = crate::catalog::units::Unit::new(DOCK, b"receiver", 1);
    state.usb.push(DOCK);
    state.arrivals.insert(DOCK, unit);
    let p = Profile {
        lights: [(
            4,
            Light {
                level: 22,
                effect: 1,
                ..Default::default()
            },
        )]
        .into(),
        ..Default::default()
    };
    let request = || Request {
        id: RequestId(1),
        arrival: Some(unit),
        job: Job::Apply(
            Area::Lights,
            Box::new(p.clone()),
            ApplyInputs {
                bank: Some((DOCK, Slot::named(1, "Default"))),
                ..Default::default()
            },
        ),
    };
    assert!(state.current_request(&request()));
    let sleep = Profile {
        options: LightOptions {
            sleep_off: true,
            ..Default::default()
        },
        ..p.clone()
    };
    let link = state.link.as_mut().unwrap();
    state.lighting.enable(link, &sleep)?;
    #[cfg(target_os = "linux")]
    let post = state.adaptive.simulate_power();
    #[cfg(target_os = "linux")]
    {
        let (delay, _) = std::os::unix::net::UnixStream::pair()?;
        post(Some(delay.into()));
        state.linux_power(false, PowerCheck::Running, &|_| ())?;
    }
    #[cfg(not(target_os = "linux"))]
    state
        .lighting
        .power_event(link, PowerEvent::Sleep, |_, _| Ok(()))?;
    assert_eq!(state.link.as_mut().unwrap().read_light_raw(4, 0)?.1, 0);
    writes.borrow_mut().clear();
    let desktop = cfg!(not(target_os = "linux"));
    let reply = dispatch_edit(&mut state, request(), desktop)?;
    assert!(
        writes.borrow().is_empty(),
        "Unexpected SETs {:?}",
        writes.borrow()
    );
    assert!(matches!(reply, Reply::Error(e) if e == LIGHTING_PAUSED));
    assert!(state.lighting.sleeping(Target::Mouse));
    assert_eq!(state.link.as_mut().unwrap().read_light_raw(4, 0)?.1, 0);

    // Reissuing the same settings after wake must reach the stored bank.
    #[cfg(target_os = "linux")]
    {
        post(None);
        state.linux_power(false, PowerCheck::Running, &|_| ())?;
    }
    #[cfg(not(target_os = "linux"))]
    state.lighting.power_event(
        state.link.as_mut().unwrap(),
        PowerEvent::Wake,
        |_, _| Ok(()),
    )?;
    writes.borrow_mut().clear();
    assert!(matches!(
        dispatch_edit(&mut state, request(), false)?,
        Reply::Updated(..)
    ));
    assert!(!writes.borrow().is_empty());
    let (stored, _) = state.link.as_mut().unwrap().read_light_raw(4, 1)?;
    assert_eq!(stored.level, p.lights[&4].level);
    assert_eq!(stored.effect, p.lights[&4].effect);
    Ok(())
}

#[test]
fn native_dimming_dock_effects_and_explicit_applies_are_checked_separately() -> Result<()> {
    for (fault, expected) in [(0, Different(Difference::Other)), (1, Unconfirmed)] {
        let (mut session, _) = recording_session(mock_with_inventory());
        let mut p = Profile::default();
        p.options.dim = false;
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh && command[..3] == [7, 0x93, 1] {
                if fault == 1 {
                    anyhow::bail!("Dimming read failed")
                }
                reply[9] = 1;
            }
            Ok(())
        });
        let job = stored(
            Area::Lights,
            p,
            Fields {
                dim: true,
                native_dim: Some((true, 1)),
                ..Default::default()
            },
        );
        updated(&mut session, job, expected)?;
    }
    for (id, effect, expected) in [
        (4, 1, Different(Difference::Brightness(22, 100))),
        (DOCK_ZONE, 1, Different(Difference::Brightness(22, 100))),
        (DOCK_ZONE, 8, AppRule),
    ] {
        let (mut session, _) = recording_session(mock_with_inventory());
        let p = Profile {
            target: if id == DOCK_ZONE {
                Target::Dock
            } else {
                Target::Mouse
            },
            lights: [(
                id,
                Light {
                    level: 22,
                    effect,
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        };
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh && command == [15, 0x84, 1, id] {
                reply[10] = 255;
            }
            Ok(())
        });
        updated(
            &mut session,
            Job::Apply(
                Area::Lights,
                Box::new(p),
                ApplyInputs {
                    bank: (id != DOCK_ZONE).then(|| (DOCK, Slot::named(1, "Default"))),
                    ..Default::default()
                },
            ),
            expected,
        )?;
    }
    Ok(())
}

#[test]
fn an_unrelated_missing_setting_or_stopped_rule_keeps_the_actual_power_result() -> Result<()> {
    let (mut session, _) = recording_session(mock_with_inventory());
    session.policy = Some(RatePolicy::default_bank(Profile {
        smart: true,
        ..Default::default()
    }));
    inject(&mut session, |phase, command, reply| {
        if phase == Phase::Refresh {
            match command {
                [7, 0x81, ..] => anyhow::bail!("No battery threshold"),
                [0, 0xc0, 0, _] => reply[9] = 4,
                _ => {}
            }
        }
        Ok(())
    });
    let job = stored(
        Area::Power,
        Profile {
            sleep: 420,
            ..Default::default()
        },
        Fields {
            sleep: true,
            ..Default::default()
        },
    );
    let Reply::Updated(snapshot, message, ..) = session.dispatch(job)? else {
        panic!("No refresh")
    };
    assert_eq!(snapshot.save, Some(Matched));
    assert!(!snapshot.complete(Area::Power));
    assert!(message.ends_with(" Automatic polling stopped. Check the original profile's rate."));
    assert!(session.policy.is_none());
    Ok(())
}

#[test]
fn tracking_needs_its_own_final_read_even_with_a_successful_immediate_check() -> Result<()> {
    for (last, expected) in [
        (Some(2), Matched),
        (Some(0), Different(Difference::Other)),
        (None, Unconfirmed),
    ] {
        let (mut session, writes) = recording_session(mock_with_inventory());
        let mut modes = 0;
        inject(&mut session, move |_, command, reply| {
            let values: &[u8] = match command {
                [11, 0x80, ..] => &[1, 4],
                [11, 0x83, ..] => &[0, 4, 1],
                [11, 0x8b, ..] => {
                    modes += 1;
                    let level = match modes {
                        1 => 1,
                        2 => 2,
                        _ => last.context("Missing tracking mode")?,
                    };
                    &[0, 4, 1, level]
                }
                _ => return Ok(()),
            };
            reply[5] = values.len() as u8;
            reply[8..8 + values.len()].copy_from_slice(values);
            Ok(())
        });
        let old = Tracking::default();
        let next = Tracking {
            lift: 100,
            ..old.clone()
        };
        updated(&mut session, Job::Tracking(DOCK, old, next), expected)?;
        assert_eq!(*writes.borrow(), [[11, 3], [11, 11]]);
    }
    Ok(())
}

#[test]
fn a_receiver_replacement_cannot_confirm_a_same_pid_mouse_edit() {
    struct Receiver {
        io: Box<dyn Transport>,
        changed: bool,
    }
    impl Transport for Receiver {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            use crate::pairing::{DOCK_PRO, HYPERPOLLING};
            Some((if self.changed { DOCK_PRO } else { HYPERPOLLING }, false))
        }
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.changed |= packet[6..8] == [11, 0x80];
            self.io.send(packet)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.io.recv()
        }
    }
    let (mut session, writes) = recording_session(mock_with_inventory());
    let io = session.link.take().unwrap().io;
    session.link = Some(Link {
        pid: DONGLE,
        io: Box::new(Receiver { io, changed: false }),
    });
    session.rate = Some(session.link.as_mut().unwrap().polling().unwrap());
    let job = Job::Edit(
        DONGLE,
        EditTarget::Live(Slot::named(1, "Default")),
        Area::Power,
        Box::new(Profile {
            low: 20,
            ..Default::default()
        }),
        Fields {
            low: true,
            ..Default::default()
        },
    );
    let (result, _, evidence) = session.dispatch_report(job);
    assert!(result.is_err());
    assert_eq!(evidence, Some(WriteEvidence::Sent));
    assert!(session.observed_key.is_none());
    assert_eq!(*writes.borrow(), [[7, 1]]);
}

#[test]
fn a_malformed_wheel_reply_cannot_confirm_a_clamped_value() -> Result<()> {
    let (mut session, _) = recording_session(mock_with_inventory());
    inject(&mut session, |phase, command, reply| {
        if phase == Phase::Refresh && command[..2] == [2, 0xa2] {
            reply[9] = 255;
        }
        Ok(())
    });
    let job = Job::Edit(
        DOCK,
        EditTarget::Live(Slot::named(1, "Default")),
        Area::Wheel,
        Box::new(Profile {
            speed: 4,
            ..Default::default()
        }),
        Fields {
            speed: true,
            ..Default::default()
        },
    );
    updated(&mut session, job, Unconfirmed)?;
    Ok(())
}

#[test]
fn a_missing_active_mode_bit_cannot_be_repaired_into_a_verified_save() -> Result<()> {
    for (requested, reported) in [(1, 0), (3, 2)] {
        let (mut session, writes) = recording_session(mock_with_inventory());
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh && command[..3] == [0x15, 0x8b, 0] {
                // The active mode is tactile (bit 0). Only the editor may
                // infer that the bit should also be set in the mask.
                reply[9] = reported;
            }
            Ok(())
        });
        let job = Job::Edit(
            DOCK,
            EditTarget::Live(Slot::named(1, "Default")),
            Area::Wheel,
            Box::new(Profile {
                enabled: requested,
                ..Default::default()
            }),
            Fields {
                modes: true,
                ..Default::default()
            },
        );
        let snap = updated(&mut session, job, Unconfirmed)?;
        assert!(!snap.complete(Area::Wheel));
        assert_eq!(*writes.borrow(), [[0x15, 0x0b]]);
    }
    Ok(())
}

#[test]
fn a_slot_change_observed_during_polling_invalidates_the_whole_refresh() {
    for (pid, changed_at) in [(DOCK, 2), (WIRED, 2), (WIRED, 3), (DONGLE, 2), (DONGLE, 3)] {
        let mut link = mock_with_inventory();
        link.pid = pid;
        let (mut session, writes) = recording_session(link);
        let mut slot_reads = 0;
        inject(&mut session, move |phase, command, reply| {
            if phase == Phase::Refresh {
                if command[..2] == [5, 0x84] {
                    slot_reads += 1;
                    if slot_reads >= changed_at {
                        reply[8] = 2;
                    }
                } else if command[..2] == [0, 0x8e] {
                    reply[8] = command[2];
                }
            }
            Ok(())
        });
        let job = Job::Edit(
            pid,
            EditTarget::Live(Slot::named(1, "Default")),
            Area::Wheel,
            Box::new(Profile {
                speed: 3,
                ..Default::default()
            }),
            Fields {
                speed: true,
                ..Default::default()
            },
        );
        let (result, _, evidence) = session.dispatch_report(job);
        assert!(result.is_err(), "{pid:04X} slot read #{changed_at}");
        assert_eq!(evidence, Some(WriteEvidence::Sent));
        assert!(session.observed_slot.is_none());
        assert!(session.observed_key.is_none());
        assert_eq!(*writes.borrow(), [[2, 0x22]]);
    }
}

#[test]
fn a_failed_power_refresh_cannot_arm_a_new_automatic_polling_write() {
    let (mut session, writes) = recording_session(mock_with_inventory());
    let mut failed = false;
    inject(&mut session, move |phase, command, reply| {
        if !failed && phase == Phase::Refresh && command[..3] == [4, 0x85, 0] {
            failed = true;
            anyhow::bail!("Cannot complete snapshot")
        }
        if command[..2] == [7, 0x80] {
            reply[9] = 26;
        }
        Ok(())
    });
    let job = stored(
        Area::Power,
        Profile {
            low: 20,
            eco: true,
            eco_hz: 500,
            ..Default::default()
        },
        Fields {
            cap: true,
            ..Default::default()
        },
    );
    let (reply, _, evidence) = session.dispatch_report(job);
    assert!(reply.is_err());
    assert_eq!(evidence, Some(WriteEvidence::NotSent));
    assert!(writes.borrow().is_empty());
    // The simulated battery is below the requested cap threshold.
    assert!(matches!(
        session.tick(),
        Some(Reply::Tick(
            Some(10),
            crate::catalog::Charge::Known(false),
            ..
        ))
    ));
    assert!(
        writes.borrow().is_empty(),
        "unexpected SETs: {:?}",
        writes.borrow()
    );
    assert!(session.policy.is_none());
}

#[test]
fn a_disputed_threshold_cannot_arm_a_new_cap() -> Result<()> {
    let (mut session, writes) = recording_session(mock_with_inventory());
    inject(&mut session, |phase, command, reply| {
        if phase == Phase::Refresh {
            match command[..2] {
                [7, 0x81] => reply[8] = 13,
                [7, 0x80] => reply[9] = 26,
                _ => {}
            }
        }
        Ok(())
    });
    let job = stored(
        Area::Power,
        Profile {
            low: 20,
            eco: true,
            eco_hz: 500,
            ..Default::default()
        },
        Fields {
            low: true,
            cap: true,
            ..Default::default()
        },
    );
    let snap = updated(&mut session, job, Different(Difference::Threshold(20, 5)))?;
    session.tick();
    assert_eq!(*writes.borrow(), [[7, 1]]);
    assert!(session.policy.is_none());
    assert_eq!(snap.cap_threshold, None);
    assert!(!snap.profile.eco);
    Ok(())
}

#[test]
fn a_disputed_desktop_rate_cannot_arm_an_automatic_override() -> Result<()> {
    let (mut session, writes) = recording_session(mock_with_inventory());
    session.policy = Some(RatePolicy::default_bank(Profile {
        eco: true,
        low: 20,
        eco_hz: 125,
        ..Default::default()
    }));
    inject(&mut session, |phase, command, reply| {
        if phase == Phase::Refresh {
            match command {
                [0, 0xc0, 1, _] => reply[9] = 8,
                [7, 0x80, ..] => reply[9] = 26,
                _ => {}
            }
        }
        Ok(())
    });
    let job = stored(
        Area::Sensor,
        Profile {
            hz: 500,
            ..Default::default()
        },
        Fields {
            rate: true,
            stored_hz: Some(1000),
            ..Default::default()
        },
    );
    let snap = updated(
        &mut session,
        job,
        Different(Difference::Polling {
            requested: 500,
            live: 500,
            stored: Some((1, 1000)),
        }),
    )?;
    session.tick();
    session.restore_rate()?;
    assert_eq!(*writes.borrow(), [[0, 0x40], [0, 0x40]]);
    assert!(session.policy.is_none());
    assert_eq!(snap.cap_threshold, None);
    Ok(())
}

//! The sample and timeline share a reservation with the paired editor.
//! Exercise the normal worker and release logic with a synthetic owner.
use super::super::*;
use crate::catalog::{Change, Value, ble::headset_lighting::Monitor};
use crate::worker::Request;

const IDS: [u16; 6] = [0x0309, 0x0530, 0x0534, 0x0562, 0x057e, 0x057f];
const RESTORE: [u8; 4] = [192, 0, 1, 1];

fn paired(unit: Unit) -> Session {
    let mut session = Session {
        usb: vec![unit.pid],
        arrivals: [(unit.pid, unit)].into(),
        ..Default::default()
    };
    session.reconcile_device_lighting();
    session
}

#[test]
fn manual_check_needs_one_direct_current_paired_editor() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    for pid in IDS {
        let unit = Monitor::paired(pid);
        let mut session = paired(unit);
        let request = || Request {
            id: RequestId(12),
            job: Job::ReviewHeadsetLighting(unit, 7),
            arrival: Some(unit),
        };
        assert_eq!(request().job.arrival_pid(), Some(pid));
        assert!(!request().job.writes_lighting());
        assert!(session.catalog_lighting_scope(pid, Some(unit)).is_err());
        assert!(session.check_headset(unit).is_ok());
        let checked = session
            .preflight(request(), (false, 7), &|_, _| panic!())
            .unwrap();
        let (result, _, _) = session.dispatch_editor(checked.job, &|_| panic!());
        assert!(
            matches!(result?,Reply::HeadsetLighting(id,Err(e)) if id==pid && e=="Read Bluetooth controls again")
        );
        for power in [(true, 7), (false, 8)] {
            let rejected = std::cell::Cell::new(false);
            assert!(session.preflight(request(),power,&|_,reply| {
                assert!(matches!(reply,Reply::HeadsetLighting(id,Err(e)) if id==pid && e=="Check headset lighting again."));
                rejected.set(true);
            }).is_none());
            assert!(rejected.get());
        }
        for replacement in [Unit::paired(pid, b"other"), Unit::new(pid, b"usb", 1)] {
            let mut other = request();
            other.arrival = Some(replacement);
            assert!(!session.current_request(&other));
            session.arrivals.insert(pid, replacement);
            assert!(!session.current_request(&request()));
            assert!(session.check_headset(unit).is_err());
            session.arrivals.insert(pid, unit);
        }
        session.radios.insert(pid, DOCK);
        assert!(!session.current_request(&request()));
        session.radios.clear();
        session.usb.push(pid);
        assert!(!session.current_request(&request()));
        session.usb.clear();
        assert!(!session.current_request(&request()));
    }
    for pid in [0x05aa, 0x0589, 0x056d, 0x0f36, 0x051a, 0x00e9] {
        let unit = Unit::paired(pid, b"paired");
        assert!(paired(unit).check_headset(unit).is_err());
    }
    Ok(())
}

#[test]
fn queued_color_tests_and_playback_recheck_arrival_power_permission_and_editor() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    for pid in IDS {
        let unit = Monitor::paired(pid);
        let other = Unit::paired(pid, b"replacement");
        for play in [false, true] {
            for event in ["sleep", "wake", "swap", "revoked", "disabled", "editor"] {
                let mut state = paired(unit);
                let (mut monitor, review) = Monitor::check(pid, 7)?;
                let job = if play {
                    Job::PlayHeadset {
                        sample: monitor.test_colors(review)?,
                        token: 17,
                        timeline: Box::default(),
                    }
                } else {
                    Job::TestHeadsetColors(review)
                };
                let before = monitor.writes();
                let request = Request {
                    id: RequestId(17),
                    arrival: Some(unit),
                    job,
                };
                assert_eq!(request.job.arrival_pid(), Some(pid));
                assert!(request.job.writes_lighting());
                for release in [LightingRelease::All, LightingRelease::Device(unit)] {
                    assert!(release.cancel_submission(&request.job, Some(unit)));
                    assert!(release.cancel_request(&request, &state));
                }
                assert!(!LightingRelease::Device(other).cancel_request(&request, &state));
                let power = match event {
                    "sleep" => (true, 7),
                    "wake" => (false, 8),
                    "swap" => {
                        state.arrivals.insert(pid, other);
                        (false, 7)
                    }
                    _ => (false, 7),
                };
                let failure = |reply| match reply {
                    Reply::HeadsetTest(id, Err(e)) if !play && id == pid => e,
                    Reply::Scene(Err(e)) if play => e,
                    _ => panic!("unexpected headset reply for {event}"),
                };
                let rejected = std::cell::Cell::new(false);
                let checked = state.preflight(request, power, &|_, reply| {
                    let expected = if event == "swap" {
                        "The device reconnected. Read the settings again."
                    } else {
                        "Check headset lighting again."
                    };
                    assert_eq!(failure(reply), expected);
                    rejected.set(true);
                });
                if matches!(event, "sleep" | "wake" | "swap") {
                    assert!(checked.is_none() && rejected.get());
                } else {
                    // The master grant may change after the worker dequeues
                    // an action. Even with permission, another editor's
                    // one-use approval cannot start this worker's player.
                    let job = checked.unwrap().job;
                    match event {
                        "disabled" => state.manage_lighting(false),
                        "revoked" => state.lighting_revoked.store(true, Ordering::Release),
                        _ => {}
                    }
                    let (reply, _, _) = state.dispatch_editor(job, &|_| panic!());
                    let expected = if event == "editor" {
                        "Read Bluetooth controls again"
                    } else {
                        scenes::MANAGEMENT_DISABLED
                    };
                    assert_eq!(failure(reply?), expected);
                }
                assert!(!state.panels.has_headset());
                assert_eq!(monitor.writes(), before);
            }
        }
    }
    Ok(())
}

#[test]
fn headset_playback_defers_optional_battery_queries_on_the_same_worker() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    let peer = Unit::paired(0xe9, b"mouse");
    for pid in IDS {
        let mut state = paired(Monitor::paired(pid));
        state.arrivals.insert(peer.pid, peer);
        assert_eq!(state.paired_battery_arrival(peer.pid), Some(peer));
        let monitor = Monitor::start(&mut state.panels, pid)?;
        assert_eq!(state.paired_battery_arrival(peer.pid), None);
        state.panels.stop_headset()?;
        assert_eq!(monitor.writes().last().unwrap(), &RESTORE);
        assert_eq!(state.paired_battery_arrival(peer.pid), Some(peer));
    }
    Ok(())
}

#[test]
fn paired_scan_cannot_redistribute_a_live_headset_before_its_restore() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    for pid in IDS {
        let unit = Monitor::paired(pid);
        let mut state = paired(unit);
        let monitor = Monitor::start(&mut state.panels, pid)?;
        let request = || Request {
            id: RequestId(91),
            arrival: None,
            job: Job::ScanBluetooth,
        };
        let rejected = std::cell::Cell::new(false);
        let before = monitor.writes();
        let scan = state.preflight(request(), (false, 0), &|id, reply| {
            assert_eq!(id, RequestId(91));
            assert!(matches!(reply, Reply::Error(reason)
                if reason == "Stop Bluetooth headset lighting before scanning again."));
            rejected.set(true);
        });
        assert!(scan.is_none() && rejected.get());
        assert!(state.panels.headset_playing(unit));
        assert_eq!(monitor.writes(), before);
        state.stop_group(17, Some(Output::Product(pid)))?;
        assert_eq!(monitor.writes().last().unwrap(), &RESTORE);
        assert!(
            state
                .preflight(request(), (false, 0), &|_, _| unreachable!())
                .is_some()
        );
    }
    Ok(())
}

#[test]
fn bluetooth_outage_releases_only_the_original_verified_player() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    for pid in IDS {
        let unit = Monitor::paired(pid);
        for event in ["same", "other", "handoff", "revoked"] {
            let mut state = paired(unit);
            let monitor = Monitor::start(&mut state.panels, pid)?;
            let mut expected = monitor.writes();
            match event {
                "same" => expected.push(RESTORE.to_vec()),
                "other" => {
                    state.arrivals.insert(pid, Unit::paired(pid, b"another"));
                }
                "handoff" => monitor.handoff(),
                "revoked" => state.lighting_revoked.store(true, Ordering::Release),
                _ => unreachable!(),
            }
            let update = state.scan_usb(crate::catalog::units::Discovery {
                bluetooth_unavailable: true,
                ..Default::default()
            });
            assert!(update.bluetooth_unavailable);
            assert_eq!(update.headset_warning.is_none(), event == "same");
            assert!(update.usb.is_empty() && update.arrivals.is_empty());
            assert!(!state.panels.has_headset());
            assert_eq!(monitor.writes(), expected, "{pid:04X} {event}");
        }
    }
    Ok(())
}

#[test]
fn stop_brightness_and_global_release_restore_only_the_current_owned_headset() -> Result<()> {
    for pid in IDS {
        for action in 0..9 {
            let policy = scenes::DeviceLighting::default();
            let _guard = scenes::install_device_lighting(policy.clone());
            let unit = Monitor::paired(pid);
            let mut state = paired(unit);
            let deadline = Instant::now() + Duration::from_secs(3);
            let m = Monitor::start(&mut state.panels, pid)?;
            let output = Output::Product(pid);
            assert!(state.check_headset(unit).is_err());
            assert_eq!(state.scene_tokens().get(&output), Some(&17));
            state.stop_group(16, Some(output))?;
            state.stop_group(17, Some(Output::Mouse))?;
            for unavailable in [
                LightingRelease::Device(unit),
                LightingRelease::Reset(pid, unit),
            ] {
                assert!(
                    state
                        .release_local_lighting(&unavailable, deadline, false)
                        .is_err()
                );
            }
            assert!(
                state
                    .release_local_lighting(&LightingRelease::All, deadline, true)
                    .is_err()
            );
            assert_eq!(m.writes().len(), 2);
            match action {
                0 => state.stop_group(17, Some(output))?,
                1 => state.release_local_lighting(&LightingRelease::All, deadline, false)?,
                2 => state.before_lighting_change(&Job::Change(Change {
                    pid,
                    control: Control::BluetoothLight,
                    previous: Value::Brightness(123),
                    next: Value::Brightness(91),
                }))?,
                3 => state.panels.stop_headset()?,
                4 => {
                    m.handoff();
                    assert!(
                        state
                            .release_local_lighting(&LightingRelease::All, deadline, false)
                            .is_err()
                    );
                }
                5 => {
                    let replacement = Unit::paired(pid, b"other");
                    state.arrivals.insert(pid, replacement);
                    state.reconcile_device_lighting();
                    assert!(state.stop_group(17, Some(output)).is_err());
                }
                6 => {
                    policy.update(&[unit.folder()].into()).unwrap();
                    state.reconcile_device_lighting();
                }
                7 => state.manage_lighting(false),
                _ => {
                    assert!(
                        state
                            .release_local_lighting(&LightingRelease::All, Instant::now(), false)
                            .is_err()
                    );
                    state.manage_lighting(false);
                }
            }
            assert_eq!(m.writes().len(), if action < 4 { 3 } else { 2 });
            assert_eq!(m.writes().last().unwrap() == &RESTORE, action < 4);
            assert!(state.scene_tokens().is_empty());
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn wake_never_probes_a_paired_subscription_as_a_usb_owner() -> Result<()> {
    let _guard = scenes::install_device_lighting(Default::default());
    for pid in IDS {
        let unit = Monitor::paired(pid);
        let mut state = paired(unit);
        let m = Monitor::start(&mut state.panels, pid)?;
        assert!(state.has_lighting_restorations());
        let mut fresh = crate::catalog::units::Discovery {
            usb: vec![pid],
            arrivals: [(pid, unit)].into(),
            ..Default::default()
        };
        let scan = |ids: &[u16], _: &BTreeMap<u16, Unit>| {
            assert!(ids.is_empty());
            Default::default()
        };
        assert_eq!(state.recheck_lighting(&fresh, scan), [pid]);
        fresh
            .arrivals
            .insert(pid, Unit::paired(pid, b"replacement"));
        let safe = state.recheck_lighting(&fresh, scan);
        assert!(safe.is_empty());
        state.retain_lighting(&safe);
        state.panels.headset_power(false, 8)?;
        assert_eq!(m.writes().len(), 2);
    }
    Ok(())
}

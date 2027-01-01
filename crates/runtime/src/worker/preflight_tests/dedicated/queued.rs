//! The worker must reject stale snapshots before handing back live DPI
//! or starting writes. Use the same arrival selection as the desktop.
use super::*;
use crate::catalog::units::Unit;
use std::cell::Cell;

#[test]
fn a_dock_apply_keeps_the_reviewed_dock_even_without_a_mouse_header() -> Result<()> {
    let (mut s, writes) = recording_session(two_slot_mouse(Rc::new(Cell::new(2)), false));
    inject(&mut s, |_, command, _| {
        if command[..2] == [5, 0x88] {
            anyhow::bail!("Mouse header unavailable")
        }
        Ok(())
    });
    let unit = |generation| Unit::new(DOCK, b"port", generation);
    s.arrivals.insert(DOCK, unit(2));
    s.usb.push(DOCK);
    s.observed_key = None;
    let request = |generation| {
        let p = Profile {
            target: Target::Dock,
            lights: [(
                DOCK_ZONE,
                Light {
                    level: 21,
                    ..Light::for_zone(DOCK_ZONE)
                },
            )]
            .into(),
            ..Default::default()
        };
        let job = Job::Apply(Area::Lights, Box::new(p), Default::default());
        Request {
            id: RequestId(10),
            arrival: job.arrival_pid().map(|_| unit(generation)),
            job,
        }
    };
    let reply = dispatch_edit(&mut s, request(1), false)?;
    assert!(writes.borrow().is_empty(), "unexpected writes: {writes:?}");
    assert!(matches!(reply, Reply::Error(_)));
    assert!(matches!(
        dispatch_edit(&mut s, request(2), false)?,
        Reply::Updated(..)
    ));
    assert_eq!(*writes.borrow(), [[15, 2], [15, 4]]);
    let (stored, _) = s.link.as_mut().unwrap().read_light_raw(DOCK_ZONE, 1)?;
    assert_eq!(stored.level, 21);
    Ok(())
}

#[test]
fn an_unidentified_mouse_edit_cannot_adopt_a_new_arrival_with_the_same_bank() -> Result<()> {
    let unit = Unit::new(DOCK, b"receiver", 1);
    let request = |arrival| Request {
        id: RequestId(8),
        arrival,
        job: stored(
            Area::Sensor,
            local().profile,
            Fields {
                dpi: true,
                ..Default::default()
            },
        ),
    };
    // The existing direct handle can predate the first USB inventory.
    let (mut original, initial) = recording_session(mock_with_inventory());
    assert!(matches!(
        dispatch_edit(&mut original, request(None), false)?,
        Reply::Updated(..)
    ));
    assert_eq!(*initial.borrow(), [[4, 6], [4, 5]]);
    let (mut s, writes) = recording_session(mock_with_inventory());
    s.usb.push(DOCK);
    s.arrivals.insert(DOCK, unit);
    let reply = dispatch_edit(&mut s, request(None), false)?;
    assert!(writes.borrow().is_empty(), "unexpected writes: {writes:?}");
    assert!(matches!(reply, Reply::Error(_)));
    assert!(matches!(
        dispatch_edit(&mut s, request(Some(unit)), false)?,
        Reply::Updated(..)
    ));
    assert_eq!(*writes.borrow(), [[4, 6], [4, 5]]);
    Ok(())
}

fn check_clutch(s: &Session, job: Job, current: bool) {
    let rejected: fn(Reply) -> bool = match job {
        Job::Switch(_) => |reply| matches!(reply, Reply::Switched(Err(_))),
        Job::Sensitivity(_) => |reply| matches!(reply, Reply::Sensitivity(Err(_))),
        _ => |reply| matches!(reply, Reply::Error(_)),
    };
    let request = Request {
        id: RequestId(7),
        arrival: job.arrival_pid().and_then(|pid| s.arrival(pid)),
        job,
    };
    let finished = Cell::new(false);
    let accepted = s.preflight(request, (false, 0), &|id, reply| {
        assert_eq!(id, RequestId(7));
        assert!(rejected(reply));
        assert!(!finished.replace(true));
    });
    assert_eq!(accepted.is_some_and(|r| r.job.ends_clutch(WIRED)), current);
    assert_eq!(finished.get(), !current);
}

#[test]
fn power_settings_follow_the_connection_even_when_the_profile_does_not_matter() -> Result<()> {
    let (mut s, writes) = recording_session(mock_with_inventory());
    for pid in [DOCK, WIRED] {
        s.usb.push(pid);
        s.arrivals.insert(pid, Unit::new(pid, b"test", 1));
    }
    let request = |pid| Request {
        id: RequestId(11),
        arrival: s.arrival(pid),
        job: Job::Apply(
            Area::Power,
            Box::new(Profile {
                sleep: 480,
                low: 10,
                ..Default::default()
            }),
            ApplyInputs {
                bank: Some((pid, Slot::named(2, "Previous"))),
                ..Default::default()
            },
        ),
    };
    let stale = request(WIRED);
    let current = request(DOCK);
    let reply = dispatch_edit(&mut s, stale, false)?;
    assert!(writes.borrow().is_empty(), "unexpected writes: {writes:?}");
    assert!(matches!(reply, Reply::Error(_)));
    assert!(matches!(
        dispatch_edit(&mut s, current, false)?,
        Reply::Updated(..)
    ));
    assert_eq!(*writes.borrow(), [[7, 3], [7, 1]]);
    Ok(())
}

#[test]
fn a_mouse_apply_requires_the_reviewed_connection_and_bank_before_releasing_dpi() {
    let (mut s, _) = recording_session(mock_with_inventory());
    for pid in [DOCK, WIRED] {
        s.arrivals.insert(pid, Unit::new(pid, b"test", 1));
    }
    for pid in [None, Some(WIRED), Some(DOCK)] {
        let job = Job::Apply(
            Area::Sensor,
            Box::new(local().profile),
            ApplyInputs {
                bank: pid.map(|pid| (pid, Slot::named(1, "Default"))),
                ..Default::default()
            },
        );
        check_clutch(&s, job, pid == Some(DOCK));
    }
}

#[test]
fn replacing_a_mouse_bank_keeps_its_new_dpi_clutch_until_a_current_request() -> Result<()> {
    let identity = Rc::new(Cell::new(47));
    let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
        Rc::new(Cell::new(2)),
        false,
        identity.clone(),
    ));
    let unit = Unit::new(DOCK, b"receiver", 1);
    s.arrivals.insert(DOCK, unit);
    let reviewed = s.observed_key.clone().unwrap();
    // A refresh reaches the worker before the old confirmation closes.
    identity.set(48);
    s.observed_key = Some(s.link.as_mut().unwrap().mouse_key(2)?);
    assert_ne!(s.observed_key.as_ref(), Some(&reviewed));
    let switch = |from| {
        Job::Switch(profiles::Switch {
            pid: DOCK,
            target: Slot::named(1, "Default"),
            from: Some(from),
            mouse: true,
            temporary: true,
            resume_only: false,
            rule: None,
            overlay: None,
        })
    };
    // A legacy link can carry a label without an ID. The worker still
    // verifies both live banks before making a temporary switch.
    check_clutch(&s, switch(Slot::named(2, &reviewed.label)), true);
    check_clutch(&s, switch(Slot::named(2, "Other")), false);
    for key in [reviewed, s.observed_key.clone().unwrap()] {
        let current = s.observed_key.as_ref() == Some(&key);
        let mut activation = local();
        activation.from = key.clone();
        for job in [
            Job::Edit(
                DOCK,
                EditTarget::Live(key.clone()),
                Area::Sensor,
                Box::new(local().profile),
                Fields {
                    dpi: true,
                    ..Default::default()
                },
            ),
            Job::Apply(
                Area::All,
                Box::new(local().profile),
                ApplyInputs {
                    bank: Some((DOCK, key.clone())),
                    ..Default::default()
                },
            ),
            Job::Activate(Box::new(activation), false),
            switch(key.clone()),
            Job::Sensitivity(sensitivity::Request {
                sensor: sensitivity::Sensor::new(DOCK).unwrap(),
                action: sensitivity::Action::OnTheFly,
                trigger: sensitivity::Trigger::Manual([800; 2], [900; 2]),
                expected: Some(2),
                expected_key: Some(key.clone()),
                power_generation: 0,
            }),
        ] {
            check_clutch(&s, job, current);
        }
    }
    assert!(writes.borrow().is_empty());
    Ok(())
}

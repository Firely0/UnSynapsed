//! Exercise the same worker sequence as the desktop. A rejected request
//! must not allocate flash, change another setting, or stop live automation.
use super::*;
use crate::link::{ReadOnly, Transport};
use crate::simulation::PollingProfiles;
mod catalog_refresh;
mod dedicated;
mod lighting_reconnect;
mod local_overlay;
mod polling_owner;
mod profile_timeout;
use std::{cell::RefCell, rc::Rc};

type Writes = Rc<RefCell<Vec<[u8; 2]>>>;

#[test]
fn seat_previews_audio_and_impact_approvals_require_the_reviewed_usb_arrival() {
    use crate::catalog::{
        freyja::{self, ImpactTarget, PID, Zone},
        units::Unit,
    };
    use crate::meter::{Energy, Signal, Status};
    let unit = Unit::new(PID, b"seat", 1);
    let replacement = Unit::new(PID, b"seat", 2);
    for kind in 0..3 {
        let mut state = Session {
            usb: vec![PID],
            arrivals: [(PID, unit)].into(),
            ..Default::default()
        };
        let mut ui = freyja::Playback::default();
        let meter = crate::meter::Session::simulated(Status::Live {
            signal: Signal::analyzed(Energy::simulated(100, 50, false, None)),
            sounding: true,
        });
        let job = Job::Freyja(
            match kind {
                0 => ui.request(PID, Some(Zone::UpperBack)),
                1 => ui.request(PID, None),
                _ => ui.impact_request(
                    &meter,
                    ImpactTarget {
                        unit,
                        zone: Zone::UpperBack,
                        level: 1,
                        region: 32,
                    },
                ),
            }
            .unwrap(),
        );
        let mut request = Request {
            id: RequestId(1),
            arrival: job.arrival_pid().and_then(|p| state.arrival(p)),
            job,
        };
        assert_eq!(request.arrival, Some(unit));
        assert!(state.current_request(&request));
        request.arrival = None;
        assert!(!state.current_request(&request));
        request.arrival = Some(unit);
        state.usb.push(PID);
        assert!(!state.current_request(&request));
        state.usb.pop();
        state.arrivals.insert(PID, replacement);
        assert!(!state.current_request(&request));
        if kind == 2 {
            request.arrival = Some(replacement);
            assert!(!state.current_request(&request));
            request.arrival = Some(unit);
        }
        let rejected = std::cell::Cell::new(false);
        crate::simulation::with_control_links(vec![], || {
            let accepted = state.preflight(request, (false, 0), &|_, reply| {
                assert!(matches!(reply, Reply::Freyja(Err(_))));
                rejected.set(true);
            });
            assert!(accepted.is_none());
        });
        assert!(rejected.get());
        assert!(!ui.active());
    }
}

#[test]
fn hyperboost_confirmation_pins_the_reviewed_blade_and_pad_through_dispatch() {
    use crate::catalog::{
        system::cooling::{
            Setting,
            session::{Policy, Request as Edit},
        },
        units::{Unit, selected},
        vent::PAD,
    };
    const PID: u16 = 0x02b7;
    let blade = Unit::new(PID, b"laptop", 1);
    let pad = Unit::new(PAD, b"pad", 2);
    let setting: Setting = serde_json::from_value(serde_json::json!({
        "pid": PID, "battery": false, "adapter": [17,17], "code":0, "max_fan":false,
        "fans":[{"id":1,"target":0},{"id":2,"target":0},{"id":0,"target":0},{"id":0,"target":0}],
        "limits":null, "levels":null
    }))
    .unwrap();
    let reviewed = |state: &Session| {
        let job = Job::Cooling(Box::new(Edit {
            pid: PID,
            profile: "Work".into(),
            plan: Some((Policy::HyperBoost { blade, pad }, setting)),
        }));
        let arrival = job.arrival_pid().and_then(|p| state.arrival(p));
        Request {
            id: RequestId(1),
            job,
            arrival,
        }
    };
    let mut state = Session {
        usb: vec![PID, PAD],
        arrivals: BTreeMap::from([(PID, blade), (PAD, pad)]),
        ..Default::default()
    };
    let ok = state
        .preflight(reviewed(&state), (false, 0), &|_, _| unreachable!())
        .unwrap();
    on_unit(ok.arrival, || assert_eq!(selected(), Some(blade)));
    // Both units are current, but no performance read has been reviewed.
    // Failure at this point is positive evidence that nothing was sent.
    let (result, _, write) = on_unit(ok.arrival, || {
        state.dispatch_editor(ok.job, &|_| unreachable!())
    });
    assert!(
        matches!(result, Ok(Reply::Controls(PID, Err(e))) if e.contains("Read performance controls first"))
    );
    assert!(matches!(write, Some(WriteEvidence::NotSent)));
    for (original, replacement) in [
        (blade, Unit::new(PID, b"laptop", 3)),
        (pad, Unit::new(PAD, b"pad", 4)),
    ] {
        let pending = reviewed(&state);
        state.arrivals.insert(original.pid, replacement);
        // Both an already queued request and one freshly submitted from
        // the stale confirmation must stop before any device command.
        for req in [pending, reviewed(&state)] {
            assert!(
                state
                    .preflight(req, (false, 0), &|_, r| assert!(matches!(
                        r,
                        Reply::Controls(PID, Err(_))
                    )))
                    .is_none()
            );
        }
        state.arrivals.insert(original.pid, original);
    }
    state.arrivals.remove(&PAD);
    assert!(!state.current_request(&reviewed(&state)));
}

struct RecordWrites(Box<dyn Transport>, Writes);
impl Transport for RecordWrites {
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        if d[7] < 128 {
            self.1.borrow_mut().push([d[6], d[7]]);
        }
        self.0.send(d)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.0.recv()
    }
}

fn recording_session(mut link: Link) -> (Session, Writes) {
    let writes = Writes::default();
    link.io = Box::new(RecordWrites(link.io, writes.clone()));
    let session = Session {
        rate: Some(link.polling().unwrap()),
        observed_slot: Some(link.slot().unwrap()),
        observed_key: link.slot().and_then(|id| link.mouse_key(id)).ok(),
        link: Some(link),
        ..Default::default()
    };
    (session, writes)
}

#[test]
fn device_status_belongs_only_to_the_failed_request() {
    struct Reject([u8; 90]);
    impl Transport for Reject {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            assert_eq!(&data[6..8], &[0x04, 0x85]);
            self.0 = *data;
            self.0[0] = 3;
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.0)
        }
    }
    let mut session = Session {
        link: Some(Link {
            pid: WIRED,
            io: Box::new(Reject([0; 90])),
        }),
        ..Default::default()
    };
    let (reply, status, _) = session.dispatch_report(Job::ReadTracking);
    let error = reply.err().unwrap();
    assert_eq!(error.to_string(), "04/85 device status 3");
    assert_eq!(status.unwrap().code_for(WIRED), Some(3));
    let mut captured = None;
    let message = device_error(error.context("synthetic-private-context"), &mut captured);
    assert_eq!(message, "synthetic-private-context: 04/85 device status 3");
    assert_eq!(captured.unwrap().code_for(WIRED), Some(3));
    device_error(anyhow::anyhow!(message), &mut captured);
    assert!(captured.is_none(), "text alone must not supply a status");

    session.link = None;
    let (reply, status, _) = session.dispatch_report(Job::ReadTracking);
    assert!(reply.is_err() && status.is_none());
    session.link = Some(crate::simulation::mock(false));
    session.observed_slot = Some(session.link.as_mut().unwrap().slot().unwrap());
    let (reply, status, _) = session.dispatch_report(Job::ReadKeys(DOCK, BTreeMap::new()));
    assert!(matches!(reply, Ok(Reply::Updated(..))) && status.is_none());
}

fn startup_group(out: Output, slot: u8) -> Group {
    use crate::studio::{Program, Timeline};
    Group {
        pid: DOCK,
        slot,
        token: 7,
        targets: [(out, Program::Layers(Timeline::default()))].into(),
        replacing: Default::default(),
        panels: Default::default(),
        start: Instant::now(),
    }
}

#[test]
fn startup_rechecks_ownership_attachment_and_slot_before_any_live_write() -> Result<()> {
    use crate::catalog::units::Unit;
    use crate::studio::Program;
    for (out, zone) in [
        (Output::Mouse, route(DOCK).model.zones[0].0),
        (Output::Dock, DOCK_ZONE),
    ] {
        let (mut s, writes) = recording_session(crate::live_effects::LiveEffects::lit_mock()?);
        let link = s.link.as_mut().unwrap();
        let live = link.read_light_raw(zone, 0)?;
        let stored = link.read_light_raw(zone, 1)?;
        let key = link.mouse_key(1)?;
        let unit = Unit::new(DOCK, b"receiver", 1);
        s.usb = vec![DOCK];
        s.arrivals.insert(DOCK, unit);
        let mut group = startup_group(out, 1);
        let checks = BTreeMap::from([(DOCK, unit)]);
        let job = || Job::StartupScene(group.clone(), checks.clone(), Some(key.clone()));
        s.lighting_disabled = true;
        assert!(s.before_lighting_change(&job()).is_err());
        s.lighting_disabled = false;
        #[cfg(windows)]
        {
            s.owners
                .insert(DOCK, crate::catalog::dynamic_lighting::Owner::Windows);
            assert!(matches!(s.dispatch(job())?, Reply::Scene(Err(_))));
            s.owners.clear();
        }
        assert!(s.games.begin(out, DOCK, 13));
        s.before_lighting_change(&job())?;
        assert!(matches!(s.dispatch(job())?, Reply::Scene(Err(_))));
        assert!(s.games.owns(out));
        s.games = Default::default();
        let queued = Request {
            id: RequestId(1),
            job: job(),
            arrival: None,
        };
        assert!(s.current_request(&queued));
        for other in [Unit::new(DOCK, b"receiver", 2), Unit::new(DOCK, b"twin", 1)] {
            s.arrivals.insert(DOCK, other);
            assert!(!s.current_request(&queued));
            assert!(matches!(s.dispatch(job())?, Reply::Scene(Err(_))));
        }
        s.arrivals.insert(DOCK, unit);
        assert!(s.play_startup(group.clone(), &checks, None).is_err());
        let mut stale = key.clone();
        stale.identity = Some([1; 16]);
        assert!(s.play_startup(group.clone(), &checks, Some(stale)).is_err());
        let mut invalid = group.clone();
        invalid
            .targets
            .insert(out, Program::Preset(Light::default()));
        assert!(s.play_startup(invalid, &checks, Some(key.clone())).is_err());
        let mut linked = group.clone();
        let other = if out == Output::Dock {
            Output::Mouse
        } else {
            Output::Dock
        };
        linked.targets.insert(other, group.targets[&out].clone());
        assert!(s.play_startup(linked, &checks, Some(key.clone())).is_err());
        // Simulate a protected physical route with no active input lease.
        // The identical unprotected request succeeds immediately below.
        let queued = job();
        let refused = queued
            .check_startup(|_| false, |arrival| arrival == unit, None)
            .and_then(|()| s.before_lighting_change(&queued))
            .and_then(|()| s.dispatch(queued));
        assert!(refused.is_err());
        assert!(writes.borrow().is_empty());
        assert!(s.scene_tokens().is_empty());

        s.before_lighting_change(&job())?;
        assert!(matches!(s.dispatch(job())?, Reply::Scene(Ok(()))));
        assert_eq!(s.scene_tokens().get(&out), Some(&7));
        assert_ne!(s.link.as_mut().unwrap().read_light_raw(zone, 0)?, live);
        writes.borrow_mut().clear();
        group.token = 8;
        group.replacing.insert(out, 7);
        assert!(s.play_startup(group, &checks, Some(key)).is_err());
        assert!(writes.borrow().is_empty());
        assert_eq!(s.scene_tokens().get(&out), Some(&7));
        s.stop_group(7, None)?;
        let link = s.link.as_mut().unwrap();
        assert_eq!(link.read_light_raw(zone, 0)?, live);
        assert_eq!(link.read_light_raw(zone, 1)?, stored);
    }
    Ok(())
}

#[test]
fn startup_requires_the_verified_transport_for_a_radio_child() -> Result<()> {
    use crate::catalog::units::Unit;
    use crate::pairing::{DOCK_PRO, HYPERPOLLING, RECEIVERS, supports};
    struct Guest(Box<dyn Transport>, u16);
    impl Transport for Guest {
        fn paired_receiver(&self) -> Option<(u16, bool)> {
            Some((self.1, false))
        }
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.0.send(d)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }

    let mut checked = 0;
    for &(master, _) in RECEIVERS {
        if !supports(master, DONGLE) || crate::routes::paired_route(master, DONGLE).is_some() {
            continue;
        }
        let (mut s, writes) = recording_session(crate::live_effects::LiveEffects::lit_mock()?);
        let mut link = s.link.take().unwrap();
        link.pid = DONGLE;
        let zone = route(DONGLE).model.zones[0].0;
        let live = link.read_light_raw(zone, 0)?;
        let stored = link.read_light_raw(zone, 1)?;
        let key = link.mouse_key(1)?;
        link.io = Box::new(Guest(link.io, master));
        s.link = Some(link);
        let unit = Unit::new(master, b"master", 1);
        s.usb = vec![master];
        s.arrivals.insert(master, unit);
        let mut group = startup_group(Output::Mouse, 1);
        group.pid = DONGLE;
        let checks = BTreeMap::from([(DONGLE, unit)]);
        let start = |s: &mut Session| s.play_startup(group.clone(), &checks, Some(key.clone()));
        assert!(start(&mut s).is_err());
        let other = if master == HYPERPOLLING {
            DOCK_PRO
        } else {
            HYPERPOLLING
        };
        s.radios.insert(DONGLE, other);
        assert!(start(&mut s).is_err());
        s.radios.insert(DONGLE, master);
        s.usb.push(DONGLE);
        assert!(start(&mut s).is_err());
        s.usb.pop();
        s.arrivals.insert(master, Unit::new(master, b"master", 2));
        assert!(start(&mut s).is_err());
        s.arrivals.insert(master, unit);
        #[cfg(windows)]
        for pid in [master, DONGLE] {
            s.owners
                .insert(pid, crate::catalog::dynamic_lighting::Owner::Windows);
            assert!(start(&mut s).is_err());
            s.owners.clear();
        }
        assert!(writes.borrow().is_empty());
        start(&mut s)?;
        assert_eq!(s.scene_tokens().get(&Output::Mouse), Some(&7));
        s.stop_group(7, None)?;
        let l = s.link.as_mut().unwrap();
        assert_eq!(l.read_light_raw(zone, 0)?, live);
        assert_eq!(l.read_light_raw(zone, 1)?, stored);
        checked += 1;
    }
    assert!(checked > 0);
    Ok(())
}

#[test]
fn startup_yields_to_an_input_lease_or_pending_game_before_the_first_tick() {
    use crate::catalog::units::Unit;
    let unit = Unit::new(DOCK, b"receiver", 1);
    let mut group = startup_group(Output::Product(0x0298), 0);
    group
        .panels
        .insert(0x0298, scenes::Panel::static_sample(0x0296, 5));
    let job = Job::StartupScene(group, [(0x0296, unit)].into(), None);
    let check = |active| job.check_startup(|pid| pid == active, |_| false, None);
    assert!(check(DOCK).is_err());
    assert!(check(0x0296).is_err());
    assert!(check(0x022b).is_ok());
    crate::chroma::testing::exercise_game(|feed, active| {
        assert_eq!(
            job.check_startup(|_| false, |_| false, Some(feed)).is_err(),
            active
        );
        // The simulated game controls keyboards, then mice, never docks.
        assert!(!Output::Dock.game_pending(&feed.snapshot()));
    });
}

#[test]
fn startup_yields_to_an_unconfirmed_hybrid_restore_on_the_exact_arrival() {
    use crate::catalog::units::Unit;
    for pid in [0x02b3, 0x02b4] {
        let protected = Unit::new(pid, b"keyboard", 1);
        let mut group = startup_group(Output::Product(0x02b3), 0);
        group
            .panels
            .insert(0x02b3, scenes::Panel::static_sample(pid, 5));
        let check = |unit| {
            Job::StartupScene(group.clone(), [(pid, unit)].into(), None).check_startup(
                |_| false,
                |arrival| arrival == protected,
                None,
            )
        };
        assert!(check(protected).is_err());
        assert!(check(Unit::new(pid, b"keyboard", 2)).is_ok());
        assert!(check(Unit::new(pid, b"other", 1)).is_ok());
    }
}

#[test]
fn chroma_ignores_unlit_zones_and_rejected_edits_leave_the_game_running() -> Result<()> {
    use crate::chroma::{Kind, fixture};
    let frame = |kind| {
        fixture(
            kind,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        )
    };
    let (mut off, writes) = recording_session(crate::simulation::mock(false));
    assert!(
        off.live
            .game(
                off.link.as_mut().unwrap(),
                Target::Mouse,
                1,
                &frame(Kind::Mouse),
                true
            )
            .is_err()
    );
    assert!(!off.live.animated() && writes.borrow().is_empty());

    let (mut s, writes) = recording_session(crate::live_effects::LiveEffects::lit_mock()?);
    let zone = route(DOCK).model.zones[0].0;
    let l = s.link.as_mut().unwrap();
    for (out, target, kind) in [
        (Output::Mouse, Target::Mouse, Kind::Mouse),
        (Output::Dock, Target::Dock, Kind::Link),
    ] {
        let paint = frame(kind);
        s.live
            .game(l, target, 1, &paint, s.games.begin(out, l.pid, paint.owner))?;
    }
    s.live.tick(l, None, &s.lighting)?;
    writes.borrow_mut().clear();
    let profile = Profile {
        target: Target::Dock,
        lights: [(DOCK_ZONE, Light::for_zone(DOCK_ZONE))].into(),
        ..Default::default()
    };
    let stale = Job::Edit(
        DOCK,
        EditTarget::Dock(2),
        Area::Lights,
        Box::new(profile.clone()),
        Fields::default(),
    );
    s.before_lighting_change(&stale)?;
    assert!(s.dispatch(stale).is_err());
    let mut invalid = profile.clone();
    invalid.lights.get_mut(&DOCK_ZONE).unwrap().level = 101;
    let invalid = Job::Apply(Area::Lights, Box::new(invalid), Default::default());
    s.before_lighting_change(&invalid)?;
    assert!(s.dispatch(invalid).is_err());
    assert!(writes.borrow().is_empty());
    let color = [0x56, 0x34, 0x12];
    for id in [zone, DOCK_ZONE] {
        assert_eq!(s.link.as_mut().unwrap().read_light_raw(id, 0)?.0.rgb, color);
    }
    let accepted = Job::Apply(Area::Lights, Box::new(profile), Default::default());
    s.before_lighting_change(&accepted)?;
    s.dispatch(accepted)?;
    assert!(!writes.borrow().is_empty());
    assert!(s.live.animated());
    let l = s.link.as_mut().unwrap();
    assert_eq!(l.read_light_raw(zone, 0)?.0.rgb, color);
    assert_ne!(l.read_light_raw(DOCK_ZONE, 0)?.0.rgb, color);
    Ok(())
}

#[test]
fn chroma_never_rounds_a_docks_previous_wave_or_reactive_speed() -> Result<()> {
    let paint = crate::chroma::fixture(
        crate::chroma::Kind::Link,
        serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
    );
    for raw in [
        &[0, DOCK_ZONE, 4, 1, 45, 0][..],
        &[0, DOCK_ZONE, 4, 3, 40, 0],
        &[0, DOCK_ZONE, 5, 0, 4, 1, 23, 56, 3],
    ] {
        let mut l = crate::simulation::mock(false);
        l.request(BASE, 15, 2, raw.len() as u8, raw)?;
        let (mut s, writes) = recording_session(l);
        let l = s.link.as_mut().unwrap();
        assert!(s.live.game(l, Target::Dock, 1, &paint, true).is_err());
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn chroma_restores_after_lost_ack_unless_another_controller_took_over() -> Result<()> {
    struct Loss {
        inner: Box<dyn Transport>,
        lose: bool,
        other: bool,
    }
    impl Transport for Loss {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.inner.send(d)?;
            if self.lose && d[6..8] == [15, 2] {
                self.lose = false;
                if self.other {
                    let mut takeover = *d;
                    takeover[14] = 99;
                    takeover[88] = takeover[2..88].iter().fold(0, |v, x| v ^ x);
                    self.inner.send(&takeover)?;
                }
                anyhow::bail!("lost acknowledgment after write")
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.inner.recv()
        }
    }
    for other in [false, true] {
        let mut l = crate::live_effects::LiveEffects::lit_mock()?;
        l.io = Box::new(Loss {
            inner: l.io,
            lose: true,
            other,
        });
        let (mut s, writes) = recording_session(l);
        let l = s.link.as_mut().unwrap();
        let before = l.read_light_raw(DOCK_ZONE, 0)?;
        let paint = crate::chroma::fixture(
            crate::chroma::Kind::Link,
            serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
        );
        s.live.game(l, Target::Dock, 1, &paint, true)?;
        assert!(s.live.tick(l, None, &s.lighting).is_err());
        assert!(!s.live.animated());
        let result = l.read_light_raw(DOCK_ZONE, 0)?;
        if other {
            assert_eq!(result.0.rgb[0], 99);
            assert_eq!(writes.borrow().as_slice(), [[15, 2]]);
        } else {
            assert_eq!(result, before);
            assert_eq!(writes.borrow().as_slice(), [[15, 2], [15, 2]]);
        }
    }
    Ok(())
}

#[test]
fn switchblade_rejects_a_replacement_at_the_same_port_before_usb_access() -> Result<()> {
    use crate::catalog::{
        switchblade::{Screens, Target},
        units::Unit,
    };
    for pid in [0x0114, 0x0116] {
        let old = Unit::new(pid, b"port", 1);
        let new = Unit::new(pid, b"port", 2);
        let mut session = Session {
            usb: vec![pid],
            arrivals: BTreeMap::from([(pid, new)]),
            ..Default::default()
        };
        let reply = session.dispatch(Job::Switchblade(
            old,
            Box::new(Screens::blank(Target::PANEL)),
        ))?;
        assert!(matches!(reply, Reply::Switchblade(unit, Err(ref msg))
            if unit == old && msg.contains("connection changed")));
    }
    Ok(())
}

#[test]
fn automatic_edits_write_only_the_requested_fields() {
    // Deliberately change everything in the draft. A saved profile can differ
    // from the device on every control except the one just touched.
    let p = Box::new(Profile {
        hz: 500,
        smart: true,
        sleep: 600,
        low: 20,
        eco: true,
        mode: 1,
        enabled: 3,
        speed: 4,
        sensitivity: 4,
        accel: true,
        reel: true,
        ..Default::default()
    });
    let none = Fields::default();
    for (area, fields, expected) in [
        (
            Area::Sensor,
            Fields { dpi: true, ..none },
            &[[4, 6], [4, 5]][..],
        ),
        (Area::Sensor, Fields { rate: true, ..none }, &[[0, 0x40]]),
        (
            Area::Sensor,
            Fields {
                policy: true,
                ..none
            },
            &[],
        ),
        (
            Area::Power,
            Fields {
                sleep: true,
                ..none
            },
            &[[7, 3]],
        ),
        (Area::Power, Fields { low: true, ..none }, &[[7, 1]]),
        (Area::Power, Fields { cap: true, ..none }, &[]),
        (Area::Wheel, Fields { mode: true, ..none }, &[[2, 0x30]]),
        (
            Area::Wheel,
            Fields {
                modes: true,
                ..none
            },
            &[[0x15, 11]],
        ),
        (Area::Wheel, Fields { reel: true, ..none }, &[[2, 0x17]]),
        (
            Area::Wheel,
            Fields {
                sensitivity: true,
                ..none
            },
            &[[2, 0x23]],
        ),
        (
            Area::Wheel,
            Fields {
                accel: true,
                ..none
            },
            &[[2, 0x16]],
        ),
        (
            Area::Wheel,
            Fields {
                speed: true,
                ..none
            },
            &[[2, 0x22]],
        ),
    ] {
        let (mut session, writes) = recording_session(crate::simulation::mock(false));
        let result = session
            .dispatch(Job::Edit(
                DOCK,
                EditTarget::Live(Slot::named(1, "Default")),
                area,
                p.clone(),
                fields,
            ))
            .unwrap();
        assert!(matches!(result, Reply::Updated(..)), "{fields:?}");
        assert_eq!(writes.borrow().as_slice(), expected, "{fields:?}");
        assert_eq!(session.policy.is_some(), fields.cap || fields.policy);
    }
}

#[test]
fn editing_polling_rules_preserves_the_active_override_until_the_last_rule_is_off() {
    let (mut session, writes) = recording_session(crate::simulation::mock(false));
    let base = session.rate.unwrap();
    assert_ne!(base.hz, 125);
    session.rate = Some(session.link.as_mut().unwrap().set_rate(base, 125).unwrap());
    writes.borrow_mut().clear();
    let mut profile = Profile {
        hz: base.hz,
        smart: true,
        ..Default::default()
    };
    session.policy = Some(RatePolicy::default_bank(profile.clone()));
    let fields = Fields {
        policy: true,
        ..Fields::default()
    };
    for active in [true, false] {
        profile.smart = active;
        profile.game_hz = 2000;
        let result = session
            .dispatch(Job::Edit(
                DOCK,
                EditTarget::Live(Slot::named(1, "Default")),
                Area::Sensor,
                Box::new(profile.clone()),
                fields,
            ))
            .unwrap();
        assert!(matches!(result, Reply::Updated(..)));
        assert_eq!(session.rate.unwrap().hz, 125);
        assert_eq!(session.policy.as_ref().unwrap().profile.hz, base.hz);
        assert_eq!(session.policy.as_ref().unwrap().profile.smart, active);
        assert!(writes.borrow().is_empty());
    }
    session.tick();
    assert!(session.policy.is_none());
    assert_eq!(session.rate, Some(base));
    assert_eq!(writes.borrow().as_slice(), [[0, 0x40]]);
}

#[test]
fn lighting_opt_out_leaves_the_last_frame_untouched_even_on_exit() -> Result<()> {
    let (mut session, writes) = recording_session(crate::simulation::mock(false));
    let mut profile = Profile {
        target: Target::Dock,
        ..Default::default()
    };
    profile.lights.insert(
        DOCK_ZONE,
        Light {
            effect: 7,
            ..Light::for_zone(DOCK_ZONE)
        },
    );
    session
        .live
        .start(session.link.as_mut().unwrap(), &profile, Some(2))?;
    assert!(!writes.borrow().is_empty());
    writes.borrow_mut().clear();
    session.manage_lighting(false);
    session
        .live
        .tick(session.link.as_mut().unwrap(), Some(95), &session.lighting)?;
    session.restore()?;
    assert!(writes.borrow().is_empty());
    let apply = |area| Job::Apply(area, Box::default(), Default::default());
    for area in [Area::All, Area::Lights] {
        assert!(session.before_lighting_change(&apply(area)).is_err());
    }
    for area in [Area::Keys, Area::Power, Area::Sensor, Area::Wheel] {
        session.before_lighting_change(&apply(area))?;
    }
    session.manage_lighting(true);
    session.before_lighting_change(&apply(Area::Lights))?;
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn automatic_lighting_checks_stored_state_and_never_writes_unselected_zones_or_dimming() {
    let mut link = crate::simulation::mock(false);
    let snap = link.snapshot(false).unwrap();
    let (mut session, writes) = recording_session(link);
    let mut p = snap.profile;
    p.lights.remove(&DOCK_ZONE);
    p.options.dim = false;
    for light in p.lights.values_mut() {
        light.effect = 1;
        light.level = 23;
    }
    let mut baseline = [(0, Light::default()); 4];
    for (item, (&id, &value)) in baseline.iter_mut().zip(&snap.stored_lights) {
        *item = (id, value);
    }
    let fields = Fields {
        zones: 1 << 4,
        baseline: Some(baseline),
        ..Default::default()
    };
    let edit = |p: &Profile, fields| {
        Job::Edit(
            DOCK,
            EditTarget::Live(Slot::named(1, "Default")),
            Area::Lights,
            Box::new(p.clone()),
            fields,
        )
    };
    let result = session.dispatch(edit(&p, fields)).unwrap();
    assert!(matches!(result, Reply::Updated(..)));
    assert_eq!(writes.borrow().as_slice(), [[15, 2], [15, 4]]);
    writes.borrow_mut().clear();
    p.lights.get_mut(&4).unwrap().level = 55;
    let error = session.dispatch(edit(&p, fields)).err().unwrap();
    assert!(format!("{error:#}").contains("Zone 4 changed"));
    assert!(writes.borrow().is_empty());

    // A dimming edit must leave existing effects alone even with stale zone values.
    let mut dim = Fields {
        dim: true,
        native_dim: None,
        ..Default::default()
    };
    assert!(session.dispatch(edit(&p, dim)).is_err());
    assert!(writes.borrow().is_empty());
    dim.native_dim = snap.native_dim;
    session.dispatch(edit(&p, dim)).unwrap();
    assert_eq!(writes.borrow().as_slice(), [[7, 0x13]]);

    session
        .link
        .as_mut()
        .unwrap()
        .set(15, 2, 6, &[1, 4, 12, 0, 0, 0])
        .unwrap();
    writes.borrow_mut().clear();
    let error = session.dispatch(edit(&p, fields)).err().unwrap();
    assert!(format!("{error:#}").contains("external effect 12"));
    assert!(writes.borrow().is_empty());
}

#[test]
fn automatic_edits_reject_changed_targets_and_bulk_writes() {
    let (mut session, writes) = recording_session(crate::simulation::mock(false));
    let sleep = Fields {
        sleep: true,
        ..Default::default()
    };
    for (pid, slot, area) in [
        (DOCK, 0, Area::Power),
        (DOCK, 2, Area::Power),
        (WIRED, 1, Area::Power),
        (DOCK, 1, Area::Keys),
        (DOCK, 1, Area::All),
        (DOCK, 1, Area::Sensor),
    ] {
        assert!(
            session
                .dispatch(Job::Edit(
                    pid,
                    EditTarget::Live(Slot::named(slot, "Default")),
                    area,
                    Box::default(),
                    sleep
                ))
                .is_err()
        );
    }
    let mut mouse = Profile::default();
    mouse.lights.insert(DOCK_ZONE, Light::default());
    assert!(
        session
            .dispatch(Job::Edit(
                DOCK,
                EditTarget::Live(Slot::named(1, "Default")),
                Area::Lights,
                Box::new(mouse),
                Fields::default()
            ))
            .is_err()
    );
    assert!(writes.borrow().is_empty());
}

fn local_assignment(key: u16) -> Box<Assignment> {
    let seq = Sequence {
        name: "Jump".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    };
    Box::new(Assignment {
        target: EditTarget::Live(Slot::named(1, "Default")),
        pid: DOCK,
        key,
        binding: Binding {
            kind: ActionKind::MacroRepeat,
            value: 0,
            ..Binding::default()
        },
        name: Some(seq.name.clone()),
        local: Some(seq),
    })
}

#[test]
fn local_activation_uses_live_selectors_without_rewriting_settings_or_a_slot() -> Result<()> {
    for pid in [WIRED, DONGLE, DOCK] {
        let mut link = crate::simulation::mock_with_inventory();
        link.pid = pid;
        let (mut session, writes) = recording_session(link);
        let mut p = Profile {
            sleep: 480,
            low: 10,
            mode: 1,
            ..Default::default()
        };
        p.stages[p.active] = [2600, 2650];
        p.maps
            .insert(52, Binding::from_report(&[1, 1, 104, 0, 0, 0, 0]).unwrap());
        let name = p.name.clone();
        let library = Library {
            profiles: vec![p],
            ..Default::default()
        };
        let activate = || profiles::Local::prepare(pid, Slot::named(1, "Default"), &library, &name);
        let stored = session.link.as_mut().unwrap().key(1, 52)?;
        let Reply::Activated(_, snapshot, _) =
            session.dispatch(Job::Activate(Box::new(activate()?), false))?
        else {
            panic!("Local profile didn't activate");
        };
        assert_eq!(snapshot.slot, 1);
        assert_eq!(snapshot.dpi, [2600, 2650]);
        assert_eq!(snapshot.bindings[&52], [1, 1, 104, 0, 0, 0, 0]);
        assert_eq!(session.link.as_mut().unwrap().key(1, 52)?, stored);
        assert_eq!(*writes.borrow(), [[4, 5], [2, 12]]);
        writes.borrow_mut().clear();
        session.dispatch(Job::Activate(Box::new(activate()?), false))?;
        assert!(
            writes.borrow().is_empty(),
            "Re-selecting a matching profile wrote again"
        );
        let old_stages = snapshot.profile.stages.clone();
        let dpi_edit = |key| {
            let mut p = library.profiles[0].clone();
            p.stages = vec![[3001, 3002], [800, 800]];
            p.active = 0;
            Job::Edit(
                pid,
                EditTarget::Overlay(key),
                Area::Sensor,
                Box::new(p),
                Fields {
                    dpi: true,
                    ..Fields::default()
                },
            )
        };
        assert!(
            session
                .dispatch(dpi_edit(Slot::named(1, "Replaced")))
                .is_err()
        );
        assert!(writes.borrow().is_empty());
        let Reply::Updated(after, ..) = session.dispatch(dpi_edit(Slot::named(1, "Default")))?
        else {
            panic!("Local DPI was not applied");
        };
        assert_eq!(after.dpi, [3001, 3002]);
        assert_eq!(after.profile.stages, old_stages);
        assert_eq!(*writes.borrow(), [[4, 5]]);
    }
    Ok(())
}

#[test]
fn local_lighting_uses_only_the_live_bank_and_releases_it_on_switch() -> Result<()> {
    for pid in [WIRED, DONGLE, DOCK] {
        let mut link = crate::simulation::mock_with_inventory();
        link.pid = pid;
        let stored = link.read_light_raw(4, 1)?;
        let original = link.read_light_raw(4, 0)?;
        let (mut session, writes) = recording_session(link);
        let library = Library {
            profiles: vec![Profile::default()],
            ..Default::default()
        };
        let key = Slot::named(1, "Default");
        let activate =
            || profiles::Local::prepare(pid, key.clone(), &library, &library.profiles[0].name);
        let Reply::Activated(_, snap, _) =
            session.dispatch(Job::Activate(Box::new(activate()?), false))?
        else {
            panic!("Local activation failed")
        };
        writes.borrow_mut().clear();
        let mut profile = snap.editor(Target::Mouse);
        let mut baseline = [(0, Light::default()); 4];
        for (entry, (&id, &light)) in baseline.iter_mut().zip(&profile.lights) {
            *entry = (id, light);
        }
        let next = Light {
            effect: 1,
            level: 23,
            rgb: [7, 22, 1],
            ..Light::default()
        };
        profile.lights.insert(4, next);
        let edit = |fields| {
            Job::Edit(
                pid,
                EditTarget::Overlay(key.clone()),
                Area::Lights,
                Box::new(profile.clone()),
                fields,
            )
        };
        let fields = Fields {
            zones: 1 << 4,
            baseline: Some(baseline),
            ..Default::default()
        };
        assert!(
            session
                .dispatch(edit(Fields {
                    dim: true,
                    native_dim: Some((true, 1)),
                    ..fields
                }))
                .is_err()
        );
        assert!(writes.borrow().is_empty());
        let Reply::Updated(after, ..) = session.dispatch(edit(fields))? else {
            panic!("No local lighting reply")
        };
        assert!(next.matches_device(&after.profile.lights[&4]));
        assert_eq!(after.stored_lights[&4], stored.0);
        assert_eq!(*writes.borrow(), [[15, 2], [15, 4]]);
        assert!(!session.live.animated());
        let link = session.link.as_mut().unwrap();
        assert!(next.matches_device(&link.read_light_raw(4, 0)?.0));
        assert_eq!(stored, link.read_light_raw(4, 1)?);
        writes.borrow_mut().clear();
        assert!(
            session.dispatch(edit(fields)).is_err(),
            "Accepted a stale live baseline"
        );
        assert!(writes.borrow().is_empty());
        session.dispatch(Job::Activate(Box::new(activate()?), false))?;
        let link = session.link.as_mut().unwrap();
        assert_eq!(original, link.read_light_raw(4, 0)?);
        assert_eq!(stored, link.read_light_raw(4, 1)?);
    }
    Ok(())
}

#[test]
fn an_unrelated_keyboard_slot_does_not_end_the_focused_mouse_dpi() {
    let switch = |pid| {
        Job::Switch(profiles::Switch {
            pid,
            target: Slot::named(2, "Game"),
            from: Some(Slot::named(1, "Desktop")),
            mouse: ROUTES.iter().any(|route| route.id == pid),
            temporary: false,
            resume_only: false,
            rule: None,
            overlay: None,
        })
    };

    for pid in [NAGA_V2, 0x00a8, WIRED, DONGLE, DOCK] {
        let model = sensitivity::Sensor::new(pid).unwrap().model;
        // A keyboard can share a receiver with the focused mouse.
        assert!(!switch(0x0290).ends_clutch(model));
        // Switching this mouse must end the override on every route.
        assert!(switch(pid).ends_clutch(model));
        for other in [NAGA_V2, 0x00a8] {
            assert_eq!(switch(other).ends_clutch(model), model == NAGA_V2);
        }
        for other in [WIRED, DONGLE, DOCK, 0x00e9] {
            assert_eq!(switch(other).ends_clutch(model), model == WIRED);
        }
        assert!(Job::Quit.ends_clutch(model));
        assert!(Job::Unpair(DOCK, 0x0290).ends_clutch(model));
    }
}

#[test]
fn activation_defers_missing_macros_then_reuses_exact_onboard_events() -> Result<()> {
    let (mut session, writes) = recording_session(crate::simulation::mock_with_inventory());
    let assignment = local_assignment(65);
    let mut p = Profile::default();
    p.maps.insert(65, assignment.binding);
    p.macro_names.insert(65, assignment.name.unwrap());
    let library = Library {
        profiles: vec![p],
        macros: vec![assignment.local.unwrap()],
        ..Default::default()
    };
    let request = || {
        profiles::Local::prepare(
            DOCK,
            Slot::named(1, "Default"),
            &library,
            &library.profiles[0].name,
        )
    };
    let activate = Job::Activate(Box::new(request()?), false);
    // A later clutch release must not put the old DPI over a new profile.
    assert!(activate.ends_clutch(WIRED));
    assert!(!activate.ends_clutch(NAGA_V2));
    let Reply::ActivationUpload(ticket) = session.dispatch(activate)? else {
        panic!("Missing macro did not ask for approval");
    };
    let mut stale = request()?;
    stale.from.id = 2;
    assert!(
        session
            .dispatch(Job::Activate(Box::new(stale), true))
            .is_err()
    );
    let mut wrong = request()?;
    wrong.pid = WIRED;
    assert!(
        session
            .dispatch(Job::Activate(Box::new(wrong), true))
            .is_err()
    );
    assert!(writes.borrow().is_empty());
    let Reply::Activated(_, s, _) = session.dispatch(Job::Activate(ticket, true))? else {
        panic!("Approved profile did not activate");
    };
    assert_eq!(s.ids, [1]);
    assert_eq!(s.bindings[&65][0..4], [3, 3, 0, 1]);
    assert_eq!(library.profiles[0].maps[&65].value, 0);
    writes.borrow_mut().clear();
    assert!(matches!(
        session.dispatch(Job::Activate(Box::new(request()?), false))?,
        Reply::Activated(..)
    ));
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn local_profiles_release_omitted_buttons_and_only_the_dpi_they_still_own() -> Result<()> {
    let (mut session, writes) = recording_session(crate::simulation::mock_with_inventory());
    let before = session.link.as_mut().unwrap().snapshot(true)?;
    let from = before.active_key().unwrap();
    let choose = |keys: &[u16], dpi| {
        let mut profile = Profile::default();
        profile.stages[profile.active] = [dpi; 2];
        for &key in keys {
            profile
                .maps
                .insert(key, Binding::new(ActionKind::DoubleClick));
        }
        Job::Activate(
            Box::new(profiles::Local {
                pid: DOCK,
                from: from.clone(),
                profile,
                macros: vec![],
            }),
            false,
        )
    };
    session.dispatch(choose(&[64, 65], 2600))?;
    let Reply::Activated(_, second, _) = session.dispatch(choose(&[65], 1600))? else {
        panic!()
    };
    assert_eq!(second.bindings[&64], before.bindings[&64]);
    assert_ne!(second.bindings[&65], before.bindings[&65]);
    assert_eq!(second.dpi, [1600; 2]);
    let link = session.link.as_mut().unwrap();
    let state = session.local_profile.take().unwrap();
    state.release(link, &from)?;
    let after = link.snapshot(true)?;
    assert_eq!((after.dpi, &after.bindings), (before.dpi, &before.bindings));
    assert!(
        writes
            .borrow()
            .iter()
            .all(|w| matches!(w, [4, 5] | [2, 12]))
    );

    session.dispatch(choose(&[64], 2600))?;
    let link = session.link.as_mut().unwrap();
    link.set(2, 12, 10, &[0, 64, 0, 1, 1, 105, 0, 0, 0, 0])?;
    sensitivity::LiveDpi::apply(link, 1, [2200; 2])?;
    writes.borrow_mut().clear();
    session
        .local_profile
        .as_ref()
        .unwrap()
        .release(link, &from)?;
    assert!(writes.borrow().is_empty());
    session.forget_slot();
    assert!(session.local_profile.is_none());
    Ok(())
}

#[test]
fn failed_local_switch_restores_live_dpi_and_previously_changed_buttons() -> Result<()> {
    let (mut session, _) = recording_session(crate::simulation::mock(true));
    let before = session.link.as_mut().unwrap().snapshot(true)?;
    let mut p = Profile::default();
    for key in [64, 65] {
        p.maps.insert(key, Binding::new(ActionKind::DoubleClick));
    }
    let ticket = profiles::Local {
        pid: DOCK,
        from: before.active_key().unwrap(),
        profile: p,
        macros: vec![],
    };
    assert!(
        session
            .dispatch(Job::Activate(Box::new(ticket), false))
            .is_err()
    );
    let after = session.link.as_mut().unwrap().snapshot(true)?;
    assert_eq!(after.dpi, before.dpi);
    assert_eq!(after.bindings, before.bindings);
    Ok(())
}

#[test]
fn single_button_save_confirms_only_a_new_upload_and_reuses_verified_events() {
    let (mut session, writes) = recording_session(crate::simulation::mock_with_inventory());
    let assign = |a| Job::Assign(a, false);
    let Reply::AssignmentUpload(request) = session.dispatch(assign(local_assignment(65))).unwrap()
    else {
        panic!("Missing macro must require confirmation")
    };
    assert!(writes.borrow().is_empty());
    let Reply::Updated(
        snapshot,
        _,
        _,
        KeyRead::Assigned {
            key: 65, binding, ..
        },
    ) = session.dispatch(Job::Assign(request, true)).unwrap()
    else {
        panic!("Expected one verified binding")
    };
    assert_eq!(snapshot.ids, [1]);
    assert_eq!(binding.value, 1);
    assert_eq!(snapshot.bindings.len(), 1);
    assert_eq!(snapshot.bindings[&65], binding.encode().unwrap());
    writes.borrow_mut().clear();

    // A different layer reuses the slot. Saving it again is a hardware no-op.
    for _ in 0..2 {
        let Reply::Updated(snapshot, _, _, KeyRead::Assigned { key: 321, .. }) =
            session.dispatch(assign(local_assignment(321))).unwrap()
        else {
            panic!("An exact match should not ask for upload permission")
        };
        assert_eq!(snapshot.bindings[&321], binding.encode().unwrap());
    }
    assert_eq!(writes.borrow().as_slice(), [[2, 12]]);
    writes.borrow_mut().clear();
    let mut changed = local_assignment(64);
    changed.local.as_mut().unwrap().steps.push(Step::Delay(5));
    let err = session.dispatch(assign(changed)).err().unwrap();
    assert!(format!("{err:#}").contains("differs from the onboard copy"));
    assert!(writes.borrow().is_empty());
}

#[test]
fn restoring_stored_keys_never_allocates_uploads_or_reuses_a_changed_macro() {
    let (mut session, writes) = recording_session(crate::simulation::mock_with_inventory());
    let make = |alter: bool| {
        let a = local_assignment(65);
        let mut profile = Box::<Profile>::default();
        profile.maps.insert(a.key, a.binding);
        profile.macro_names.insert(a.key, a.name.unwrap());
        let mut seq = a.local.unwrap();
        if alter {
            seq.steps.push(Step::Delay(5));
        }
        Job::RestoreKeys(a.pid, Slot::named(1, "Default"), profile, vec![seq])
    };
    let err = session.dispatch(make(false)).err().unwrap();
    assert!(
        format!("{err:#}").contains("needs an onboard copy"),
        "{err:#}"
    );
    assert!(writes.borrow().is_empty());
    // Only this explicit save is allowed to install the copy, on another button.
    session
        .dispatch(Job::Assign(local_assignment(64), true))
        .unwrap();
    writes.borrow_mut().clear();
    let err = session.dispatch(make(true)).err().unwrap();
    assert!(
        format!("{err:#}").contains("differs from the onboard copy"),
        "{err:#}"
    );
    assert!(writes.borrow().is_empty());
    for _ in 0..2 {
        assert!(matches!(
            session.dispatch(make(false)).unwrap(),
            Reply::Updated(..)
        ));
    }
    assert_eq!(writes.borrow().as_slice(), [[2, 12]]);
}

#[test]
fn restoring_a_button_checks_the_route_and_the_slot_identity_even_when_the_name_matches()
-> Result<()> {
    for pid in [DONGLE, WIRED, DOCK] {
        let active = Rc::new(std::cell::Cell::new(2));
        let mut link = two_slot_mouse(active.clone(), false);
        link.pid = pid;
        let key = link.mouse_key(2)?;
        let (mut session, writes) = recording_session(link);
        let make = |pid, key| {
            let mut profile = Box::<Profile>::default();
            profile.maps.insert(65, Binding::new(ActionKind::Disabled));
            Job::RestoreKeys(pid, key, profile, vec![])
        };
        let mut wrong = key.clone();
        wrong.identity = Some([9; 16]);
        assert!(session.dispatch(make(pid, wrong)).is_err());
        assert!(session.dispatch(make(0, key.clone())).is_err());
        assert!(writes.borrow().is_empty());
        session.dispatch(make(pid, key.clone()))?;
        session.dispatch(make(pid, key))?;
        assert_eq!(*writes.borrow(), [[2, 12]]);
        active.set(1);
        let Some(Reply::SlotChanged(s)) = session.tick() else {
            panic!()
        };
        assert_ne!(s.bindings[&65], [0; 7]);
    }
    Ok(())
}

#[test]
fn assignment_confirmation_rechecks_route_slot_and_macro_inventory() {
    let (mut session, writes) = recording_session(crate::simulation::mock_with_inventory());
    let Reply::AssignmentUpload(mut request) = session
        .dispatch(Job::Assign(local_assignment(64), false))
        .unwrap()
    else {
        panic!("Expected a missing macro")
    };
    request.target = EditTarget::Live(Slot::named(2, "Second"));
    assert!(session.dispatch(Job::Assign(request, true)).is_err());
    let mut wrong_device = local_assignment(64);
    wrong_device.pid = WIRED;
    assert!(session.dispatch(Job::Assign(wrong_device, true)).is_err());
    assert!(
        session
            .dispatch(Job::Assign(local_assignment(1), true))
            .is_err()
    );
    assert!(writes.borrow().is_empty());

    let Reply::AssignmentUpload(request) = session
        .dispatch(Job::Assign(local_assignment(64), false))
        .unwrap()
    else {
        panic!("Expected a missing macro")
    };
    // Another controller supplied the exact macro while the prompt was open.
    session
        .link
        .as_mut()
        .unwrap()
        .upload(request.local.as_ref().unwrap())
        .unwrap();
    writes.borrow_mut().clear();
    assert!(matches!(
        session.dispatch(Job::Assign(request, true)),
        Ok(Reply::Updated(..))
    ));
    assert_eq!(writes.borrow().as_slice(), [[2, 12]]);
}

#[test]
fn scan_reads_only_referenced_macro_slots_once_and_ignores_unverified_data() {
    let mut snapshot = Snapshot::default();
    let mut wanted = BTreeMap::new();
    for (key, id) in [(64, 7), (320, 7), (65, 8), (66, 9), (67, 10), (68, 11)] {
        let mut action = Binding::new(ActionKind::MacroRepeat);
        action.value = id;
        snapshot.bindings.insert(key, action.encode().unwrap());
        snapshot.ids.push(id);
        snapshot.names.insert(id, "Example".into());
        if id != 11 {
            wanted.insert(key, "Example".into());
        }
    }
    snapshot.names.insert(8, "Different".into());
    let mut seen = Vec::new();
    let result = bound_macros(&snapshot, wanted, |id| {
        seen.push(id);
        anyhow::ensure!(id != 9, "Read unavailable");
        Ok(Sequence {
            name: if id == 10 { "Changed" } else { "Example" }.into(),
            steps: vec![Step::Delay(10)],
        })
    });
    assert_eq!(seen, [7, 9, 10]);
    assert_eq!(result.into_keys().collect::<Vec<_>>(), [7]);
}

fn low_battery_session(device: &PollingProfiles) -> Session {
    let mut l = device.link(DONGLE);
    let rate = l.polling().unwrap();
    let mut session = Session {
        observed_slot: Some(l.slot().unwrap()),
        link: Some(l),
        rate: Some(rate),
        last_power: Some(Instant::now()),
        power: (Some(10), crate::catalog::Charge::Known(false)),
        policy: Some(RatePolicy::default_bank(Profile {
            hz: rate.hz,
            low: 25,
            eco: true,
            eco_hz: 125,
            ..Profile::default()
        })),
        ..Default::default()
    };
    assert!(matches!(
        session.tick(),
        Some(Reply::Tick(_, _, Some(PollingReading::Live(rate)), _)) if rate.hz == 125
    ));
    session
}

#[test]
fn quit_restores_only_the_overridden_profile_and_rate() {
    for (slot, hz, restore) in [(1, 125, true), (1, 1000, false), (2, 125, false)] {
        let device = PollingProfiles::new([500, 125]);
        let mut s = low_battery_session(&device);
        assert_eq!(device.rates.get(), [125, 125]);
        device.slot.set(slot);
        device.rates.set([hz, 125]);
        assert_eq!(s.restore().is_ok(), restore);
        assert_eq!(device.rates.get(), [if restore { 500 } else { hz }, 125]);
        assert!(s.policy.is_none());
    }
}

#[test]
fn physical_switch_refreshes_keys_once_and_stops_policy_even_at_the_same_rate() {
    let device = PollingProfiles::new([500, 125]);
    let mut s = low_battery_session(&device);
    device.slot.set(2);
    s.power = (Some(80), crate::catalog::Charge::Known(false));
    let Some(Reply::SlotChanged(snap)) = s.tick() else {
        panic!("Expected a full refresh after the slot changed");
    };
    assert_eq!(snap.slot, 2);
    assert!(snap.bindings.contains_key(&64));
    assert!(snap.bindings.contains_key(&320));
    assert!(s.policy.is_none());
    assert_eq!(s.observed_slot, Some(2));
    assert!(s.tick().is_none());
    s.restore().unwrap();
    assert_eq!(device.rates.get(), [125, 125]);
}

#[test]
fn dock_profile_switch_blocks_old_rate_on_both_tick_and_shutdown() {
    for shutdown in [false, true] {
        let device = PollingProfiles::new([500; 2]);
        let (mut s, writes) = recording_session(device.link(DOCK));
        s.policy = Some(RatePolicy::default_bank(Profile {
            hz: 500,
            ..Default::default()
        }));
        assert_eq!(s.rate.unwrap().hz, 1000);
        device.slot.set(2);
        let mut draft = Profile::default();
        draft.maps.insert(64, Binding::new(ActionKind::DoubleClick));
        let inputs = ApplyInputs {
            bank: Some((DOCK, Slot::named(1, "Default"))),
            ..Default::default()
        };
        assert!(
            s.dispatch(Job::Apply(Area::Keys, Box::new(draft), inputs))
                .is_err()
        );
        if shutdown {
            assert!(s.restore().is_err());
        } else {
            assert!(matches!(s.tick(), Some(Reply::SlotChanged(s)) if s.slot == 2));
            s.restore().unwrap();
        }
        assert!(s.policy.is_none());
        assert!(writes.borrow().is_empty());
    }
}

#[test]
fn confirmed_store_refreshes_even_the_same_slot_and_retries_an_unstable_scan() {
    // Match the existing simulated settings so even the confirmed store
    // should have no SETs. A slot press during the first fresh snapshot
    // must not deliver a mixture of settings from both profiles.
    struct SlotWire {
        inner: Box<dyn Transport>,
        reply: [u8; 90],
        slot: u8,
    }
    impl Transport for SlotWire {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            anyhow::ensure!(d[7] >= 128, "Unexpected write");
            self.inner.send(d)?;
            self.reply = self.inner.recv()?;
            match (d[6], d[7]) {
                (5, 0x80 | 0x8a) => {
                    self.reply[5] = 1;
                    self.reply[8] = if d[7] == 0x80 { 1 } else { 5 };
                }
                (5, 0x81) => self.reply[8..10].copy_from_slice(&[5, 1]),
                (5, 0x84) => self.reply[8] = self.slot,
                (4, 0x85) | (2, 0xb0 | 0xa3 | 0x97 | 0x96 | 0xa2) | (21, 0x8b) => {
                    self.reply[8] = d[8];
                }
                (2, 0x8c) => self.slot = 2,
                _ => (),
            }
            self.reply[88] = self.reply[2..88].iter().fold(0, |a, x| a ^ x);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.reply)
        }
    }
    let mut l = crate::simulation::mock(false);
    l.io = Box::new(SlotWire {
        inner: l.io,
        reply: [0; 90],
        slot: 1,
    });
    let (mut session, writes) = recording_session(l);
    session.policy = Some(RatePolicy::default_bank(Profile::default()));
    let request = OnboardRequest {
        expected: None,
        slot: 1,
        profile: Profile {
            active: 0,
            stages: vec![[800; 2]],
            sensitivity: 0,
            speed: 0,
            ..Default::default()
        },
        macros: vec![],
        cycle: false,
    };
    let Reply::OnboardReview(review) = session
        .dispatch(Job::ReviewOnboard(Box::new(request)))
        .unwrap()
    else {
        panic!("Expected the read-only profile review");
    };
    assert!(session.policy.is_some());
    assert_eq!(review.active, 1);
    let stored = session.dispatch(Job::StoreOnboard(review.clone())).unwrap();
    assert!(matches!(stored, Reply::OnboardStored(r) if r == review));
    assert!(session.policy.is_none());
    assert!(session.rate.is_none());
    assert_eq!(session.observed_slot, None);
    assert!(matches!(session.tick(), Some(Reply::Tick(None, ..))));
    assert_eq!(session.observed_slot, None);
    assert!(matches!(session.tick(), Some(Reply::SlotChanged(s)) if s.slot == 2));
    assert_eq!(session.observed_slot, Some(2));
    assert!(writes.borrow().is_empty());
}

#[test]
fn background_reads_never_adopt_an_outside_rate_change() {
    let device = PollingProfiles::new([500, 125]);
    let mut s = low_battery_session(&device);
    device.rates.set([1000, 125]);
    s.last_power = None;
    assert!(matches!(s.tick(), Some(Reply::RateStopped(_))));
    s.restore().unwrap();
    assert_eq!(device.rates.get(), [1000, 125]);
}

#[test]
fn manual_rate_change_rechecks_original_profile_before_and_after_preflight() {
    let device = PollingProfiles::new([500, 500]);
    let mut l = device.link(WIRED);
    let mut p = Profile::default();
    *p.edit_rate(WIRED, false) = 125;
    let rate = l.polling().unwrap();
    let check = l.prepare_apply(Area::Sensor, &p).unwrap();
    device.slot.set(2);
    assert!(l.apply_prepared(check, &p).is_err());
    let mut s = Session {
        link: Some(l),
        observed_slot: Some(1),
        observed_key: Some(Slot::named(1, "Default")),
        rate: Some(rate),
        ..Default::default()
    };
    let inputs = ApplyInputs {
        bank: Some((WIRED, Slot::named(1, "Default"))),
        ..Default::default()
    };
    assert!(matches!(
        s.dispatch(Job::Apply(Area::Sensor, Box::new(p), inputs)),
        Ok(Reply::RateStopped(_))
    ));
    assert_eq!(device.rates.get(), [500, 500]);
}

struct RejectWrites {
    device: Box<dyn Transport>,
    fail: [u8; 2],
}
impl Transport for RejectWrites {
    fn send(&mut self, d: &[u8; 90]) -> Result<()> {
        assert!(
            d[7] >= 128,
            "write before preflight finished: {:?}",
            &d[6..8]
        );
        if d[6..8] == self.fail {
            anyhow::bail!("injected read failure");
        }
        self.device.send(d)
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        self.device.recv()
    }
}

#[test]
fn entire_profile_is_checked_before_allocating_a_local_macro() {
    let local = Sequence {
        name: "Pending".into(),
        steps: vec![Step::Down(4), Step::Up(4)],
    };
    let mut p = Profile::default();
    p.lights.insert(4, Light::default());
    p.maps.insert(
        64,
        Binding {
            kind: ActionKind::MacroRepeat,
            value: 0,
            ..Binding::default()
        },
    );
    p.macro_names.insert(64, local.name.clone());
    for fail in [
        [15, 0x82], // effect
        [15, 0x84], // brightness
        [4, 0x86],  // stages
        [0, 0xc0],  // polling
        [2, 0x96],  // wheel acceleration
        [7, 0x81],  // low power
        [2, 0x8c],  // button read, after the settings checks
    ] {
        let mut l = crate::simulation::mock(false);
        let rate = l.polling().unwrap();
        l.io = Box::new(RejectWrites { device: l.io, fail });
        let mut session = Session {
            rate: Some(rate),
            observed_slot: Some(1),
            observed_key: Some(Slot::named(1, "Default")),
            link: Some(l),
            ..Default::default()
        };
        let error = session
            .dispatch(Job::Apply(
                Area::All,
                Box::new(p.clone()),
                ApplyInputs {
                    bank: Some((DOCK, Slot::named(1, "Default"))),
                    local: vec![local.clone()],
                },
            ))
            .err()
            .expect("apply should fail");
        assert!(
            format!("{error:#}").contains("injected read failure"),
            "{fail:?} {error:#}"
        );
    }
}

#[test]
fn route_change_after_check_prevents_first_write() {
    let mut l = crate::simulation::mock(false);
    let p = Profile::default();
    let check = l.prepare_apply(Area::All, &p).unwrap();
    // A different route may open with the same profile number.
    l.pid = WIRED;
    l.io = Box::new(RejectWrites {
        device: l.io,
        fail: [0, 0],
    });
    assert!(l.apply_prepared(check, &p).is_err());
}

#[test]
fn read_only_diagnostics_block_set_before_the_transport() {
    let mut l = crate::simulation::mock(false);
    l.io = Box::new(ReadOnly(Box::new(RejectWrites {
        device: l.io,
        fail: [0, 0],
    })));
    l.verify().unwrap();
    assert!(
        l.set(6, 3, 2, &[0, 1])
            .unwrap_err()
            .to_string()
            .contains("refused")
    );
}

fn two_slot_mouse(slot: Rc<std::cell::Cell<u8>>, lose_ack: bool) -> Link {
    two_slot_mouse_with_identity(slot, lose_ack, Rc::new(std::cell::Cell::new(47)))
}

fn two_slot_mouse_with_identity(
    slot: Rc<std::cell::Cell<u8>>,
    lose_ack: bool,
    identity: Rc<std::cell::Cell<u8>>,
) -> Link {
    two_slot_mouse_with_headers(slot, lose_ack, move || identity.get())
}

fn two_slot_mouse_with_headers(
    slot: Rc<std::cell::Cell<u8>>,
    lose_ack: bool,
    identity: impl FnMut() -> u8 + 'static,
) -> Link {
    struct Endpoint {
        original: Box<dyn Transport>,
        active: Rc<std::cell::Cell<u8>>,
        identity: Box<dyn FnMut() -> u8>,
        response: [u8; 90],
        lose_ack: bool,
    }
    impl Transport for Endpoint {
        fn send(&mut self, data: &[u8; 90]) -> Result<()> {
            if (data[6], data[7]) == (5, 4) {
                self.active.set(data[8]);
                if self.lose_ack {
                    anyhow::bail!("Simulated lost acknowledgement")
                }
            }
            let mut packet = *data;
            if (data[6], data[7], data[8]) == (2, 0x8c, 0) {
                // In standalone mode the live map follows each hardware switch.
                packet[8] = self.active.get();
                packet[88] = packet[2..88].iter().fold(0, |a, b| a ^ b);
            }
            self.original.send(&packet)?;
            self.response = self.original.recv()?;
            let r = &mut self.response;
            match (data[6], data[7]) {
                (2, 0x8c) | (0, 0x8e) | (21, 0x8b) | (4, 0x86) => r[8] = data[8],
                (2, 0xb0) => {
                    let selected = if data[8] == 0 {
                        self.active.get()
                    } else {
                        data[8]
                    };
                    if r[8] != selected {
                        r[9] = 0;
                    }
                    r[8] = data[8];
                }
                (5, 0x80 | 0x8a | 0x84) => {
                    r[5] = 1;
                    r[8] = match data[7] {
                        0x80 => 2,
                        0x8a => 5,
                        _ => self.active.get(),
                    };
                }
                (5, 0x81) => {
                    r[5] = 3;
                    r[8..11].copy_from_slice(&[5, 1, 2]);
                }
                (5, 0x88) => {
                    r[5] = data[5];
                    r[8..11].copy_from_slice(&data[8..11]);
                    if data[10] == 0 {
                        r[13] = (self.identity)();
                        r[29..35].copy_from_slice(b"Second");
                    }
                }
                _ => {}
            }
            r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            Ok(self.response)
        }
    }
    let mut l = crate::simulation::mock(false);
    l.io = Box::new(Endpoint {
        original: l.io,
        active: slot,
        identity: Box::new(identity),
        response: [0; 90],
        lose_ack,
    });
    l
}

#[test]
fn replacing_an_inactive_slot_after_review_stops_the_entire_transfer() -> Result<()> {
    let identity = Rc::new(std::cell::Cell::new(47));
    let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
        Rc::new(std::cell::Cell::new(1)),
        false,
        identity.clone(),
    ));
    let l = s.link.as_mut().unwrap();
    let review = l.review_onboard(OnboardRequest {
        slot: 2,
        profile: Profile {
            name: "Second".into(),
            ..Default::default()
        },
        macros: vec![],
        cycle: false,
        expected: None,
    })?;
    let error = l
        .store_onboard(&review, |_| {
            identity.set(48);
            Ok(())
        })
        .unwrap_err();
    assert!(format!("{error:#}").contains("replaced"), "{error:#}");
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn a_full_mouse_apply_keeps_saved_dpi_separate_from_live_keys() -> Result<()> {
    let mut link = crate::simulation::mock_with_inventory();
    let original = link.key(1, 64)?;
    let (mut s, writes) = recording_session(link);
    let unit = crate::catalog::units::Unit::new(DOCK, b"receiver", 1);
    let p = Profile {
        stages: vec![[1600, 1600]],
        active: 0,
        maps: [(64, Binding::new(ActionKind::DoubleClick))].into(),
        ..Default::default()
    };
    let inputs = ApplyInputs {
        bank: Some((DOCK, Slot::named(1, "Default"))),
        ..Default::default()
    };
    let mut request = Request {
        id: RequestId(1),
        arrival: None,
        job: Job::Apply(Area::All, Box::new(p), inputs),
    };
    s.arrivals.insert(DOCK, unit);
    assert!(!s.current_request(&request));
    request.arrival = Some(crate::catalog::units::Unit::new(DOCK, b"receiver", 2));
    assert!(!s.current_request(&request));
    request.arrival = Some(unit);
    assert!(s.current_request(&request));
    assert!(matches!(s.dispatch(request.job)?, Reply::Updated(..)));
    let l = s.link.as_mut().unwrap();
    assert_eq!(l.key(1, 64)?, original);
    assert_ne!(l.key(0, 64)?, original);
    assert!(writes.borrow().contains(&[4, 5]));
    Ok(())
}

#[test]
fn mouse_applies_keep_the_original_bank_even_if_the_worker_already_saw_its_replacement()
-> Result<()> {
    for area in [Area::All, Area::Lights, Area::Keys] {
        for refreshed in [false, true] {
            let identity = Rc::new(std::cell::Cell::new(47));
            let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
                Rc::new(std::cell::Cell::new(2)),
                false,
                identity.clone(),
            ));
            let inputs = ApplyInputs {
                bank: Some((DOCK, s.observed_key.clone().unwrap())),
                ..Default::default()
            };
            let p = Profile {
                lights: [(4, Light::default())].into(),
                ..Default::default()
            };
            let job = Job::Apply(area, Box::new(p), inputs);
            assert_eq!(job.arrival_pid(), Some(DOCK));
            identity.set(48);
            if refreshed {
                s.observed_key = Some(s.link.as_mut().unwrap().mouse_key(2)?);
            }
            let error = s.dispatch(job).err().expect("stale bank");
            assert!(
                format!("{error:#}").contains(if refreshed {
                    "profile changed"
                } else {
                    "profile was replaced"
                }),
                "{error:#}"
            );
            assert!(writes.borrow().is_empty());
        }
    }
    Ok(())
}

#[test]
fn live_sensor_edits_require_the_original_bank_before_writing_stages() -> Result<()> {
    for restoring in [false, true] {
        for (guid, refreshed) in [(47, false), (48, false), (48, true)] {
            let identity = Rc::new(std::cell::Cell::new(47));
            let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
                Rc::new(std::cell::Cell::new(2)),
                false,
                identity.clone(),
            ));
            let target = EditTarget::Live(s.observed_key.clone().unwrap());
            let job = Job::Edit(
                DOCK,
                target.clone(),
                Area::Sensor,
                Box::new(Profile {
                    stages: vec![[1600; 2]],
                    active: 0,
                    ..Default::default()
                }),
                Fields {
                    dpi: true,
                    restoring,
                    ..Default::default()
                },
            );
            identity.set(guid);
            if refreshed {
                s.observed_key = Some(s.link.as_mut().unwrap().mouse_key(2)?);
            }
            let (result, _, evidence) = s.dispatch_report(job);
            if guid == 47 {
                assert!(matches!(result?, Reply::Updated(..)));
                assert_eq!(*writes.borrow(), [[4, 6], [4, 5]]);
                continue;
            }
            let mut assignment = local_assignment(65);
            assignment.target = target;
            assert!(s.dispatch(Job::Assign(assignment, true)).is_err());
            assert!(
                writes.borrow().is_empty(),
                "restoring={restoring}, refreshed={refreshed}, writes={writes:?}"
            );
            let error = result.err().expect("stale mouse bank");
            assert!(format!("{error:#}").contains(if refreshed {
                "profile changed"
            } else {
                "profile was replaced"
            }));
            assert_eq!(evidence, Some(WriteEvidence::NotSent));
        }
    }
    Ok(())
}

fn approved_preview() -> Result<(Session, Writes, Rc<std::cell::Cell<u8>>)> {
    let identity = Rc::new(std::cell::Cell::new(47));
    let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
        Rc::new(std::cell::Cell::new(2)),
        false,
        identity.clone(),
    ));
    let key = s.link.as_mut().unwrap().mouse_key(2)?;
    let unit = crate::catalog::units::Unit::new(DOCK, b"receiver", 1);
    s.arrivals.insert(DOCK, unit);
    s.usb.push(DOCK);
    s.play_startup(
        startup_group(Output::Mouse, 2),
        &s.arrivals.clone(),
        Some(key),
    )?;
    assert!(!writes.borrow().is_empty());
    writes.borrow_mut().clear();
    Ok((s, writes, identity))
}

#[test]
fn startup_cannot_join_an_unrelated_scene_token() -> Result<()> {
    let (mut s, writes, _) = approved_preview()?;
    let key = s.link.as_mut().unwrap().mouse_key(2)?;
    let mut group = startup_group(Output::Dock, 2);
    assert!(
        s.play_startup(group.clone(), &s.arrivals.clone(), Some(key.clone()))
            .is_err()
    );
    assert_eq!(s.scene_tokens(), [(Output::Mouse, 7)].into());
    assert!(writes.borrow().is_empty());
    group.token = 8;
    s.play_startup(group, &s.arrivals.clone(), Some(key))?;
    s.stop_group(8, None)?;
    assert_eq!(s.scene_tokens(), [(Output::Mouse, 7)].into());
    Ok(())
}

#[test]
fn game_lighting_cannot_restore_a_startup_preview_after_its_slot_is_replaced() -> Result<()> {
    let color = serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}});
    let paint = crate::chroma::fixture(crate::chroma::Kind::Mouse, color);
    for when in 0..3 {
        let (mut s, writes, identity) = approved_preview()?;
        let link = s.link.as_mut().unwrap();
        if when == 0 {
            identity.set(48);
            assert!(s.live.game(link, Target::Mouse, 2, &paint, true).is_err());
            assert!(s.live.tick(link, None, &s.lighting).is_err());
            assert!(s.live.tokens().is_empty());
        } else {
            s.live.game(link, Target::Mouse, 2, &paint, true)?;
            s.live.tick(link, None, &s.lighting)?;
            assert!(!writes.borrow().is_empty());
            writes.borrow_mut().clear();
            identity.set(48);
            if when == 1 {
                assert!(s.live.stop_game(link, Target::Mouse).is_err());
            } else {
                s.live.invalidate();
                assert!(s.live.tick(link, None, &s.lighting).is_err());
            }
            assert!(s.live.tokens().is_empty());
        }
        assert!(s.live.game_owner(Target::Mouse).is_none());
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn replacing_a_startup_preview_keeps_the_slot_guard_on_inherited_backups() -> Result<()> {
    for stale_on_start in [false, true] {
        let (mut s, writes, identity) = approved_preview()?;
        let mut scene = startup_group(Output::Mouse, 2);
        scene.token = 8;
        scene.replacing.insert(Output::Mouse, 7);
        if stale_on_start {
            identity.set(48);
            assert!(s.play_group(scene, &s.arrivals.clone()).is_err());
            assert_eq!(s.scene_tokens()[&Output::Mouse], 7);
            assert!(
                s.live
                    .tick(s.link.as_mut().unwrap(), None, &s.lighting)
                    .is_err()
            );
            assert!(s.live.tokens().is_empty());
        } else {
            s.play_group(scene, &s.arrivals.clone())?;
            assert_eq!(s.scene_tokens()[&Output::Mouse], 8);
            writes.borrow_mut().clear();
            identity.set(48);
            assert!(s.stop_group(8, None).is_err());
        }
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn startup_does_not_restore_a_scene_over_a_reused_named_slot() -> Result<()> {
    use crate::catalog::units::Unit;
    use std::cell::Cell;
    let identity = Rc::new(Cell::new(47));
    let (mut s, writes) = recording_session(two_slot_mouse_with_identity(
        Rc::new(Cell::new(2)),
        false,
        identity.clone(),
    ));
    let key = s.link.as_mut().unwrap().mouse_key(2)?;
    assert_eq!(key.label, "Second");
    let unit = Unit::new(DOCK, b"receiver", 1);
    let checks = BTreeMap::from([(DOCK, unit)]);
    s.arrivals = checks.clone();
    s.usb.push(DOCK);
    let group = startup_group(Output::Mouse, 2);
    identity.set(48);
    assert!(
        s.play_startup(group.clone(), &checks, Some(key.clone()))
            .is_err()
    );
    assert!(writes.borrow().is_empty());
    identity.set(47);
    s.play_startup(group, &checks, Some(key))?;
    assert!(!writes.borrow().is_empty());
    writes.borrow_mut().clear();
    identity.set(48);
    s.live.invalidate();
    assert!(
        s.live
            .tick(s.link.as_mut().unwrap(), None, &s.lighting)
            .is_err()
    );
    assert!(s.scene_tokens().is_empty());
    s.stop_group(7, None)?;
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn existing_mouse_profiles_keep_button_and_wheel_edits_after_hardware_switches() {
    for pid in [DONGLE, WIRED, DOCK] {
        let active = Rc::new(std::cell::Cell::new(2));
        let mut link = two_slot_mouse(active.clone(), false);
        link.pid = pid;
        let key = link.mouse_key(2).unwrap();
        let (mut session, writes) = recording_session(link);
        let mut wrong = key.clone();
        wrong.identity = Some([9; 16]);
        let mut request = local_assignment(65);
        request.pid = pid;
        request.target = EditTarget::Stored(wrong.clone());
        assert!(session.dispatch(Job::Assign(request, true)).is_err());
        let mode = |slot: Slot| {
            Job::Edit(
                pid,
                EditTarget::Stored(slot),
                Area::Wheel,
                Box::new(Profile {
                    mode: 1,
                    ..Default::default()
                }),
                Fields {
                    mode: true,
                    ..Default::default()
                },
            )
        };
        assert!(session.dispatch(mode(wrong)).is_err());
        assert!(writes.borrow().is_empty());

        let request = Assignment {
            pid,
            key: 65,
            target: EditTarget::Stored(key.clone()),
            binding: Binding::new(ActionKind::Disabled),
            name: None,
            local: None,
        };
        session
            .dispatch(Job::Assign(Box::new(request), false))
            .unwrap();
        session.dispatch(mode(key)).unwrap();
        for id in [1, 2] {
            active.set(id);
            let Some(Reply::SlotChanged(s)) = session.tick() else {
                panic!()
            };
            assert_eq!(s.slot, id);
            assert_eq!(s.bindings[&65] == [0; 7], id == 2);
            assert_eq!(s.profile.mode, id - 1);
        }
        assert_eq!(*writes.borrow(), [[2, 12], [2, 0x30]]);
    }
}

#[test]
fn linked_slot_discovery_is_read_only_and_switch_rechecks_the_picked_identity() -> Result<()> {
    let active = Rc::new(std::cell::Cell::new(1));
    let uuid = Rc::new(std::cell::Cell::new(47));
    let (mut session, writes) = recording_session(two_slot_mouse_with_identity(
        active.clone(),
        false,
        uuid.clone(),
    ));
    let slots = session.read_slots(DOCK)?;
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0], Slot::named(1, "Default"));
    assert_eq!(slots[1].label, "Second");
    assert!(slots[1].identifies_bank());
    assert!(session.read_slots(WIRED).is_err());
    assert_eq!(active.get(), 1);
    assert!(writes.borrow().is_empty());

    let ticket = profiles::Switch {
        overlay: None,
        pid: DOCK,
        mouse: true,
        target: slots[1].clone(),
        from: Some(slots[0].clone()),
        rule: None,
        temporary: true,
        resume_only: false,
    };
    // The name and number are unchanged, but the profile was replaced.
    uuid.set(48);
    assert!(session.switch_profile(ticket.clone()).is_err());
    assert!(writes.borrow().is_empty());
    uuid.set(47);
    let changed = session.switch_profile(ticket.clone())?;
    assert_eq!(
        (changed.previous, changed.selected),
        (slots[0].clone(), slots[1].clone())
    );
    assert_eq!(active.get(), 2);
    let restore = profiles::Switch {
        target: slots[0].clone(),
        from: Some(slots[1].clone()),
        ..ticket
    };
    session.switch_profile(restore)?;
    assert_eq!(active.get(), 1);
    assert_eq!(*writes.borrow(), [[5, 4], [5, 4]]);
    Ok(())
}

#[test]
fn linked_slot_reads_pin_the_same_transport_without_claiming_a_profile_change() {
    for (pid, master) in [
        (DOCK, DOCK),
        (DONGLE, DONGLE),
        (0x0290, DOCK),
        (0x00a7, 0x00a7),
    ] {
        let unit = crate::catalog::units::Unit::new(master, b"physical", 1);
        let mut session = Session::default();
        session.usb.push(master);
        if pid != master {
            session.radios.insert(pid, master);
        }
        for job in [Job::ReadSlots(pid), Job::ReadMacroStorage(pid)] {
            session.arrivals.insert(master, unit);
            let mut req = Request {
                id: RequestId(1),
                job,
                arrival: None,
            };
            assert_eq!(req.job.arrival_pid(), Some(pid));
            assert_eq!(req.job.profile_pid(), None);
            assert!(!session.current_request(&req));
            req.arrival = Some(unit);
            assert!(session.current_request(&req));
            session.arrivals.insert(
                master,
                crate::catalog::units::Unit::new(master, b"physical", 2),
            );
            assert!(!session.current_request(&req));
        }
    }
}

#[test]
fn a_dedicated_dpi_edit_keeps_the_key_verified_by_the_local_profile() -> Result<()> {
    let active = Rc::new(std::cell::Cell::new(2));
    let replace = Rc::new(std::cell::Cell::new(false));
    let mut id = 47;
    let link = two_slot_mouse_with_headers(active, false, {
        let replace = replace.clone();
        move || {
            let current = id;
            if replace.take() {
                id += 1;
            }
            current
        }
    });
    let (mut session, writes) = recording_session(link);
    let key = session.observed_key.unwrap();
    let link = session.link.as_mut().unwrap();
    let profile = Profile::default();
    let mut check = link.prepare_apply(Area::Keys, &profile)?;
    check.pin_live(link, &key)?;
    let (state, _) = LocalState::switch(link, &check, &key, &profile, None, Some([1600; 2]))?;
    let mut state = state.unwrap();
    writes.borrow_mut().clear();
    replace.set(true);
    assert!(state.change_dpi(link, &key, [2600; 2]).is_err());
    assert!(!replace.get());
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn a_same_name_replacement_during_mouse_selection_never_gets_activated() -> Result<()> {
    let active = Rc::new(std::cell::Cell::new(1));
    let target = two_slot_mouse(active.clone(), false).mouse_key(2)?;
    let mut first = Some(47);
    let link =
        two_slot_mouse_with_headers(active.clone(), false, move || first.take().unwrap_or(48));
    let (mut session, writes) = recording_session(link);
    let ticket = profiles::Switch {
        overlay: None,
        pid: DOCK,
        mouse: true,
        from: Some(Slot::named(1, "Default")),
        target,
        rule: None,
        temporary: false,
        resume_only: false,
    };
    assert!(session.switch_profile(ticket).is_err());
    assert_eq!(active.get(), 1);
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn header_activates_existing_slot_once_and_rejects_changed_occupants() {
    use profiles::Switch;
    let active = Rc::new(std::cell::Cell::new(1));
    let (mut session, writes) = recording_session(two_slot_mouse(active.clone(), true));
    let mut select = Switch {
        overlay: None,
        pid: DOCK,
        mouse: true,
        from: Some(Slot::named(1, "Default")),
        target: Slot::named(2, "Wrong"),
        rule: None,
        temporary: false,
        resume_only: false,
    };
    assert!(session.switch_profile(select.clone()).is_err());
    select.target = Slot::named(2, "Second");
    select.target.identity = Some([9; 16]);
    assert!(session.switch_profile(select.clone()).is_err());
    assert!(writes.borrow().is_empty());
    select.target.identity = None;
    let changed = session.switch_profile(select.clone()).unwrap();
    assert_eq!(changed.previous.id, 1);
    assert_eq!(changed.selected.id, 2);
    assert_eq!(active.get(), 2);
    assert!(session.switch_profile(select).is_err());
    assert_eq!(*writes.borrow(), [[5, 4]]);
}

// Another controller selects the requested bank while either the receiver
// refuses to forward our SET or the firmware explicitly rejects it.
#[derive(Clone, Copy, PartialEq)]
enum SwitchFailure {
    BeforeSend,
    Rejected,
}

fn refuse_switch(link: Link, active: Rc<std::cell::Cell<u8>>, failure: SwitchFailure) -> Link {
    struct RefuseSwitch {
        inner: Box<dyn Transport>,
        active: Rc<std::cell::Cell<u8>>,
        failure: SwitchFailure,
    }
    impl Transport for RefuseSwitch {
        fn send(&mut self, p: &[u8; 90]) -> Result<()> {
            self.send_observed(p, &std::cell::Cell::new(false))
        }
        fn send_observed(&mut self, p: &[u8; 90], written: &std::cell::Cell<bool>) -> Result<()> {
            if p[6..8] == [5, 4] && self.failure == SwitchFailure::BeforeSend {
                self.active.set(p[8]);
                anyhow::bail!("Receiver declined the switch");
            }
            self.inner.send_observed(p, written)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut reply = self.inner.recv()?;
            if reply[6..8] == [5, 4] {
                reply[0] = 3;
            }
            Ok(reply)
        }
    }
    Link {
        pid: link.pid,
        io: Box::new(RefuseSwitch {
            inner: link.io,
            active,
            failure,
        }),
    }
}

#[test]
fn a_matching_selector_after_a_refusal_does_not_approve_a_switch() -> Result<()> {
    for failure in [SwitchFailure::BeforeSend, SwitchFailure::Rejected] {
        let active = Rc::new(std::cell::Cell::new(1));
        let (mut session, writes) = recording_session(two_slot_mouse(active.clone(), false));
        let link = session.link.take().unwrap();
        session.link = Some(refuse_switch(link, active.clone(), failure));
        let (reply, status, write) = session.dispatch_report(Job::Switch(profiles::Switch {
            overlay: None,
            pid: DOCK,
            mouse: true,
            from: Some(Slot::named(1, "Default")),
            target: Slot::named(2, "Second"),
            rule: None,
            temporary: false,
            resume_only: false,
        }));
        assert!(matches!(reply?, Reply::Switched(Err(_))));
        assert_eq!(active.get(), 2);
        assert_eq!(session.observed_slot, Some(1));
        match failure {
            SwitchFailure::BeforeSend => {
                assert!(writes.borrow().is_empty());
                assert!(status.is_none());
                assert_eq!(write, Some(WriteEvidence::NotSent));
            }
            SwitchFailure::Rejected => {
                assert_eq!(*writes.borrow(), [[5, 4]]);
                assert_eq!(status.and_then(|s| s.code_for(DOCK)), Some(3));
                assert_eq!(write, None);
            }
        }
    }
    Ok(())
}

#[test]
fn standalone_dock_light_requires_the_same_unowned_usb_arrival() -> Result<()> {
    use crate::catalog::units::Unit;
    use std::sync::atomic::AtomicBool;
    let first = Unit::new(DOCK, b"dock", 1);
    let next = Unit::new(DOCK, b"dock", 2);
    let mut session = Session::default();
    session.arrivals.insert(DOCK, first);
    let blocked = AtomicBool::new(false);
    let untouched = || -> Result<Link> { panic!("opened an unauthorized dock") };
    let usb = || Ok(crate::simulation::dock([2, 1, 0, 0xe3, 0, 255, 255]));
    let mut request = Request {
        id: RequestId(1),
        job: Job::DockLight(first, None),
        arrival: None,
    };
    assert!(!request.job.writes_lighting());
    assert!(!session.current_request(&request));
    request.arrival = Some(first);
    assert!(session.current_request(&request));
    let before = session.dock_light(first, None, &blocked, usb)?;
    let edit = Some((
        before,
        Light {
            effect: 1,
            ..before.light
        },
    ));
    request.job = Job::DockLight(first, edit);
    assert!(request.job.writes_lighting());
    assert!(session.current_request(&request));
    session.arrivals.insert(DOCK, next);
    assert!(!session.current_request(&request));
    request.arrival = Some(next);
    assert!(!session.current_request(&request));
    assert!(
        session
            .dock_light(first, edit, &blocked, untouched)
            .is_err()
    );
    session.arrivals.insert(DOCK, first);
    session.link = Some(crate::simulation::mock(false));
    assert!(
        session
            .dock_light(first, edit, &blocked, untouched)
            .is_err()
    );
    session.link.as_mut().unwrap().pid = DONGLE;
    assert!(
        session
            .dock_light(first, edit, &AtomicBool::new(true), untouched)
            .is_err()
    );
    session.lighting_disabled = true;
    assert!(
        session
            .dock_light(first, edit, &blocked, untouched)
            .is_err()
    );
    session.lighting_disabled = false;
    let after = session.dock_light(first, edit, &blocked, usb)?;
    assert_eq!(after.light.effect, 1);
    assert_eq!(session.link.as_ref().unwrap().pid, DONGLE);
    assert!(matches!(
        reject_for_pairing(request.job),
        Reply::DockLight(unit, true, Err(_)) if unit == first
    ));
    Ok(())
}

const SOLO_NAGA: [u8; 7] = [2, 1, 0, 0xe8, 0, 255, 255];
const SHARED_NAGA: [u8; 7] = [2, 1, 0, 0xe8, 1, 2, 0x90];

fn dock_preview(slots: [u8; 7]) -> Result<(Session, Writes)> {
    let (mut session, writes) = recording_session(crate::simulation::dock(slots));
    session.usb.push(DOCK);
    session
        .arrivals
        .insert(DOCK, crate::catalog::units::Unit::new(DOCK, b"dock", 1));
    if slots == SHARED_NAGA {
        session.radios.insert(0x290, DOCK);
    }
    session.live.preview(
        session.link.as_mut().unwrap(),
        crate::studio::Request {
            pid: DOCK,
            slot: 1,
            token: 7,
            start: Instant::now(),
            replacing: BTreeMap::new(),
            targets: [(
                Target::Dock,
                crate::studio::Program::Preset(Light {
                    effect: 1,
                    level: 0,
                    ..Default::default()
                }),
            )]
            .into(),
        },
        None,
    )?;
    assert_eq!(session.scene_tokens()[&Output::Dock], 7);
    assert_eq!(
        session
            .link
            .as_mut()
            .unwrap()
            .read_light_raw(DOCK_ZONE, 0)?
            .1,
        0
    );
    writes.borrow_mut().clear();
    Ok((session, writes))
}

#[test]
fn dock_population_change_returns_live_lights_and_polling_before_sharing_changes() -> Result<()> {
    for (slots, remove) in [(SOLO_NAGA, None), (SHARED_NAGA, Some(0x290))] {
        let (mut session, writes) = dock_preview(slots)?;
        let link = session.link.as_mut().unwrap();
        let inventory = crate::pairing::Inventory::read(link)?;
        let baseline = link.read_light_raw(DOCK_ZONE, 1)?;
        session.policy = Some(RatePolicy::default_bank(Profile {
            hz: 1000,
            smart: true,
            ..Default::default()
        }));
        session.rate = Some(link.set_rate(session.rate.unwrap(), 500)?);
        writes.borrow_mut().clear();
        session.release_receiver(
            session.arrival(DOCK).unwrap(),
            inventory,
            remove,
            &input_mode::Modes::default(),
            &AtomicBool::new(false),
            &|_| {},
        )?;
        assert_eq!(*writes.borrow(), [[15, 2], [15, 4], [0, 0x40]]);
        assert!(session.policy.is_none() && session.rate.is_none());
        assert!(session.scene_tokens().is_empty() && session.radios.is_empty());
        let link = session.link.as_mut().unwrap();
        assert_eq!(link.read_light_raw(DOCK_ZONE, 0)?, baseline);
        assert_eq!(link.read_light_raw(DOCK_ZONE, 1)?, baseline);
        assert_eq!(link.polling()?.hz, 1000);
        writes.borrow_mut().clear();
        session.restore()?;
        assert!(writes.borrow().is_empty());
        // Until the changed slot list is confirmed this is still the
        // original profile. Returning a SlotChanged here would replay it.
        assert!(matches!(session.tick(), Some(Reply::Tick(_, _, _, _))));
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn dock_population_change_rejects_other_units_and_unreviewed_origins() -> Result<()> {
    let (mut session, writes) = dock_preview(SHARED_NAGA)?;
    let unit = session.arrival(DOCK).unwrap();
    let replacement = crate::catalog::units::Unit::new(DOCK, b"dock", 2);
    let inventory = crate::pairing::Inventory::read(session.link.as_mut().unwrap())?;
    let blocked = AtomicBool::new(false);
    for job in [
        Job::InspectDock(DOCK),
        Job::Pair(DOCK, crate::pairing::Kind::Keyboard),
        Job::Unpair(DOCK, 0x290),
    ] {
        let mut request = Request {
            id: RequestId(1),
            job,
            arrival: Some(unit),
        };
        assert_eq!(request.job.profile_pid(), Some(DOCK));
        assert!(session.current_request(&request));
        request.arrival = Some(replacement);
        assert!(!session.current_request(&request));
        request.arrival = None;
        assert!(!session.current_request(&request));
    }
    assert!(
        session
            .release_receiver(
                replacement,
                inventory,
                Some(0x290),
                &input_mode::Modes::default(),
                &blocked,
                &|_| {}
            )
            .is_err()
    );
    let ambiguous =
        crate::pairing::Inventory::read(&mut crate::simulation::dock([2, 1, 0, 0xe8, 1, 0, 0xe3]))?;
    assert!(
        session
            .release_receiver(
                unit,
                ambiguous,
                None,
                &input_mode::Modes::default(),
                &blocked,
                &|_| {}
            )
            .is_err()
    );
    assert_eq!(session.scene_tokens()[&Output::Dock], 7);
    let other = crate::pairing::Inventory::read(&mut crate::simulation::dock(SOLO_NAGA))?;
    assert!(
        session
            .release_receiver(
                unit,
                other,
                None,
                &input_mode::Modes::default(),
                &blocked,
                &|_| {}
            )
            .is_err()
    );
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn dock_population_change_leaves_a_foreign_color_alone_and_never_retries_a_failed_release()
-> Result<()> {
    struct LostAck(Box<dyn Transport>);
    impl Transport for LostAck {
        fn send(&mut self, d: &[u8; 90]) -> Result<()> {
            self.0.send(d)?;
            if d[6..8] == [15, 2] {
                anyhow::bail!("Lost lighting acknowledgement");
            }
            Ok(())
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.recv()
        }
    }
    for lost_ack in [false, true] {
        let (mut session, writes) = dock_preview(SOLO_NAGA)?;
        let mut link = session.link.take().unwrap();
        let inventory = crate::pairing::Inventory::read(&mut link)?;
        if lost_ack {
            link.io = Box::new(LostAck(link.io));
        } else {
            link.request(BASE, 15, 2, 9, &[0, DOCK_ZONE, 1, 0, 0, 1, 25, 56, 8])?;
        }
        session.link = Some(link);
        writes.borrow_mut().clear();
        let events = std::cell::RefCell::new(Vec::new());
        let unit = session.arrival(DOCK).unwrap();
        assert!(
            session
                .release_receiver(
                    unit,
                    inventory,
                    None,
                    &input_mode::Modes::default(),
                    &AtomicBool::new(false),
                    &|reply| { events.borrow_mut().push(reply) }
                )
                .is_err()
        );
        assert!(
            matches!(events.borrow().as_slice(), [Reply::ReleasedRadio(u, DOCK)] if *u == unit)
        );
        session.restore()?;
        assert!(matches!(session.tick(), Some(Reply::Tick(_, _, _, _))));
        assert_eq!(writes.borrow().len(), usize::from(lost_ack));
        let (actual, level) = session
            .link
            .as_mut()
            .unwrap()
            .read_light_raw(DOCK_ZONE, 0)?;
        assert_eq!(level, 0);
        if lost_ack {
            assert_eq!(actual.effect, 0);
        } else {
            assert_eq!(actual.rgb, [25, 56, 8]);
        }
    }
    Ok(())
}

#[test]
fn dock_population_change_never_restores_on_opt_out_sleep_or_an_unrelated_connection() -> Result<()>
{
    for fault in 0..3 {
        let (mut session, writes) = dock_preview(SOLO_NAGA)?;
        let mut slots = SOLO_NAGA;
        if fault == 1 {
            slots[1] = 0;
        } else if fault == 2 {
            // The pairing handle now reports a different mouse. Never
            // restore the old Naga settings onto it.
            slots[3] = 0xe3;
        }
        let inventory = crate::pairing::Inventory::read(&mut crate::simulation::dock(slots))?;
        session.release_receiver(
            session.arrival(DOCK).unwrap(),
            inventory,
            None,
            &input_mode::Modes::default(),
            &AtomicBool::new(fault == 0),
            &|_| {},
        )?;
        assert_eq!(session.scene_tokens().is_empty(), fault != 2);
        assert!(writes.borrow().is_empty());
    }
    Ok(())
}

#[test]
fn dock_population_change_does_not_release_a_naga_on_its_own_receiver() -> Result<()> {
    let mut mouse = crate::simulation::mock(false);
    mouse.pid = DONGLE;
    let (mut session, writes) = recording_session(mouse);
    session.usb = vec![DOCK, DONGLE];
    let dock = crate::catalog::units::Unit::new(DOCK, b"dock", 1);
    session.arrivals.insert(DOCK, dock);
    session.policy = Some(RatePolicy::default_bank(Profile {
        smart: true,
        hz: 500,
        ..Default::default()
    }));
    let inventory = crate::pairing::Inventory::read(&mut crate::simulation::dock(SHARED_NAGA))?;
    session.release_receiver(
        dock,
        inventory,
        Some(DONGLE),
        &input_mode::Modes::default(),
        &AtomicBool::new(false),
        &|_| {},
    )?;
    assert_eq!(session.link.as_ref().unwrap().pid, DONGLE);
    assert!(session.policy.is_some_and(|p| p.profile.smart));
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn standalone_dock_retires_only_a_confirmed_missing_dedicated_mouse() -> Result<()> {
    let (mut session, writes) = recording_session(crate::simulation::mock(false));
    session.power = (Some(90), crate::catalog::Charge::Known(false));
    session.policy = Some(RatePolicy::default_bank(Profile {
        smart: true,
        ..Profile::default()
    }));
    let mut scan = Inventory {
        usb: vec![DOCK],
        ..Default::default()
    };
    for slots in [
        None,
        Some([2, 0, 0, 0xe8, 0, 255, 255]),
        Some([2, 1, 0, 0xe8, 1, 2, 0x90]),
        Some([2, 1, 0, 0xe3, 1, 0, 0xa8]),
        Some([2, 1, 0, 0xe3, 1, 2, 0xff]),
    ] {
        scan.receiver_slots.clear();
        if let Some(slots) = slots {
            scan.receiver_slots.insert(
                DOCK,
                crate::pairing::Inventory::read(&mut crate::simulation::dock(slots))?,
            );
        }
        session.retire_missing_dock_mouse(&scan);
        assert!(session.link.is_some() && session.policy.is_some());
    }
    scan.receiver_slots.insert(
        DOCK,
        crate::pairing::Inventory::read(&mut crate::simulation::dock([2, 1, 0, 0xe3, 1, 2, 0x90]))?,
    );
    scan.paired_routes.insert(DOCK);
    session.retire_missing_dock_mouse(&scan);
    assert!(session.link.is_some());
    scan.paired_routes.clear();
    session.retire_missing_dock_mouse(&scan);
    assert!(session.link.is_none() && session.policy.is_none());
    assert!(session.observed_slot.is_none() && session.rate.is_none());
    assert_eq!(session.power, (None, crate::catalog::Charge::Unavailable));
    assert!(writes.borrow().is_empty());

    let mut direct = crate::simulation::mock(false);
    direct.pid = DONGLE;
    session.link = Some(direct);
    session.retire_missing_dock_mouse(&scan);
    assert_eq!(session.link.unwrap().pid, DONGLE);
    Ok(())
}

#[test]
fn shared_dock_profile_keeps_other_controls_and_never_arms_a_read_only_rate() -> Result<()> {
    struct Shared(Box<dyn Transport>);
    impl Transport for Shared {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.0.send(packet)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            let mut reply = self.0.recv()?;
            match reply[6..8] {
                [0, 0xbf] => {
                    reply[5] = 7;
                    reply[8..15].copy_from_slice(&[2, 1, 0, 0xe8, 1, 2, 0x90]);
                }
                [0, 0xc0] => reply[0] = 5,
                [0, 0x8e] => reply[9] = 1,
                _ => return Ok(reply),
            }
            reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
            Ok(reply)
        }
    }
    let (mut session, writes) =
        recording_session(two_slot_mouse(Rc::new(std::cell::Cell::new(1)), false));
    let mut link = session.link.take().unwrap();
    link.io = Box::new(Shared(link.io));
    session.link = Some(link);
    let key = Slot::named(1, "Default");
    for (hz, smart, warn) in [
        (1000, false, false),
        (1000, true, true),
        (8000, false, true),
    ] {
        let rule = Profile {
            hz,
            game_hz: 1000,
            smart,
            ..Default::default()
        };
        session.policy = Some(RatePolicy::default_bank(rule.clone()));
        let result = session.switch_profile(profiles::Switch {
            overlay: None,
            pid: DOCK,
            target: key.clone(),
            from: Some(key.clone()),
            mouse: true,
            temporary: false,
            resume_only: true,
            rule: Some(Box::new(rule)),
        })?;
        assert_eq!(result.warning.is_some(), warn);
        assert!(
            matches!(result.active, profiles::Active::Mouse(s) if s.shared_hz == Some(1000) && !s.profile.smart)
        );
        assert!(session.policy.is_none() && session.rate.is_none());
        session.last_power = None;
        assert!(matches!(
            session.tick(),
            Some(Reply::Tick(_, _, Some(PollingReading::SharedDock(1000)), _))
        ));
    }
    assert!(writes.borrow().is_empty());
    Ok(())
}

#[test]
fn returning_to_a_linked_slot_rearms_its_rule_without_applying_the_saved_profile() {
    let active = Rc::new(std::cell::Cell::new(1));
    let (mut session, writes) = recording_session(two_slot_mouse(active.clone(), false));
    let rule = Profile {
        hz: 1000,
        game_hz: 8000,
        smart: true,
        ..Default::default()
    };
    session.policy = Some(RatePolicy::default_bank(rule.clone()));
    for id in [2, 1] {
        active.set(id);
        assert!(matches!(session.tick(),Some(Reply::SlotChanged(s)) if s.slot==id));
        assert!(session.policy.is_none());
    }
    let key = Slot::named(1, "Default");
    let resume = profiles::Switch {
        overlay: None,
        pid: DOCK,
        target: key.clone(),
        from: Some(key),
        mouse: true,
        temporary: false,
        resume_only: true,
        rule: Some(Box::new(rule)),
    };
    let result = session.switch_profile(resume.clone()).unwrap();
    assert!(
        matches!(result.active,profiles::Active::Mouse(s) if s.profile.smart && s.profile.game_hz==8000)
    );
    assert_eq!(
        session.policy.as_ref().unwrap().profile.desired(
            None,
            crate::catalog::Charge::Known(false),
            true,
            "game.exe"
        ),
        Some(8000)
    );
    active.set(2);
    assert!(session.switch_profile(resume).is_err());
    assert!(writes.borrow().is_empty());
}

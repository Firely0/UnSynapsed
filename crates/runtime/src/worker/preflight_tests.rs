//! Exercise the same worker sequence as the desktop. A rejected request
//! must not allocate flash, change another setting, or stop live automation.
use super::*;
use crate::link::{ReadOnly, Transport};
use crate::simulation::PollingProfiles;
use std::{cell::RefCell, rc::Rc};

type Writes = Rc<RefCell<Vec<[u8; 2]>>>;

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
        link: Some(link),
        ..Default::default()
    };
    (session, writes)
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
        EditTarget::Live(2),
        Area::Lights,
        Box::new(profile.clone()),
        Fields::default(),
    );
    s.before_lighting_change(&stale)?;
    assert!(s.dispatch(stale).is_err());
    let mut invalid = profile.clone();
    invalid.lights.get_mut(&DOCK_ZONE).unwrap().level = 101;
    let invalid = Job::Apply(Area::Lights, Box::new(invalid), vec![]);
    s.before_lighting_change(&invalid)?;
    assert!(s.dispatch(invalid).is_err());
    assert!(writes.borrow().is_empty());
    let color = [0x56, 0x34, 0x12];
    for id in [zone, DOCK_ZONE] {
        assert_eq!(s.link.as_mut().unwrap().read_light_raw(id, 0)?.0.rgb, color);
    }
    let accepted = Job::Apply(Area::Lights, Box::new(profile), vec![]);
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
                EditTarget::Live(1),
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
    session.policy = Some(profile.clone());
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
                EditTarget::Live(1),
                Area::Sensor,
                Box::new(profile.clone()),
                fields,
            ))
            .unwrap();
        assert!(matches!(result, Reply::Updated(..)));
        assert_eq!(session.rate.unwrap().hz, 125);
        assert_eq!(session.policy.as_ref().unwrap().hz, base.hz);
        assert_eq!(session.policy.as_ref().unwrap().smart, active);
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
    let apply = |area| Job::Apply(area, Box::default(), vec![]);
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
            EditTarget::Live(1),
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
                    EditTarget::Live(slot),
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
                EditTarget::Live(1),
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
        target: EditTarget::Live(1),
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
    let Reply::ActivationUpload(ticket) =
        session.dispatch(Job::Activate(Box::new(request()?), false))?
    else {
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
    request.target = EditTarget::Live(2);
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
        power: (Some(10), false),
        policy: Some(Profile {
            hz: rate.hz,
            low: 25,
            eco: true,
            eco_hz: 125,
            ..Profile::default()
        }),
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
    s.power = (Some(80), false);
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
        s.policy = Some(Profile {
            hz: 500,
            ..Default::default()
        });
        assert_eq!(s.rate.unwrap().hz, 1000);
        device.slot.set(2);
        let mut draft = Profile::default();
        draft.maps.insert(64, Binding::new(ActionKind::DoubleClick));
        assert!(
            s.dispatch(Job::Apply(Area::Keys, Box::new(draft), vec![]))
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
    session.policy = Some(Profile::default());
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
        rate: Some(rate),
        ..Default::default()
    };
    assert!(matches!(
        s.dispatch(Job::Apply(Area::Sensor, Box::new(p), vec![])),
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
            link: Some(l),
            ..Default::default()
        };
        let error = session
            .dispatch(Job::Apply(
                Area::All,
                Box::new(p.clone()),
                vec![local.clone()],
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
    struct Endpoint {
        original: Box<dyn Transport>,
        active: Rc<std::cell::Cell<u8>>,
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
                (2, 0x8c) | (0, 0x8e) | (21, 0x8b) => r[8] = data[8],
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
                        r[13] = 47;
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
        response: [0; 90],
        lose_ack,
    });
    l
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
fn header_activates_existing_slot_once_and_rejects_changed_occupants() {
    use profiles::Switch;
    let active = Rc::new(std::cell::Cell::new(1));
    let (mut session, writes) = recording_session(two_slot_mouse(active.clone(), true));
    let mut select = Switch {
        pid: DOCK,
        mouse: true,
        from: Some(Slot::named(1, "Default")),
        target: Slot::named(2, "Wrong"),
        rule: None,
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
    session.policy = Some(rule.clone());
    for id in [2, 1] {
        active.set(id);
        assert!(matches!(session.tick(),Some(Reply::SlotChanged(s)) if s.slot==id));
        assert!(session.policy.is_none());
    }
    let key = Slot::named(1, "Default");
    let resume = profiles::Switch {
        pid: DOCK,
        target: key.clone(),
        from: Some(key),
        mouse: true,
        resume_only: true,
        rule: Some(Box::new(rule)),
    };
    let result = session.switch_profile(resume.clone()).unwrap();
    assert!(
        matches!(result.active,profiles::Active::Mouse(s) if s.profile.smart && s.profile.game_hz==8000)
    );
    assert_eq!(
        session
            .policy
            .as_ref()
            .unwrap()
            .desired(None, false, true, "game.exe"),
        8000
    );
    active.set(2);
    assert!(session.switch_profile(resume).is_err());
    assert!(writes.borrow().is_empty());
}

//! The source is synthetic. No OS keyboard or USB device is opened.
use super::*;
use crate::{
    live_effects::LiveEffects,
    studio::{
        Kind, Layer, Program, Timeline, Trigger, layout,
        trigger::{Edge, Focus, Keys, Review, Stop},
    },
};
use std::cell::Cell;

const MODEL: u16 = 0x26c;
fn source(arrival: u64) -> Unit {
    Unit::new(MODEL, b"board", arrival)
}

fn approved() -> Result<(Session, Group, Focus)> {
    let mut link = LiveEffects::lit_mock()?;
    let slot = link.slot()?;
    let mut session = Session {
        link: Some(link),
        observed_slot: Some(slot),
        arrivals: [(MODEL, source(1)), (DOCK, Unit::new(DOCK, b"dock", 1))].into(),
        usb: vec![MODEL, DOCK],
        ..Default::default()
    };
    #[cfg(windows)]
    session.owners.insert(MODEL, Owner::App);
    session.reconcile_device_lighting();
    let mut group = Group {
        pid: DOCK,
        slot,
        token: 903,
        targets: BTreeMap::new(),
        replacing: BTreeMap::new(),
        panels: BTreeMap::new(),
        start: Instant::now(),
    };
    let focus = Focus::begin(true)?;
    let cell = layout::find(MODEL, 1)
        .unwrap()
        .visible()
        .find(|c| c.key == Some(4))
        .unwrap();
    for target in [Output::Mouse, Output::Dock] {
        let mut layer = Layer::new(Kind::Reactive, 4000);
        layer.target = Some(target);
        layer.motion.trigger = Some(Trigger::Input {
            keys: Keys::Linked {
                model: MODEL,
                selection: layout::Selection {
                    layout: 1,
                    cells: [cell.id].into(),
                },
            },
            edge: Edge::Press,
            stop: Stop::End,
        });
        let mut program = Program::Layers(Timeline {
            layers: vec![layer],
            ..Default::default()
        });
        Review::resolve(target, &program, |_| Some((source(1), 1)))?
            .approve(&mut program, &focus)?;
        group.targets.insert(target, program);
    }
    group.route()?;
    Ok((session, group, focus))
}

fn activate(session: &mut Session, group: &mut Group) -> Result<()> {
    session.check_screen_group(group, &session.arrivals)?;
    session
        .buttons
        .extend(group.simulated_buttons(source(1), 4)?);
    let link = session.link.as_mut().unwrap();
    session
        .live
        .preview(link, group.dedicated().unwrap(), None)?;
    assert!(session.live.animated());
    assert!(
        session
            .sample_buttons(true, &|_| panic!("stopped early"))
            .is_some()
    );
    assert_eq!(session.scene_tokens().len(), 2);
    session
        .live
        .tick(session.link.as_mut().unwrap(), None, &session.lighting)?;
    Ok(())
}

#[test]
fn linked_group_denies_unconfirmed_and_changed_sources_before_releasing_any_lighting() -> Result<()>
{
    scenes::with_device_lighting(Default::default(), || {
        let (mut s, group, focus) = approved()?;
        let arrivals = [(DOCK, s.arrivals[&DOCK])].into();
        assert!(
            s.live
                .check_preview(s.link.as_ref().unwrap(), &group.dedicated().unwrap())
                .is_err()
        );
        s.check_screen_group(&group, &arrivals)?;
        s.arrivals.insert(MODEL, source(2));
        assert!(
            s.before_lighting_change(&Job::Scene(group.clone(), arrivals.clone()))
                .is_err()
        );
        s.arrivals.insert(MODEL, source(1));
        assert!(!focus.update(false));
        assert!(
            s.before_lighting_change(&Job::Scene(group, arrivals))
                .is_err()
        );
        assert!(s.scene_tokens().is_empty() && s.buttons.is_empty());
        Ok(())
    })
}

#[test]
fn focus_pairing_and_source_loss_cancel_both_outputs_and_cannot_revive() -> Result<()> {
    for change in 0..4 {
        scenes::with_device_lighting(Default::default(), || -> Result<()> {
            let (mut s, mut group, focus) = approved()?;
            let replay = group.clone();
            activate(&mut s, &mut group)?;
            match change {
                0 => {
                    assert!(!focus.update(false));
                }
                1 => {
                    s.arrivals.insert(MODEL, source(2));
                }
                2 => s.usb.retain(|&pid| pid != MODEL),
                _ => {}
            }
            let notified = Cell::new(0);
            assert!(
                s.sample_buttons(change != 3, &|reply| {
                    assert!(matches!(reply, Reply::Error(_)));
                    notified.set(notified.get() + 1);
                })
                .is_none()
            );
            assert_eq!(notified.get(), 1);
            assert!(s.scene_tokens().is_empty() && s.buttons.is_empty());
            assert!(!focus.update(true));
            assert!(replay.check_buttons(|_| true).is_err());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn reaching_a_replacement_destination_cannot_send_a_frame_or_restore() -> Result<()> {
    scenes::with_device_lighting(Default::default(), || {
        let (mut s, mut group, focus) = approved()?;
        activate(&mut s, &mut group)?;
        s.arrivals.insert(DOCK, Unit::new(DOCK, b"dock", 2));
        s.reconcile_device_lighting();
        assert!(
            s.live
                .tick(s.link.as_mut().unwrap(), None, &s.lighting)
                .is_err()
        );
        assert!(!focus.update(false));
        assert!(s.sample_buttons(true, &|_| {}).is_none());
        assert!(s.scene_tokens().is_empty() && s.buttons.is_empty());
        Ok(())
    })
}

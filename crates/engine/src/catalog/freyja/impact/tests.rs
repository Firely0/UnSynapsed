//! Only simulated seats and synthetic output levels.
use super::*;
use crate::{
    catalog::freyja::{PID, PRO, SOMA, seat::Seat},
    chroma::haptics::MAX_PULSES,
    link::Link,
    meter::{Energy, Mode, Signal, Status},
    simulation::with_control_links,
};
use std::{cell::Cell, rc::Rc, time::Duration};

fn target(pid: u16) -> ImpactTarget {
    ImpactTarget {
        unit: Unit::new(pid, b"seat", 1),
        zone: Zone::UpperBack,
        level: 2,
        region: 40,
    }
}

fn live(hit: Option<Instant>) -> Status {
    Status::Live {
        signal: Signal::analyzed(Energy::simulated(100, 63, false, hit)),
        sounding: true,
    }
}

#[test]
fn canceled_queued_audio_and_impact_requests_cannot_replace_a_live_owner() {
    let mut first = Playback::default();
    let mut second = Playback::default();
    let meter = Session::simulated(live(None));
    let seat = target(PID);
    let pending = first.request(SOMA, None).unwrap();
    assert!(second.impact_request(&meter, seat).is_err());
    first.stop();
    let start = second.impact_request(&meter, seat).unwrap();
    for zone in [None, Some(Zone::RightLeg)] {
        assert!(first.request(SOMA, zone).is_err());
        assert!(second.request(PID, zone).is_err());
    }
    let mut player = Player::default();
    with_control_links(vec![], || {
        player.start(start).unwrap();
        assert!(first.request(PRO, None).is_err());
        assert!(player.start(pending).is_err());
        assert!(player.deadline().is_some() && second.active());
        second.stop();
        let stale = first.impact_request(&meter, seat).unwrap();
        first.stop();
        player
            .start(second.impact_request(&meter, seat).unwrap())
            .unwrap();
        assert!(player.start(stale).is_err());
        assert!(second.active() && player.deadline().is_some());
        second.stop();
        assert!(first.request(PRO, None).is_ok());
    });
}

struct Rig {
    meter: Rc<Session>,
    target: ImpactTarget,
    ui: Playback,
    player: Player,
    sent: Rc<Cell<usize>>,
    time: Rc<Cell<Instant>>,
}

impl Rig {
    fn start(target: ImpactTarget) -> Self {
        let meter = Rc::new(Session::simulated(live(Some(Instant::now()))));
        let mut ui = Playback::default();
        let request = ui.impact_request(&meter, target).unwrap();
        assert_eq!(ui.impact_active(), Some(target));
        let mut player = Player::default();
        with_control_links(vec![], || player.start(request).unwrap());
        assert!(!player.playing_game() && player.deadline().is_some());
        let mut rig = Self {
            meter,
            ui,
            player,
            target,
            sent: Default::default(),
            time: Rc::new(Cell::new(Instant::now())),
        };
        // The burst at enrollment is not permission to pulse.
        rig.no_io(target.unit, false).unwrap();
        rig.hit();
        rig
    }

    fn hit(&mut self) {
        let t = self.time.get() + SAMPLE;
        self.time.set(t);
        self.meter.advance(live(Some(t)));
    }

    fn no_io(&mut self, unit: Unit, pairing: bool) -> Result<()> {
        with_control_links(vec![], || {
            self.player.impact_step(
                &[unit.pid],
                &[(unit.pid, unit)].into(),
                pairing,
                |_| panic!("a stale or repeated event must not reach the device"),
                || self.time.get(),
            )
        })
    }

    fn seat(&self, level: u8, region: u8) -> Seat {
        Seat::new(
            self.target.unit,
            self.target.zone,
            level,
            region,
            self.sent.clone(),
        )
    }

    fn play(&mut self, seat: Seat, after: impl FnOnce(&mut Playback, Unit) -> Unit) -> Result<()> {
        let unit = self.target.unit;
        let link = Link {
            pid: unit.pid,
            io: Box::new(seat),
        };
        let checked = Cell::new(false);
        let verify = Cell::new(Some((after, &mut self.ui)));
        with_control_links(vec![link], || {
            self.player.impact_step(
                &[unit.pid],
                &[(unit.pid, unit)].into(),
                false,
                |pid| {
                    assert_eq!(pid, unit.pid);
                    assert_eq!(units::selected(), Some(unit));
                    if checked.replace(true) {
                        let (after, ui) = verify.take().unwrap();
                        return Ok(after(ui, unit));
                    }
                    Ok(unit)
                },
                || self.time.get(),
            )
        })
    }
}

#[test]
fn every_zone_on_the_three_supported_usb_routes_uses_a_single_fixed_frame() {
    for pid in [PID, SOMA, PRO] {
        for zone in Zone::ALL {
            let mut rig = Rig::start(ImpactTarget {
                zone,
                ..target(pid)
            });
            rig.play(rig.seat(2, 40), |_, u| u).unwrap();
            assert_eq!(rig.sent.get(), 1);
            assert!(rig.ui.active() && !rig.ui.game_active());
            rig.time.set(rig.time.get() + SAMPLE);
            rig.no_io(rig.target.unit, false).unwrap();
            assert_eq!(rig.sent.get(), 1);
            rig.ui.stop();
            rig.hit();
            rig.no_io(rig.target.unit, false).unwrap();
            assert_eq!(rig.sent.get(), 1);
            assert!(!rig.ui.active() && rig.player.deadline().is_none());
        }
    }
}

#[test]
fn the_arrival_scope_and_capped_values_cannot_be_guessed_or_reused() {
    let mut pids = PRODUCTS
        .keys()
        .filter(|pid| target(**pid).eligible())
        .copied()
        .collect::<Vec<_>>();
    pids.sort_unstable();
    assert_eq!(pids, [PID, PRO, SOMA]);
    let t = target(PID);
    let session = Session::simulated(live(None));
    for wrong in [
        ImpactTarget {
            unit: t.unit.persistent(),
            ..t
        },
        ImpactTarget {
            unit: Unit::paired(PID, b"seat"),
            ..t
        },
        ImpactTarget { level: 4, ..t },
        ImpactTarget { level: 0, ..t },
        ImpactTarget { region: 51, ..t },
        ImpactTarget { region: 0, ..t },
        target(0x0f46),
    ] {
        assert!(!wrong.eligible());
        let mut ui = Playback::default();
        assert!(ui.impact_request(&session, wrong).is_err());
        assert!(!ui.active());
    }
    for (level, region) in [(1, 40), (4, 40), (0, 40), (2, 0), (2, 39), (2, 51)] {
        let mut rig = Rig::start(t);
        assert!(rig.play(rig.seat(level, region), |_, u| u).is_err());
        assert_eq!(rig.sent.get(), 0);
        assert!(!rig.ui.active());
    }
}

#[test]
fn disconnection_pairing_replacement_and_suspend_do_not_trigger_a_write() {
    for case in 0..7 {
        let mut rig = Rig::start(target(PRO));
        let unit = rig.target.unit;
        let swapped = Unit::new(PRO, b"seat", 2);
        let result = match case {
            0 => rig.no_io(swapped, false),
            1 => rig.no_io(unit, true),
            2 => Scope::Device(swapped).run(|| rig.no_io(unit, false)),
            3 => rig.play(rig.seat(2, 40), |_, _| swapped),
            4 => {
                rig.player.impact.as_mut().unwrap().desktop =
                    Desktop::Simulated(Arc::new(false.into()));
                rig.no_io(unit, false)
            }
            5 => {
                rig.meter.advance(Status::Ended(crate::meter::MISSING));
                rig.no_io(unit, false)
            }
            _ => {
                rig.time.set(rig.time.get() + Duration::from_millis(161));
                rig.no_io(unit, false)
            }
        };
        assert!(result.is_err(), "case {case}");
        assert_eq!(rig.sent.get(), 0);
        assert!(!rig.ui.active());
    }
}

#[test]
fn stop_source_loss_clipping_or_delayed_replies_between_reads_revoke_the_grant() {
    for case in 0..9 {
        let mut rig = Rig::start(target(SOMA));
        let meter = Rc::clone(&rig.meter);
        let clock = Rc::clone(&rig.time);
        let mut seat = rig.seat(2, 40);
        let Desktop::Simulated(active) = &rig.player.impact.as_ref().unwrap().desktop;
        let active = active.clone();
        seat.inspect = Some(Box::new(move |reply| {
            let zone = reply[7] == 0x89;
            match case {
                0 if !zone => {
                    meter.update(false);
                }
                1 if zone => {
                    meter.update(false);
                }
                2 if !zone => meter.advance(Status::Ended(crate::meter::MISSING)),
                3 if zone => meter.advance(Status::Live {
                    signal: Signal::analyzed(Energy::simulated(100, 99, true, None)),
                    sounding: true,
                }),
                4 if zone => clock.set(clock.get() + Duration::from_millis(170)),
                5 if zone => reply[9] ^= 1,
                6 if !zone => reply[5] = 1,
                8 if zone => active.store(false, std::sync::atomic::Ordering::Release),
                _ => {}
            }
        }));
        assert!(
            rig.play(seat, |ui, u| {
                if case == 7 {
                    ui.stop();
                }
                u
            })
            .is_err(),
            "case {case}"
        );
        assert_eq!(rig.sent.get(), 0);
        assert!(!rig.ui.active() && rig.player.deadline().is_none());
    }
}

#[test]
fn pulses_require_a_live_calibrated_non_clipping_approved_source() {
    for status in [
        Status::Opening,
        Status::Ended(crate::meter::STOPPED),
        Status::Live {
            signal: Signal::synthetic(Mode::Peak, 0.5, [0; 32]),
            sounding: true,
        },
        Status::Live {
            signal: Signal::analyzed(Energy::simulated(99, 0, false, None)),
            sounding: true,
        },
        Status::Live {
            signal: Signal::analyzed(Energy::simulated(100, 0, false, None)),
            sounding: false,
        },
        Status::Live {
            signal: Signal::analyzed(Energy::simulated(100, 98, true, None)),
            sounding: true,
        },
    ] {
        let session = Session::simulated(status);
        assert!(!session.accepts_impacts());
        let mut ui = Playback::default();
        assert!(ui.impact_request(&session, target(PID)).is_err());
        assert!(!ui.active());
    }
    let mut ui = Playback::default();
    let session = Session::simulated(live(None));
    let request = ui.impact_request(&session, target(PID)).unwrap();
    drop(session);
    let fresh = Session::simulated(live(None));
    let mut player = Player::default();
    assert!(with_control_links(vec![], || player.start(request)).is_err());
    assert!(!ui.active());
    let mut request = ui.impact_request(&fresh, target(PID)).unwrap();
    request.created -= Duration::from_secs(3);
    assert!(with_control_links(vec![], || player.start(request)).is_err());
    assert!(!ui.active());
}

#[test]
fn skipped_events_never_queue_and_manual_changes_disarm_the_correct_seat() {
    for budget in [false, true] {
        let mut rig = Rig::start(target(PID));
        if budget {
            rig.player.recent = [rig.time.get(); MAX_PULSES].into();
        } else {
            rig.player.last = Some(rig.time.get());
        }
        rig.no_io(rig.target.unit, false).unwrap();
        rig.player.recent.clear();
        rig.player.last = None;
        rig.time.set(rig.time.get() + SAMPLE);
        rig.no_io(rig.target.unit, false).unwrap();
        rig.player.release_grant(PRO);
        assert!(rig.ui.active());
        rig.player.release_grant(PID);
        assert!(!rig.ui.active());
        rig.hit();
        rig.no_io(rig.target.unit, false).unwrap();
        assert_eq!(rig.sent.get(), 0);
    }
}

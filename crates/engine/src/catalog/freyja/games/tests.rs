use super::*;
use crate::{
    catalog::freyja::{PID, PRO, SOMA, Zone, seat::Seat},
    chroma::{
        haptics::Cue,
        testing::{registration, send, with_server},
    },
    link::Link,
    simulation::{with_control_links, with_library_root},
};
use serde_json::json;
use std::{cell::Cell, collections::VecDeque, rc::Rc};

struct Rig<'a> {
    feed: &'a Feed,
    shelf: &'a Library,
    port: u16,
    unit: Unit,
    ui: Playback,
    player: Player,
    sent: Rc<Cell<usize>>,
}

impl Rig<'_> {
    fn cue(&mut self) {
        self.player.game.as_mut().unwrap().next = Instant::now();
        let response = send(
            self.port,
            "POST",
            "/chromasdk/event",
            &json!({"name":"Turn_Haptic"}),
        );
        assert_eq!(response["result"], 0);
    }

    fn status(&self) -> Activity {
        self.feed.haptic_status(self.unit).unwrap().activity
    }

    fn report(
        &mut self,
        level: u8,
        region: u8,
        after: impl FnOnce(&mut Playback, Unit) -> Unit,
    ) -> Result<()> {
        let unit = self.unit;
        let seat = Seat::new(unit, Zone::RightLeg, level, region, self.sent.clone());
        let links = vec![Link {
            pid: unit.pid,
            io: Box::new(seat),
        }];
        let calls = Cell::new(0);
        let check = Cell::new(Some((after, &mut self.ui)));
        with_control_links(links, || {
            self.player
                .step(&[unit.pid], &[(unit.pid, unit)].into(), false, |pid| {
                    assert_eq!(pid, unit.pid);
                    assert_eq!(units::selected(), Some(unit));
                    calls.set(calls.get() + 1);
                    if calls.get() == 1 {
                        return Ok(unit);
                    }
                    let (callback, ui) = check.take().unwrap();
                    Ok(callback(ui, unit))
                })
        })
    }

    fn no_io(&mut self, current: Unit, pairing: bool) -> Result<()> {
        with_control_links(vec![], || {
            self.player.step(
                &[current.pid],
                &[(current.pid, current)].into(),
                pairing,
                |_| panic!("Unexpected enumeration"),
            )
        })
    }
}

fn with_seat(pid: u16, test: impl FnOnce(&mut Rig<'_>)) {
    let folder = tempfile::tempdir().unwrap();
    let unit = Unit::new(pid, b"enrolled", 1);
    let shelf = with_library_root(folder.path(), || {
        let mut shelf = Library::open(unit).unwrap();
        shelf
            .save(vec![Cue {
                title: "Racer".into(),
                event: "Turn_Haptic".into(),
                max_level: 2,
                max_region: 67,
                zones: vec![Zone::RightLeg],
                ..Default::default()
            }])
            .unwrap();
        shelf
    });
    with_server(|feed, discovery| {
        let mut game = registration("Racer", "game");
        game["unsynapsed_haptics"] = 1.into();
        let info = send(discovery, "POST", "/razer/chromasdk", &game);
        assert_eq!(info["unsynapsed_haptics"], 1);
        let port = info["sessionid"].as_u64().unwrap() as u16;
        let apps = feed.applications();
        assert!(apps[0].haptic_source);
        let mut ui = Playback::default();
        let request = ui
            .game_request(feed, &shelf, [apps[0].session].into(), false)
            .unwrap();
        let mut player = Player::default();
        with_control_links(vec![], || player.start(request).unwrap());
        assert!(player.playing_game() && ui.game_active());
        send(
            port,
            "PUT",
            "/chromasdk/heartbeat",
            &json!({"foreground":true}),
        );
        let mut rig = Rig {
            feed,
            shelf: &shelf,
            port,
            unit,
            ui,
            player,
            sent: Default::default(),
        };
        test(&mut rig);
        assert_eq!(
            send(port, "DELETE", "/chromasdk", &json!(null))["result"],
            0
        );
    });
}

#[test]
fn approved_game_and_impact_grants_exclude_each_other_across_editors() {
    use crate::catalog::freyja::ImpactTarget;
    use crate::meter::{Energy, Session, Signal, Status};
    with_seat(PID, |rig| {
        let target = ImpactTarget {
            unit: Unit::new(SOMA, b"other", 1),
            zone: Zone::UpperBack,
            level: 1,
            region: 30,
        };
        let meter = Session::simulated(Status::Live {
            signal: Signal::analyzed(Energy::simulated(100, 35, false, None)),
            sounding: true,
        });
        let app = rig.feed.applications()[0].session;
        let mut other = Playback::default();
        assert!(other.impact_request(&meter, target).is_err());
        assert!(rig.ui.game_active());
        rig.ui.stop();
        let pending = other.impact_request(&meter, target).unwrap();
        rig.no_io(rig.unit, false).unwrap();
        assert!(
            rig.ui
                .game_request(rig.feed, rig.shelf, [app].into(), false)
                .is_err()
        );
        let mut impacts = Player::default();
        with_control_links(vec![], || impacts.start(pending)).unwrap();
        assert!(
            rig.ui
                .game_request(rig.feed, rig.shelf, [app].into(), false)
                .is_err()
        );
        assert!(other.active() && !rig.ui.active());
        other.stop();
        let request = rig
            .ui
            .game_request(rig.feed, rig.shelf, [app].into(), false)
            .unwrap();
        assert!(rig.ui.game_active());
        drop(request);
        assert!(!rig.ui.active());
        assert_eq!(rig.sent.get(), 0);
    });
}

#[test]
fn native_events_only_run_verified_fixed_frames_on_the_selected_arrival() {
    for pid in [PID, SOMA, PRO] {
        with_seat(pid, |rig| {
            rig.no_io(rig.unit, false).unwrap();
            rig.cue();
            rig.report(2, 67, |_, unit| unit).unwrap();
            assert_eq!(rig.status(), Activity::Sent);
            assert_eq!(rig.sent.get(), 1);
            rig.cue();
            rig.no_io(rig.unit, false).unwrap();
            assert_eq!(rig.status(), Activity::TooFast);
            rig.player.last = None;
            rig.player.recent = VecDeque::from([Instant::now(); MAX_PULSES]);
            rig.cue();
            rig.no_io(rig.unit, false).unwrap();
            assert_eq!(rig.status(), Activity::TooFast);
            assert_eq!(rig.sent.get(), 1);
        });
    }
}

#[test]
fn changed_intensity_muted_regions_and_manual_cancellation_cannot_fire() {
    with_seat(PID, |rig| {
        for (level, region, expected) in [
            (1, 0, Activity::Muted),
            (3, 67, Activity::AboveLimit),
            (2, 68, Activity::AboveLimit),
        ] {
            rig.cue();
            rig.report(level, region, |_, unit| unit).unwrap();
            assert_eq!(rig.status(), expected);
            rig.cue();
            rig.no_io(rig.unit, false).unwrap();
            assert_eq!(rig.status(), Activity::TooFast);
            rig.player.last = None;
        }
        rig.cue();
        rig.report(2, 66, |ui, unit| {
            ui.stop();
            unit
        })
        .unwrap();
        assert_eq!(rig.sent.get(), 0);
        assert!(!rig.ui.active());
    });
    with_seat(SOMA, |rig| {
        rig.cue();
        assert!(rig.report(0, 67, |_, unit| unit).is_err());
        assert_eq!(rig.sent.get(), 0);
        assert!(!rig.ui.active());
    });
}

#[test]
fn desktop_loss_ends_game_haptics_even_during_the_intensity_checks() {
    use std::sync::atomic::Ordering;
    for pid in [PID, SOMA, PRO] {
        for during_read in [false, true] {
            with_seat(pid, |rig| {
                let Desktop::Simulated(active) = &rig.player.game.as_ref().unwrap().desktop;
                let active = active.clone();
                let result = if during_read {
                    rig.cue();
                    rig.report(2, 67, |_, unit| {
                        active.store(false, Ordering::Release);
                        unit
                    })
                } else {
                    active.store(false, Ordering::Release);
                    rig.no_io(rig.unit, false)
                };
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "Could not verify an unlocked desktop session."
                );
                active.store(true, Ordering::Release);
                rig.no_io(rig.unit, false).unwrap();
                assert!(!rig.ui.game_active() && !rig.player.playing_game());
                assert!(rig.feed.haptic_status(rig.unit).is_none());
                assert_eq!(rig.sent.get(), 0);
            });
        }
    }
}

#[test]
fn a_manual_change_on_the_same_seat_releases_the_game_before_another_read() {
    with_seat(PID, |rig| {
        rig.cue();
        rig.player.release_grant(SOMA);
        assert!(rig.ui.game_active());
        rig.player.release_grant(PID);
        assert!(!rig.ui.game_active());
        rig.no_io(rig.unit, false).unwrap();
        assert_eq!(rig.sent.get(), 0);
    });
}

#[test]
fn unplug_pairing_a_second_unit_or_a_mid_read_replacement_disarm_the_grant() {
    for scenario in 0..4 {
        with_seat(PRO, |rig| {
            rig.cue();
            let replacement = Unit::new(PRO, b"enrolled", 2);
            let result = match scenario {
                0 => rig.no_io(replacement, false),
                1 => rig.no_io(rig.unit, true),
                2 => Scope::Device(Unit::new(PRO, b"other", 1)).run(|| rig.no_io(rig.unit, false)),
                _ => rig.report(2, 67, |_, _| replacement),
            };
            assert!(result.is_err());
            assert!(!rig.ui.active() && !rig.player.playing_game());
            assert_eq!(rig.sent.get(), 0);
        });
    }
}

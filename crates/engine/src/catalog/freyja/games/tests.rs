use super::*;
use crate::{
    catalog::freyja::{PID, PRO, SOMA, Zone, transaction},
    chroma::{
        haptics::Cue,
        testing::{registration, send, with_server},
    },
    link::{Link, Transport},
    simulation::{with_control_links, with_library_root},
};
use serde_json::json;
use std::{cell::Cell, collections::VecDeque, rc::Rc};

struct Seat {
    unit: Unit,
    level: u8,
    region: u8,
    waiting: Option<[u8; 90]>,
    sent: Rc<Cell<usize>>,
}

impl Transport for Seat {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        assert_eq!(units::selected(), Some(self.unit));
        assert_eq!(packet[1], transaction(self.unit.pid)?);
        assert_eq!(packet[6], 22);
        assert!(self.waiting.is_none());
        match packet[7] {
            0x88 if self.unit.pid == PID => assert_eq!(packet[5], 3),
            0xa5 if self.unit.pid != PID => assert_eq!(packet[5], 0),
            0x89 => {
                assert_eq!(packet[5], 3);
                assert_eq!(packet[9..11], Zone::RightLeg.region_id().to_be_bytes());
            }
            0x0e => {
                assert_eq!(packet[5], 51);
                assert_eq!(packet[8..59], Zone::RightLeg.frame(self.unit.pid)?);
                self.sent.set(self.sent.get() + 1);
                return Ok(());
            }
            _ => panic!("Unexpected gain, zone or other write"),
        }
        self.waiting = Some(*packet);
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut reply = self.waiting.take().unwrap();
        reply[0] = 2;
        reply[5] = 5;
        match reply[7] {
            0x88 => reply[12] = [0, 17, 33, 50, 67, 83, 100][usize::from(self.level)],
            0xa5 => {
                reply[5] = 2;
                reply[8] = u8::from(self.level != 0);
                reply[9] = self.level.max(1);
            }
            0x89 => reply[12] = self.region,
            _ => unreachable!(),
        }
        reply[88] = reply[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(reply)
    }
}

struct Rig<'a> {
    feed: &'a Feed,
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
        let seat = Seat {
            unit,
            level,
            region,
            waiting: None,
            sent: self.sent.clone(),
        };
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
fn a_manual_change_on_the_same_seat_releases_the_game_before_another_read() {
    with_seat(PID, |rig| {
        rig.cue();
        rig.player.release_game(SOMA);
        assert!(rig.ui.game_active());
        rig.player.release_game(PID);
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

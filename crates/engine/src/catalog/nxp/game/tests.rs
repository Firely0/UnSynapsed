//! A complete simulated NXP child. All access goes through the same HCI
//! decoder and command builder as ordinary headset settings.
use super::*;
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

const FIRST: Effect = Effect::Frame([1, 2, 3], [4, 5, 6]);
const BASE: Effect = Effect::Breathing(Palette::Pair([12, 34, 56], [25, 99, 200]));
const SERIAL: &[u8; 8] = b"AB123456";

fn paint() -> Paint {
    crate::chroma::fixture(
        Kind::Headset,
        serde_json::json!({
            "effect": "CHROMA_CUSTOM", "param": [0x030201, 0x060504, 0, 0, 0]
        }),
    )
}
fn other() -> Paint {
    crate::chroma::fixture(
        Kind::Headset,
        serde_json::json!({
            "effect": "CHROMA_STATIC", "param": {"color": 0x050505}
        }),
    )
}

struct Wire {
    replies: VecDeque<u8>,
    calls: usize,
    writes: Vec<[u8; 28]>,
    serial: [u8; 8],
    online: u8,
    color: [u8; 9],
    level: u8,
    lose_ack: bool,
    ignore_once: bool,
    foreign: bool,
    handoff: Option<Arc<AtomicBool>>,
}
impl Default for Wire {
    fn default() -> Self {
        Self {
            replies: VecDeque::new(),
            calls: 0,
            writes: Vec::new(),
            serial: *SERIAL,
            online: 2,
            color: BASE.payload(),
            level: 183,
            lose_ack: false,
            ignore_once: false,
            foreign: false,
            handoff: None,
        }
    }
}
impl Wire {
    fn play(&mut self, g: &mut GameLights, pid: u16, p: &Paint, begin: bool) -> Result<()> {
        let unit = Unit::new(pid, b"headset", 1);
        g.update(unit, p, begin, |previous, next| {
            Claim::show(self, unit, p.owner, previous, next)
        })
    }
    fn stop(&mut self, g: &mut GameLights) -> Result<()> {
        g.finish(&BTreeSet::new(), |c| c.restore(&mut Board(self)))
    }
}
impl Read for Wire {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        if self.replies.is_empty() && self.lose_ack {
            self.lose_ack = false;
            return Err(io::Error::other("Missing reply"));
        }
        let n = dst.len().min(self.replies.len()).min(3);
        assert!(n > 0, "Unexpected serial read");
        for item in &mut dst[..n] {
            *item = self.replies.pop_front().unwrap();
        }
        Ok(n)
    }
}
impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        assert!(self.replies.is_empty());
        if data == [1, 154, 252, 0] {
            self.replies.extend([4, 14, 5, 1, 154, 252, 0, self.online]);
            return Ok(data.len());
        }
        let packet: [u8; 28] = data.try_into().unwrap();
        // Every query and write targets the attached headset (2). No
        // operation addresses receiver storage (4) or an onboard slot.
        assert_eq!(packet[..5], [1, 243, 255, 24, 2]);
        assert_eq!(packet[7..].iter().copied().fold(0u8, u8::wrapping_add), 0);
        let body = match packet[5..8] {
            [32, 33, 0] => self.serial.to_vec(),
            [32, 64, 143] => vec![143, 1, 0, 0, self.level],
            [32, 64, 141] => {
                if let Some(flag) = &self.handoff {
                    flag.store(true, Ordering::Release);
                }
                let mut b = vec![141, 1, 0, 0];
                b.extend(self.color);
                b
            }
            [33, 64, 140] => {
                assert_eq!(packet[8..10], [0, 0]);
                assert_eq!(packet[19..27], [0; 8]);
                self.writes.push(packet);
                if self.foreign {
                    self.color = Effect::Static([45, 46, 47]).payload();
                } else if !std::mem::take(&mut self.ignore_once) {
                    self.color.copy_from_slice(&packet[10..19]);
                }
                if self.lose_ack {
                    return Ok(data.len());
                }
                vec![140, 1]
            }
            _ => panic!("Unexpected command, including any brightness change"),
        };
        self.replies.extend([
            4,
            14,
            (body.len() + 7) as u8,
            1,
            243,
            255,
            0,
            2,
            packet[5],
            packet[6],
        ]);
        self.replies.extend(body);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn temporary_darkness_sends_one_verified_black_pair_and_the_exact_prior_effect() -> Result<()> {
    for pid in [0x052c, 0x052d] {
        let unit = Unit::new(pid, b"headset", 1);
        for effect in [
            BASE,
            Effect::Static([2, 3, 4]),
            Effect::Spectrum,
            Effect::Meter(1),
        ] {
            let mut wire = Wire {
                color: effect.payload(),
                ..Default::default()
            };
            let mut dimmer = Dimmer::inspect(&mut wire, unit)?;
            assert!(wire.writes.is_empty());
            wire.lose_ack = true;
            dimmer.change(&mut wire, true)?;
            assert_eq!(wire.color, Effect::Frame([0; 3], [0; 3]).payload());
            dimmer.change(&mut wire, false)?;
            assert_eq!(wire.writes.len(), 2);
            assert_eq!(
                wire.writes[0][7..19],
                [140, 0, 0, 8, 2, 0, 0, 0, 0, 0, 0, 0]
            );
            assert_eq!(wire.color, effect.payload());
        }
        for effect in [Effect::Off, Effect::Meter(3), FIRST] {
            let mut wire = Wire {
                color: effect.payload(),
                ..Default::default()
            };
            assert!(Dimmer::inspect(&mut wire, unit).is_err());
            assert!(wire.writes.is_empty());
        }
    }
    Ok(())
}

#[test]
fn temporary_headset_darkness_never_writes_after_identity_level_or_effect_changes() -> Result<()> {
    for pid in [0x052c, 0x052d] {
        let unit = Unit::new(pid, b"headset", 1);
        for dark in [false, true] {
            for change in 0..4 {
                let mut wire = Wire::default();
                let mut dimmer = Dimmer::inspect(&mut wire, unit)?;
                if dark {
                    dimmer.change(&mut wire, true)?;
                }
                let writes = wire.writes.len();
                match change {
                    0 => wire.serial[0] ^= 1,
                    1 => wire.level ^= 1,
                    2 => wire.color = FIRST.payload(),
                    _ => wire.online = 0,
                }
                assert!(dimmer.change(&mut wire, !dark).is_err());
                assert_eq!(wire.writes.len(), writes);
            }
        }
    }
    Ok(())
}

#[test]
fn worker_mapping_rejects_a_stale_receiver_before_any_serial_io() -> Result<()> {
    use crate::catalog::scenes;
    let pid = 0x52c;
    let first = Unit::new(pid, b"headset", 1);
    let next = Unit::new(pid, b"headset", 2);
    for stop in [true, false] {
        scenes::with_device_lighting(Default::default(), || -> Result<()> {
            scenes::device_lighting_routes([(pid, first)].into());
            let mut wire = Wire::default();
            let mut game = GameLights::default();
            wire.play(&mut game, pid, &paint(), true)?;
            let calls = wire.calls;
            scenes::device_lighting_routes([(pid, next)].into());
            if stop {
                assert!(wire.stop(&mut game).is_err());
            } else {
                assert!(wire.play(&mut game, pid, &other(), false).is_err());
            }
            assert_eq!(wire.calls, calls);
            assert!(game.0.is_none());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn identical_headset_replug_cannot_inherit_game_frames_or_restoration() -> Result<()> {
    let mut wire = Wire::default();
    let mut game = GameLights::default();
    let pid = 0x052c;
    let first = Unit::new(pid, b"headset", 1);
    let replacement = Unit::new(pid, b"headset", 2);
    wire.play(&mut game, pid, &paint(), true)?;
    for begin in [false, true] {
        assert!(
            game.update(replacement, &other(), begin, |_, _| {
                panic!("must not open a replacement")
            })
            .is_err()
        );
    }
    Scope::Device(replacement).run(|| {
        game.finish(&BTreeSet::new(), |claim| {
            assert_eq!(units::selected(), Some(first));
            if units::accepts(pid, || Some(replacement)) {
                claim.restore(&mut Board(&mut wire))?;
            }
            Ok(())
        })
    })?;
    assert_eq!(wire.writes.len(), 1);
    assert!(game.0.is_none());
    Ok(())
}

#[test]
fn exact_pair_repeated_frames_owner_handoff_and_stop() -> Result<()> {
    for pid in [0x52c, 0x52d] {
        let mut w = Wire::default();
        let mut game = GameLights::default();
        w.play(&mut game, pid, &paint(), false)?;
        assert_eq!(w.calls, 0);
        w.play(&mut game, pid, &paint(), true)?;
        assert_eq!(w.color, FIRST.payload());
        assert_eq!(
            w.writes[0][..19],
            [
                1, 243, 255, 24, 2, 33, 64, 140, 0, 0, 8, 2, 1, 2, 3, 4, 5, 6, 0
            ]
        );
        let sent = w.calls;
        w.play(&mut game, pid, &paint(), false)?;
        assert_eq!(w.calls, sent);
        game.0.as_mut().unwrap().checked -= Duration::from_secs(2);
        w.play(&mut game, pid, &paint(), false)?;
        assert!(w.calls > sent);
        assert_eq!(w.writes.len(), 1);
        game.retain(&[pid, 0x533]);
        let mut second = other();
        second.owner = 2;
        w.play(&mut game, pid, &second, true)?;
        assert_eq!(w.color, Effect::Frame([5; 3], [5; 3]).payload());
        game.finish(&[OUTPUT].into(), |_| panic!("Still playing"))?;
        w.stop(&mut game)?;
        w.stop(&mut game)?;
        assert_eq!(w.writes.len(), 3);
        assert_eq!(w.color, BASE.payload());
        assert_eq!(w.level, 183);
        assert!(game.0.is_none());
    }
    Ok(())
}

#[test]
fn unsupported_unrestorable_or_busy_headsets_never_receive_a_frame() {
    for scenario in 0..9 {
        let mut w = Wire::default();
        let mut pid = 0x52c;
        let mut p = paint();
        match scenario {
            0 => w.color = FIRST.payload(),
            1 => w.color = Effect::Meter(9).payload(),
            2 => w.level = 0,
            3 => w.online = 0,
            4 => w.serial.fill(b'0'),
            5 => w.color[8] = 1, // unused byte could not be restored
            6 => w.color[1] = 3,
            7 => pid = 0x533,
            _ => {
                p = crate::chroma::fixture(
                    Kind::Keyboard,
                    serde_json::json!({"effect":"CHROMA_NONE"}),
                )
            }
        }
        let mut game = GameLights::default();
        assert!(w.play(&mut game, pid, &p, true).is_err());
        assert!(w.writes.is_empty());
        if scenario >= 7 {
            assert_eq!(w.calls, 0);
        }
        assert!(game.0.is_none());
    }
}

#[test]
fn takeover_and_disconnect_never_overwrite_an_external_setting() -> Result<()> {
    for stop in [false, true] {
        for scenario in 0..5 {
            let mut w = Wire::default();
            let mut game = GameLights::default();
            w.play(&mut game, 0x52c, &paint(), true)?;
            match scenario {
                0 => w.serial = *b"XY987654",
                1 => w.color = Effect::Static([2, 4, 6]).payload(),
                2 => w.color = Effect::Frame([3; 3], [4; 3]).payload(),
                3 => w.level += 1,
                _ => w.online = 0,
            }
            let result = if stop {
                w.stop(&mut game)
            } else {
                w.play(&mut game, 0x52c, &other(), false)
            };
            assert!(result.is_err());
            assert!(game.0.is_none());
            let before = w.calls;
            w.play(&mut game, 0x52c, &other(), false)?;
            w.stop(&mut game)?;
            assert_eq!(w.calls, before);
            assert_eq!(w.writes.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn loss_of_lighting_ownership_or_route_ambiguity_relinquishes_without_io() -> Result<()> {
    for ids in [
        Some(vec![]),
        Some(vec![0x52d]),
        Some(vec![0x52c, 0x52d]),
        Some(vec![0x52c, 0x52c]),
        None,
    ] {
        let mut w = Wire::default();
        let mut game = GameLights::default();
        w.play(&mut game, 0x52c, &paint(), true)?;
        let count = w.calls;
        if let Some(ids) = ids {
            game.retain(&ids);
        } else {
            game.relinquish();
        }
        w.stop(&mut game)?;
        assert!(game.0.is_none());
        assert_eq!(w.calls, count);
    }
    Ok(())
}

#[test]
fn lost_ack_requires_confirmation_and_rollback_requires_the_exact_previous_frame() -> Result<()> {
    let mut game = GameLights::default();
    let mut w = Wire {
        lose_ack: true,
        ..Wire::default()
    };
    w.play(&mut game, 0x52d, &paint(), true)?;
    w.lose_ack = true;
    w.stop(&mut game)?;
    assert_eq!(w.writes.len(), 2);
    assert_eq!(w.color, BASE.payload());
    for foreign in [false, true] {
        let mut w = Wire::default();
        w.play(&mut game, 0x52d, &paint(), true)?;
        w.ignore_once = true;
        w.foreign = foreign;
        assert!(w.play(&mut game, 0x52d, &other(), false).is_err());
        assert_eq!(w.writes.len(), if foreign { 2 } else { 3 });
        if foreign {
            assert_eq!(w.color, Effect::Static([45, 46, 47]).payload());
        } else {
            assert_eq!(w.color, BASE.payload());
        }
        assert!(game.0.is_none());
    }
    Ok(())
}

#[test]
fn overlay_only_substitutes_the_owned_color_without_changing_slots_or_status() -> Result<()> {
    let mut w = Wire::default();
    let mut game = GameLights::default();
    let pid = 0x52c;
    w.play(&mut game, pid, &paint(), true)?;
    for scenario in 0..5 {
        let mut headset = Headset {
            serial: SERIAL.to_vec(),
            values: vec![
                (Query::Color, State::Color(FIRST)),
                (Query::Level, State::Level(w.level)),
            ],
        };
        let slot = (scenario == 1).then_some(2);
        let mut rows = vec![
            (Control::NxpLight, Ok(Value::NxpLight(FIRST))),
            (Control::Sound(Light), Ok(Value::Brightness(w.level))),
            (
                Control::Battery(0),
                Ok(Value::Battery(54, crate::catalog::Charge::Known(true))),
            ),
        ];
        match scenario {
            2 => headset.serial = b"other".to_vec(),
            3 => headset.values[0].1 = State::Color(Effect::Off),
            4 => rows[0].1 = Err("Lighting read failed".into()),
            _ => (),
        }
        let mut session = Editor(
            None,
            Some(SpecialSession::Nxp(Session {
                pid,
                headset: Some(headset),
                mic: None,
            })),
            slot,
            None,
        );
        let old = rows.clone();
        game.overlay(pid, &mut session, &mut rows);
        assert_eq!(session.2, slot);
        if scenario == 0 {
            assert_eq!(rows[0].1, Ok(Value::NxpLight(BASE)));
            assert_eq!(rows[1..], old[1..]);
            let Some(SpecialSession::Nxp(actual)) = session.1 else {
                unreachable!()
            };
            assert_eq!(actual.headset.unwrap().values[0].1, State::Color(BASE));
        } else {
            assert_eq!(rows, old);
        }
    }
    Ok(())
}

#[test]
fn lighting_handoff_blocks_a_game_frame_and_its_restoration() -> Result<()> {
    for stopping in [false, true] {
        let mut wire = Wire::default();
        let mut game = GameLights::default();
        if stopping {
            wire.play(&mut game, 0x52c, &paint(), true)?;
        }
        let blocked = Arc::<AtomicBool>::default();
        wire.handoff = Some(blocked.clone());
        let result = crate::catalog::scenes::with_management(&blocked, || {
            if stopping {
                wire.stop(&mut game)
            } else {
                wire.play(&mut game, 0x52c, &paint(), true)
            }
        });
        assert!(blocked.load(Ordering::Acquire));
        assert_eq!(wire.writes.len(), usize::from(stopping));
        assert!(result.is_err() && game.0.is_none());
    }
    Ok(())
}

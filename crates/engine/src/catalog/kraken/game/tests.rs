use super::*;
use crate::{catalog::units::Scope, chroma::fixture};
use serde_json::json;
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, mpsc},
};

const MODELS: [u16; 4] = [0x0504, 0x0510, 0x0527, 0x0560];
const SAVED: State = State {
    mode: 0x0b,
    colour: [21, 22, 23, 74],
};

type Hook = Box<dyn FnOnce(&mut State) + Send>;
struct Registers {
    state: State,
    writes: Vec<Vec<u8>>,
    reports: usize,
    after: Option<(usize, Hook)>,
    lose: Option<usize>,
    ignore: bool,
}
#[derive(Clone)]
struct Rig(Unit, Arc<Mutex<Registers>>);

struct Sim {
    rig: Rig,
    pending: Option<[u8; 33]>,
}

thread_local! {
    static USB: RefCell<Option<Rig>> = const { RefCell::new(None) };
}

// Only this simulated transport is reachable in unit-test builds.
pub(super) fn opener() -> impl FnOnce(Unit) -> Result<Box<dyn Reports>> + Send + 'static {
    let current = USB.with_borrow(Clone::clone);
    move |unit| {
        let rig = current.context("No simulated headset")?;
        ensure!(unit == rig.0 && units::selected() == Some(unit), CHANGED);
        Ok(Box::new(Sim { rig, pending: None }))
    }
}

impl Reports for Sim {
    fn output(&mut self, packet: &[u8; 37]) -> Result<()> {
        let (mode, rgb) = match self.rig.0.pid {
            0x0504 => (0x1008, 0x15de),
            0x0510 | 0x0527 | 0x0560 => (0x172d, 0x1741),
            _ => panic!("wrong model"),
        };
        let mut r = self.rig.1.lock().unwrap();
        r.reports += 1;
        let address = u16::from_be_bytes([packet[3], packet[4]]);
        let len = usize::from(packet[2]);
        assert_eq!(packet[0], 4);
        assert!(packet[5 + len..].iter().all(|&v| v == 0));
        assert!(self.pending.is_none());
        match packet[1] {
            0 => {
                let mut reply = [0; 33];
                reply[0] = 5;
                if address == mode {
                    assert_eq!(len, 1);
                    reply[1] = r.state.mode;
                } else {
                    assert_eq!((address, len), (rgb, 4));
                    reply[1..5].copy_from_slice(&r.state.colour);
                }
                self.pending = Some(reply);
            }
            0x40 => {
                assert!(address == mode && len == 1 || address == rgb && len == 3);
                r.writes.push(packet[..5 + len].to_vec());
                if !r.ignore {
                    if address == mode {
                        r.state.mode = packet[5];
                    } else {
                        r.state.colour[..3].copy_from_slice(&packet[5..8]);
                    }
                }
            }
            _ => panic!("Non-RAM destination"),
        }
        let lost = packet[1] == 0x40 && r.lose == Some(r.writes.len());
        if r.after.as_ref().is_some_and(|(n, _)| *n == r.reports) {
            let (_, action) = r.after.take().unwrap();
            action(&mut r.state);
        }
        ensure!(!lost, "No reply");
        Ok(())
    }
    fn input(&mut self, data: &mut [u8; 34], timeout: i32) -> Result<usize> {
        if let Some(reply) = self.pending.take() {
            assert_eq!(timeout, 150);
            data[..33].copy_from_slice(&reply);
            Ok(33)
        } else {
            assert_eq!(timeout, 0);
            Ok(0)
        }
    }
}

impl Rig {
    fn inspect(&self) -> Result<(Editor, Readings)> {
        let (session, rows) = snapshot(self.0.pid, opener()(self.0)?)?;
        Ok((
            Editor(None, Some(SpecialSession::Kraken(session)), None, None),
            rows,
        ))
    }

    fn direct(&self, previous: Option<Receipt>, target: Target) -> Result<Receipt> {
        let mut io = opener()(self.0)?;
        transfer::update(&mut *io, self.0, previous, target, &AtomicBool::new(false))?
            .context("No receipt")
    }
}

fn scoped(
    pid: u16,
    f: impl FnOnce(Rig, scenes::DeviceLighting, Arc<AtomicBool>) -> Result<()>,
) -> Result<()> {
    let id = Unit::new(pid, std::thread::current().name().unwrap().as_bytes(), 1);
    let rig = Rig(
        id,
        Arc::new(Mutex::new(Registers {
            state: SAVED,
            writes: Vec::new(),
            reports: 0,
            after: None,
            lose: None,
            ignore: false,
        })),
    );
    let policy = scenes::DeviceLighting::default();
    let blocked = Arc::new(AtomicBool::new(false));
    USB.set(Some(rig.clone()));
    let result = Scope::Device(id).run(|| {
        scenes::with_management(&blocked, || {
            scenes::with_device_lighting(policy.clone(), || {
                scenes::device_lighting_routes([(pid, id)].into());
                f(rig, policy, blocked.clone())
            })
        })
    });
    USB.set(None);
    result
}

fn game_paint() -> Paint {
    fixture(
        Kind::Headset,
        json!({"effect":"CHROMA_CUSTOM","param":[0,0x1e140a,0,0,0x3c2814]}),
    )
}

#[test]
fn display_and_idle_rules_switch_only_the_ram_mode_and_restore_the_original_editor() -> Result<()> {
    for pid in [0x0527, 0x0560] {
        scoped(pid, |rig, _, _| {
            let (mut editor, _) = rig.inspect()?;
            scenes::adaptive::Rules::prepare_headset(pid, &mut editor);
            assert!(matches!(
                editor.1,
                Some(SpecialSession::Kraken(Session { io: None, .. }))
            ));
            scenes::adaptive::exercise_headset_rule(rig.0, |rules, dark| {
                let (mut editor, mut rows) = rig.inspect()?;
                assert_eq!(
                    rig.1.lock().unwrap().state,
                    if dark {
                        State { mode: 0, ..SAVED }
                    } else {
                        SAVED
                    }
                );
                rules.overlay(pid, &mut editor, &mut rows);
                assert_eq!(rows[0].1.as_ref().unwrap(), &Value::Effect(2, [21, 22, 23]));
                Ok(())
            })?;
            let r = rig.1.lock().unwrap();
            assert_eq!(r.writes.len(), 6);
            for (n, mode) in r.writes.iter().enumerate() {
                assert_eq!(
                    mode,
                    &[
                        4,
                        0x40,
                        1,
                        0x17,
                        0x2d,
                        if n % 2 == 0 { 0 } else { SAVED.mode }
                    ]
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn display_rules_yield_to_external_rgb_and_verify_a_lost_mode_reply() -> Result<()> {
    for pid in [0x0527, 0x0560] {
        for before_dark in [false, true] {
            scoped(pid, |rig, _, _| {
                let mut dimmer = Dimmer::start(rig.0)?;
                assert!(rig.1.lock().unwrap().writes.is_empty());
                if before_dark {
                    rig.1.lock().unwrap().state.colour[0] ^= 1;
                    dimmer.apply(true)?;
                    assert!(dimmer.settle().is_err());
                    assert!(rig.1.lock().unwrap().writes.is_empty());
                } else {
                    rig.1.lock().unwrap().lose = Some(1);
                    dimmer.apply(true)?;
                    dimmer.settle()?;
                    rig.1.lock().unwrap().state.colour[3] ^= 1;
                    assert!(dimmer.stop().is_err());
                    assert_eq!(rig.1.lock().unwrap().writes.len(), 1);
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn display_rules_cancel_queued_mode_writes_and_never_acquire_a_hidden_effect() -> Result<()> {
    scoped(0x0560, |rig, _, _| {
        for mode in [0, 5, 0x7e] {
            rig.1.lock().unwrap().state.mode = mode;
            assert!(Dimmer::start(rig.0).is_err());
        }
        assert!(rig.1.lock().unwrap().writes.is_empty());
        rig.1.lock().unwrap().state = SAVED;
        let mut dimmer = Dimmer::start(rig.0)?;
        dimmer.apply(true)?;
        dimmer.stop()?;
        let state = rig.1.lock().unwrap();
        assert_eq!(state.state, SAVED);
        assert!(matches!(state.writes.len(), 0 | 2));
        Ok(())
    })
}

#[test]
fn every_supported_model_uses_only_its_two_ram_controls_and_preserves_intensity() -> Result<()> {
    for pid in MODELS {
        assert!(scenes::game_candidate(pid));
        assert!(!scenes::candidate(pid));
        scoped(pid, |rig, _, _| {
            let mut lights = GameLights::default();
            let (mut editor, _) = rig.inspect()?;
            let mut paint = game_paint();
            assert_eq!(color(&paint), [15, 30, 45]);
            lights.game(pid, &paint, true, &mut editor)?;
            lights.settle(pid)?;
            let (mut editor, mut rows) = rig.inspect()?;
            assert_eq!(rows[0].1.as_ref().unwrap(), &Value::Effect(1, [15, 30, 45]));
            lights.overlay(pid, &mut editor, &mut rows);
            assert_eq!(rows[0].1.as_ref().unwrap(), &Value::Effect(2, [21, 22, 23]));
            assert!(matches!(
                editor.1,
                Some(SpecialSession::Kraken(Session { io: None, .. }))
            ));
            let reports = rig.1.lock().unwrap().reports;
            // A new client takes over the same receipt, never the game color.
            paint.owner = 2;
            lights.game(pid, &paint, true, &mut editor)?;
            lights.end_games(&[Output::Product(pid)].into())?;
            assert_eq!(rig.1.lock().unwrap().reports, reports);
            lights.0.get_mut(&pid).unwrap().next = Instant::now();
            lights.game(pid, &paint, false, &mut editor)?;
            lights.settle(pid)?;
            assert_eq!(rig.1.lock().unwrap().reports, reports + 4);
            assert_eq!(rig.1.lock().unwrap().writes.len(), 2);
            lights.end_games(&BTreeSet::new())?;
            let r = rig.1.lock().unwrap();
            assert_eq!(r.state, SAVED);
            assert_eq!(r.writes.len(), 4);
            assert_eq!(r.writes[0][5..], [15, 30, 45]);
            assert_eq!(r.writes[1][5..], [1]);
            assert_eq!(r.writes[2][5..], [21, 22, 23]);
            assert_eq!(r.writes[3][5..], [0x0b]);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn the_editor_reopens_only_its_own_verified_arrival_after_the_game_yields() -> Result<()> {
    let pid = 0x510;
    for replaced in [false, true] {
        scoped(pid, |rig, _, _| {
            let mut lights = GameLights::default();
            let (mut editor, _) = rig.inspect()?;
            lights.game(pid, &game_paint(), true, &mut editor)?;
            lights.settle(pid)?;
            lights.end_games(&BTreeSet::new())?;
            let change = Change {
                pid,
                control: Control::Kraken { rgb: true },
                previous: Value::Effect(2, [21, 22, 23]),
                next: Value::Effect(1, [30, 40, 50]),
            };
            let reports = rig.1.lock().unwrap().reports;
            if replaced {
                scenes::device_lighting_routes([(pid, Unit::new(pid, b"other", 2))].into());
                assert!(editor.apply(change).is_err());
                assert_eq!(rig.1.lock().unwrap().reports, reports);
            } else {
                editor.apply(change)?;
                assert_eq!(
                    rig.1.lock().unwrap().state,
                    State {
                        mode: 1,
                        colour: [30, 40, 50, 74]
                    }
                );
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn dark_incompatible_and_unstable_states_cannot_authorize_a_transfer() -> Result<()> {
    for pid in [0x501, 0x506, INLINE, 0x521, 0x52d, 0x568] {
        assert!(!game_candidate(pid));
    }
    let pid = 0x504;
    scoped(pid, |rig, _, _| {
        let mut lights = GameLights::default();
        let mut editor = Editor::default();
        let mut bad = game_paint();
        bad.owner = 0;
        assert!(lights.game(pid, &bad, true, &mut editor).is_err());
        let mouse = fixture(Kind::Mouse, json!({"effect":"CHROMA_NONE"}));
        assert!(lights.game(pid, &mouse, true, &mut editor).is_err());
        Scope::Device(Unit::paired(pid, b"bt"))
            .run(|| assert!(lights.game(pid, &game_paint(), true, &mut editor).is_err()));
        assert!(
            lights
                .game(0x510, &game_paint(), true, &mut editor)
                .is_err()
        );
        assert!(lights.0.is_empty());
        assert_eq!(rig.1.lock().unwrap().reports, 0);
        for state in [
            State { mode: 0, ..SAVED },
            State { mode: 5, ..SAVED },
            State {
                mode: 0x11,
                ..SAVED
            },
            State {
                colour: [0, 0, 0, 30],
                ..SAVED
            },
            State {
                colour: [12, 15, 16, 0],
                ..SAVED
            },
        ] {
            rig.1.lock().unwrap().state = state;
            assert!(rig.direct(None, Target::Color([1, 2, 3])).is_err());
        }
        {
            let mut r = rig.1.lock().unwrap();
            r.state = SAVED;
            let n = r.reports + 2;
            r.after = Some((n, Box::new(|s| s.colour[3] += 1)));
        }
        assert!(rig.direct(None, Target::Color([1, 2, 3])).is_err());
        assert!(rig.1.lock().unwrap().writes.is_empty());
        Ok(())
    })
}

#[test]
fn a_peer_change_or_lost_reply_never_triggers_a_retry() -> Result<()> {
    let pid = 0x510;
    for case in 0..4 {
        scoped(pid, |rig, _, _| {
            {
                let mut r = rig.1.lock().unwrap();
                r.lose = Some(1);
                match case {
                    0 => r.ignore = true,
                    1 => r.after = Some((5, Box::new(|s| s.colour[3] += 1))),
                    2 => r.after = Some((5, Box::new(|s| s.mode = 0))),
                    _ => {}
                }
            }
            let outcome = rig.direct(None, Target::Color([0; 3]));
            if case < 3 {
                assert!(outcome.is_err());
                assert_eq!(rig.1.lock().unwrap().writes.len(), 1);
            } else {
                let receipt = outcome?;
                // A game can own a black frame. An outside mode change
                // still cancels both the next update and every undo.
                let verified = rig.direct(Some(receipt), Target::Color([0; 3]))?;
                rig.1.lock().unwrap().state.mode = 5;
                assert!(rig.direct(Some(verified), Target::Restore).is_err());
                assert!(rig.direct(Some(verified), Target::Color([9; 3])).is_err());
                assert_eq!(rig.1.lock().unwrap().writes.len(), 2);
            }
            Ok(())
        })?;
    }
    scoped(pid, |rig, _, _| {
        let mut r = rig.1.lock().unwrap();
        r.state.mode = 1;
        r.lose = Some(2);
        drop(r);
        // The mode was already 1. Its readback cannot prove that the
        // reselect arrived, so a missing acknowledgement is terminal.
        assert!(rig.direct(None, Target::Color([4, 5, 6])).is_err());
        assert_eq!(rig.1.lock().unwrap().writes.len(), 2);
        Ok(())
    })
}

#[test]
fn stop_after_rgb_revalidates_before_reselect_and_restores_the_original_color() -> Result<()> {
    scoped(0x527, |rig, _, _| {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        rig.1.lock().unwrap().after =
            Some((5, Box::new(move |_| cancel.store(true, Ordering::Release))));
        let mut io = opener()(rig.0)?;
        let previous = transfer::update(&mut *io, rig.0, None, Target::Color([9; 3]), &stop)?;
        assert_eq!(rig.1.lock().unwrap().writes.len(), 1);
        assert_eq!(rig.1.lock().unwrap().state.mode, SAVED.mode);
        rig.direct(previous, Target::Restore)?;
        assert_eq!(rig.1.lock().unwrap().state, SAVED);
        assert_eq!(rig.1.lock().unwrap().writes.len(), 3);
        Ok(())
    })
}

#[test]
fn endpoint_and_global_opt_out_are_checked_from_the_transfer_thread_before_each_set() -> Result<()>
{
    let pid = 0x560;
    for n in [4, 5] {
        for global in [true, false] {
            scoped(pid, |rig, policy, blocked| {
                let folder = rig.0.folder();
                rig.1.lock().unwrap().after = Some((
                    n,
                    Box::new(move |_| {
                        if global {
                            blocked.store(true, Ordering::Release);
                        } else {
                            policy.update(&[folder].into()).unwrap();
                        }
                    }),
                ));
                let mut lights = GameLights::default();
                lights.game(pid, &game_paint(), true, &mut Editor::default())?;
                assert!(lights.settle(pid).is_err());
                lights.relinquish();
                assert_eq!(rig.1.lock().unwrap().writes.len(), n - 4);
                check_idle(pid, Some(rig.0))
            })?;
        }
    }
    Ok(())
}

#[test]
fn a_stalled_read_never_queues_more_work_and_loses_its_ticket_on_handoff_or_timeout() -> Result<()>
{
    let pid = 0x510;
    for timeout in [false, true] {
        scoped(pid, |rig, _, _| {
            let (started, ready) = mpsc::sync_channel(1);
            let (release, held) = mpsc::sync_channel(1);
            rig.1.lock().unwrap().after = Some((
                1,
                Box::new(move |_| {
                    started.send(()).unwrap();
                    held.recv_timeout(Duration::from_secs(2)).unwrap();
                }),
            ));
            let mut lights = GameLights::default();
            let mut editor = Editor::default();
            lights.game(pid, &game_paint(), true, &mut editor)?;
            ready.recv_timeout(Duration::from_secs(1))?;
            for _ in 0..20 {
                lights.game(pid, &game_paint(), false, &mut editor)?;
            }
            assert!(check_idle(pid, Some(rig.0)).is_err());
            assert!(check_idle(pid, None).is_err());
            check_idle(pid, Some(Unit::new(pid, b"other", 1)))?;
            if timeout {
                let now = Instant::now();
                let result =
                    scenes::with_recovery_deadline(now, || lights.end_games(&BTreeSet::new()));
                assert!(result.is_err());
                assert!(now.elapsed() < Duration::from_millis(500));
            } else {
                scenes::device_lighting_routes([(pid, Unit::new(pid, b"new", 2))].into());
                lights.retain(&[pid]);
            }
            assert!(lights.0.is_empty());
            assert!(check_idle(pid, Some(rig.0)).is_err());
            release.send(())?;
            let deadline = Instant::now() + Duration::from_secs(1);
            while check_idle(pid, Some(rig.0)).is_err() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            check_idle(pid, Some(rig.0))?;
            assert!(rig.1.lock().unwrap().writes.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

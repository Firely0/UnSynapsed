//! Private report fixtures. Never enumerate a physical product here.
use super::*;
use crate::{
    catalog::{Session, quick_lighting::Plan},
    link::Transport,
    studio::{Layer, layout::Selection},
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn unit(pid: u16) -> Unit {
    Unit::new(pid, b"standard USB", 13)
}

fn rows(pid: u16) -> Vec<(Control, Value)> {
    endpoint(pid)
        .unwrap()
        .1
        .iter()
        .map(|&c| (c, Value::Brightness(123)))
        .collect()
}

fn scene(pid: u16, id: u8) -> Timeline {
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Product(pid));
    layer.pixels = Some(Selection {
        layout: id,
        cells: layout::design::find(pid, id).unwrap().all(),
    });
    layer.stops = [(0, [252, 44, 10]), (1000, [252, 44, 10])].into();
    Timeline {
        level: 50,
        layers: vec![layer],
        ..Default::default()
    }
}

fn plan(pid: u16, id: u8) -> Plan {
    let still = Still::render(unit(pid), &rows(pid), &scene(pid, id), 645).unwrap();
    assert!(still.preview().all(|(_, rgb)| rgb == [126, 22, 5]));
    let mut plan = still.review();
    assert!(
        plan.confirmation()
            .contains("cannot be read or restored automatically")
    );
    assert!(
        plan.external()
            && plan.write_only()
            && plan.live_edits().is_empty()
            && plan.storage().is_none()
    );
    assert!(!plan.matches_preferences(None, Some(Value::Effect(1, [126, 22, 5]))));
    plan.approve_review();
    plan
}

#[derive(Default)]
struct Capture {
    layout: u8,
    edition: u8,
    lose: Option<usize>,
    switch: bool,
    stale: bool,
    paired: bool,
    revoke: bool,
    blocked: Arc<AtomicBool>,
    writes: Vec<Vec<u8>>,
}

struct Device {
    pid: u16,
    state: Rc<RefCell<Capture>>,
    reply: [u8; 90],
}

impl Transport for Device {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.state.borrow().paired.then_some((0xbbb, true))
    }
    fn send(&mut self, p: &[u8; 90]) -> Result<()> {
        let mut s = self.state.borrow_mut();
        let mut r = *p;
        r[0] = 2;
        match &p[5..] {
            [3, 0, 0x86, ..] => {
                assert_eq!(p[1], if self.pid == 0x221 { 0x3f } else { 0xff });
                r[8] = s.layout;
                r[9] = s.edition + u8::from(s.switch && !s.writes.is_empty());
            }
            [3, 3, 0x83, 1, _, ..] => {
                let tx = match self.pid {
                    0x239 => 0x1f,
                    0x50 => 0x3f,
                    _ => 0xff,
                };
                assert_eq!(p[1], tx);
                r[10] = if s.stale { 98 } else { 123 };
            }
            [_, 3, 10..=12, ..] => {
                s.writes.push([&p[1..2], &p[5..8 + p[5] as usize]].concat());
                if s.revoke {
                    s.blocked.store(true, Ordering::Release);
                }
            }
            _ => panic!("unexpected report {:02X?}", &p[1..14]),
        }
        r[88] = r[2..88].iter().fold(0, |a, b| a ^ b);
        self.reply = r;
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let s = self.state.borrow();
        ensure!(
            self.reply[7] >= 128 || s.lose != Some(s.writes.len()),
            "missing acknowledgement"
        );
        Ok(self.reply)
    }
}

fn send(
    plan: Plan,
    scope: units::Scope,
    state: Capture,
) -> (Result<()>, Option<WriteEvidence>, Vec<Vec<u8>>) {
    let pid = plan.pid;
    let blocked = state.blocked.clone();
    let state = Rc::new(RefCell::new(state));
    let link = Link {
        pid,
        io: Box::new(Device {
            pid,
            state: state.clone(),
            reply: [0; 90],
        }),
    };
    let mut session = Session::from_controls(link, rows(pid), None);
    let mut evidence = None;
    let result = scope.run(|| {
        scenes::with_management(&blocked, || {
            session.apply_quick_lighting_observed(plan, &mut evidence)
        })
    });
    (result, evidence, state.take().writes)
}

#[test]
fn every_reviewed_layout_stages_only_traced_cells_then_activates_once() -> Result<()> {
    let mut count = 0;
    for (&(pid, id), map) in MAPS.iter() {
        assert!(!scenes::game_candidate(pid) && layout::find(pid, id).is_none());
        for &edition in &map.editions {
            count += 1;
            let (result, evidence, writes) = send(
                plan(pid, id),
                units::Scope::Device(unit(pid)),
                Capture {
                    layout: id,
                    edition,
                    ..Default::default()
                },
            );
            result?;
            assert_eq!(evidence, None);
            let tx = if matches!(pid, 0x221 | 0x50 | 0x53) {
                0x3f
            } else {
                0xff
            };
            let (last, frames) = writes.split_last().unwrap();
            assert_eq!(last, &[tx, 2, 3, 10, 5, 0]);
            let width = match pid {
                0x46 => 16,
                0xc00 => 15,
                0x50 | 0x53 => 3,
                _ => 22,
            };
            assert_eq!(frames.len(), if width == 22 { 6 } else { 1 });
            for (row, (frame, order)) in
                frames.iter().zip(map.order.chunks_exact(width)).enumerate()
            {
                let bytes = if width == 22 {
                    assert_eq!(&frame[..8], &[tx, 70, 3, 11, 255, row as u8, 0, 21]);
                    &frame[8..]
                } else {
                    assert_eq!(
                        &frame[..6],
                        &[tx, (2 + width * 3) as u8, 3, 12, 0, width as u8 - 1]
                    );
                    &frame[6..]
                };
                assert_eq!(bytes.len(), 3 * width);
                for (rgb, id) in bytes.chunks_exact(3).zip(order) {
                    assert_eq!(
                        rgb,
                        if id.is_some() {
                            [126, 22, 5]
                        } else {
                            [0, 0, 0]
                        }
                    );
                }
            }
        }
    }
    assert_eq!((MAPS.len(), count), (57, 103));
    assert_eq!(MAPS[&(0x203, 1)].order[3], Some(4));
    assert_eq!(MAPS[&(0x209, 1)].order[3], Some(2));
    assert_eq!(MAPS[&(0x46, 0)].order[15], Some(2));
    assert_eq!(MAPS[&(0xc00, 0)].order[14], Some(0));
    Ok(())
}

#[test]
fn jis_enter_is_one_reviewed_light_and_requires_the_exact_edition() -> Result<()> {
    let pid = 0x0221;
    // The 0203 manifest lists no upper Enter alias. All 115 other
    // positions match both BlackWidow V2 editions and the Ornata.
    let order = &MAPS[&(pid, 12)].order;
    assert_eq!(order, &MAPS[&(0x0203, 12)].order);
    let keyboard = layout::find(0x021e, 12).unwrap();
    assert_eq!(keyboard.cells.len(), 115);
    for cell in &keyboard.cells {
        let [address] = cell.leds[..] else { panic!() };
        assert_eq!(
            order[usize::from(address / 32 * 22 + address % 32)],
            Some(cell.id)
        );
    }
    let mut t = scene(pid, 12);
    t.layers[0].pixels.as_mut().unwrap().cells = [0x30f].into();
    for edition in [0, 128, 129] {
        let mut plan = Still::render(unit(pid), &rows(pid), &t, 0)?.review();
        plan.approve_review();
        let (result, _, writes) = send(
            plan,
            units::Scope::Device(unit(pid)),
            Capture {
                layout: 12,
                edition,
                ..Default::default()
            },
        );
        if edition == 128 {
            assert!(result.is_err() && writes.is_empty());
            continue;
        }
        result?;
        for (row, packet) in writes[..6].iter().enumerate() {
            for (col, color) in packet[8..].chunks_exact(3).enumerate() {
                assert_eq!(
                    color,
                    if (row, col) == (3, 14) {
                        [126, 22, 5]
                    } else {
                        [0; 3]
                    }
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_saved_wheel_and_side_grid_cannot_move_to_another_led_or_the_profile_slot() -> Result<()> {
    for pid in [0x50, 0x53] {
        let mut s = scene(pid, 0);
        s.layers[0].pixels.as_mut().unwrap().cells = [2, 0x300].into();
        let mut plan = Still::render(unit(pid), &rows(pid), &s, 0)?.review();
        plan.approve_review();
        let (result, _, writes) = send(plan, units::Scope::Device(unit(pid)), Capture::default());
        result?;
        assert_eq!(
            writes,
            [
                vec![0x3f, 11, 3, 12, 0, 2, 126, 22, 5, 0, 0, 0, 126, 22, 5],
                vec![0x3f, 2, 3, 10, 5, 0]
            ]
        );
    }
    let (result, _, writes) = send(
        plan(0x239, 1),
        units::Scope::Device(unit(0x239)),
        Capture::default(),
    );
    result?;
    assert_eq!(writes, [vec![0x3f, 4, 3, 10, 6, 126, 22, 5]]);
    Ok(())
}

#[test]
fn no_activation_or_retry_on_an_incomplete_or_disowned_picture() {
    let pid = 0x203;
    let scope = units::Scope::Device(unit(pid));
    for (lose, switch, revoke, count) in [
        (Some(1), false, false, 1),
        (Some(4), false, false, 4),
        (Some(7), false, false, 7),
        (None, true, false, 6),
        (None, false, true, 1),
    ] {
        let (result, evidence, writes) = send(
            plan(pid, 1),
            scope.clone(),
            Capture {
                layout: 1,
                edition: 3,
                lose,
                switch,
                revoke,
                ..Default::default()
            },
        );
        assert!(result.is_err());
        assert_eq!(evidence, None);
        assert_eq!(writes.len(), count);
        assert_eq!(writes.iter().any(|p| p[3] == 10), count == 7);
    }
}

#[test]
fn a_stale_ambiguous_or_unreviewed_picture_sends_nothing() {
    let pid = 0x203;
    let scope = units::Scope::Device(unit(pid));
    let fresh = || Capture {
        layout: 1,
        ..Default::default()
    };
    let reject = |plan: Plan, scope: units::Scope, mut capture: Capture| {
        capture.lose = None;
        let (result, evidence, writes) = send(plan, scope, capture);
        assert!(result.is_err() && writes.is_empty());
        assert_eq!(evidence, Some(WriteEvidence::NotSent));
    };
    reject(
        Still::render(unit(pid), &rows(pid), &scene(pid, 1), 200)
            .unwrap()
            .review(),
        scope.clone(),
        fresh(),
    );
    reject(plan(pid, 1), units::Scope::Unfiltered, fresh());
    reject(
        plan(pid, 1),
        units::Scope::Device(Unit::new(pid, b"standard USB", 14)),
        fresh(),
    );
    for capture in [
        Capture {
            layout: 3,
            ..fresh()
        },
        Capture {
            edition: 4,
            ..fresh()
        },
        Capture {
            stale: true,
            ..fresh()
        },
        Capture {
            paired: true,
            ..fresh()
        },
    ] {
        reject(plan(pid, 1), scope.clone(), capture);
    }
    assert!(Still::render(Unit::paired(pid, b"BT"), &rows(pid), &scene(pid, 1), 0).is_err());
    assert!(Still::render(unit(pid), &rows(pid), &scene(pid, 1), 4000).is_err());
    assert!(Still::render(unit(pid), &rows(pid), &Timeline::default(), 0).is_err());
    for kind in [Kind::Battery, Kind::Reactive, Kind::Audio] {
        let mut t = scene(pid, 1);
        t.layers[0].kind = kind;
        assert!(Still::layout(pid, &t).is_none());
    }
    for (pid, id) in [(0x216, 12), (0x221, 9)] {
        assert!(Still::layout(pid, &scene(pid, id)).is_none());
    }
    for pid in [0x021a, 0x021e, 0x005c, 0x02e0, 0x02e1] {
        assert!(!supported(pid));
    }
}

fn fire_link(pid: u16, state: &Rc<RefCell<Capture>>) -> Link {
    Link {
        pid,
        io: Box::new(Device {
            pid,
            state: state.clone(),
            reply: [0; 90],
        }),
    }
}

fn fire_request(pid: u16, speed: u8) -> fire::Review {
    let mut review = fire::Review::new(unit(pid), &rows(pid), speed, 3).unwrap();
    review.approve();
    review
}

#[test]
fn fire_uses_only_the_reviewed_rows_on_every_supported_layout() -> Result<()> {
    let mut count = 0;
    for (&(pid, layout), map) in MAPS.iter() {
        assert!(fire::supported(pid));
        for &edition in &map.editions {
            count += 1;
            let state = Rc::new(RefCell::new(Capture {
                layout,
                edition,
                ..Default::default()
            }));
            let mut bank = scenes::Bank::default();
            let mut evidence = None;
            let target = Output::Product(pid);
            units::Scope::Device(unit(pid)).run(|| -> Result<()> {
                crate::simulation::with_control_links(vec![fire_link(pid, &state)], || {
                    bank.start_fire(fire_request(pid, 3), 91, &mut evidence)
                })?;
                assert_eq!(evidence, Some(WriteEvidence::Sent));
                assert_eq!(bank.tokens().collect::<Vec<_>>(), [(target, 91)]);
                assert!(bank.animated() && !bank.fast_matrix());
                assert_eq!(bank.frame_interval(), crate::live_effects::FRAME);
                assert!(
                    bank.start_fire(fire_request(pid, 1), 92, &mut evidence)
                        .is_err()
                );
                assert_eq!(evidence, Some(WriteEvidence::NotSent));
                bank.stop(Some(91), Some(Output::Mouse), None)?;
                bank.stop(Some(90), None, None)?;
                bank.stop(None, None, Some(0x123))?;
                bank.tick()?;
                bank.stop(Some(91), Some(target), None)?;
                assert!(!bank.animated() && bank.active_pids().next().is_none());
                bank.tick()
            })?;
            let trace = state.take();
            let len = if layout == 0 { 2 } else { 7 };
            assert_eq!(trace.writes.len(), 2 * len);
            let tx = if matches!(pid, 0x221 | 0x50 | 0x53) {
                0x3f
            } else {
                0xff
            };
            for frame in trace.writes.chunks_exact(len) {
                let (last, data) = frame.split_last().unwrap();
                assert_eq!(last, &[tx, 2, 3, 10, 5, 0]);
                let mut pixels = Vec::new();
                for (i, row) in data.iter().enumerate() {
                    if layout == 0 {
                        assert_eq!(
                            &row[..6],
                            &[
                                tx,
                                (2 + map.order.len() * 3) as u8,
                                3,
                                12,
                                0,
                                map.order.len() as u8 - 1
                            ]
                        );
                        pixels.extend(row[6..].chunks_exact(3));
                    } else {
                        assert_eq!(&row[..8], &[tx, 70, 3, 11, 255, i as u8, 0, 21]);
                        pixels.extend(row[8..].chunks_exact(3));
                    }
                }
                assert_eq!(pixels.len(), map.order.len());
                assert!(pixels.iter().any(|p| p[0] > 0));
                for (id, rgb) in map.order.iter().zip(pixels) {
                    if id.is_none() {
                        assert_eq!(rgb, [0; 3]);
                    }
                }
            }
        }
    }
    assert_eq!(count, 103);
    Ok(())
}

#[test]
fn fire_speed_uses_the_studio_clock_and_never_borrows_the_single_light() -> Result<()> {
    for (speed, period) in [(1, 2000), (2, 4000), (3, 8000)] {
        let mut frame = Frame::new(unit(0x221), 12, rows(0x221));
        let scene = fire_request(0x221, speed)
            .preset()
            .preset_timeline()
            .unwrap();
        assert_eq!(scene.layers[0].kind, Kind::Fire);
        assert_eq!(scene.layers[0].motion.period, Some(period));
        frame.render(&scene, 0)?;
        let start = frame.cells.clone();
        frame.render(&scene, 100)?;
        assert_ne!(frame.cells, start);
        frame.render(&scene, period)?;
        assert_eq!(frame.cells, start);
    }
    assert!(!fire::supported(0x0239));
    assert!(fire::Review::new(unit(0x239), &rows(0x239), 3, 0).is_err());
    assert!(fire::Review::new(unit(0x221), &rows(0x221), 4, 0).is_err());
    assert!(fire::Review::new(unit(0x221), &[], 3, 0).is_err());
    let mut dark = rows(0x221);
    dark[0].1 = Value::Brightness(0);
    assert!(fire::Review::new(unit(0x221), &dark, 3, 0).is_err());
    Ok(())
}

#[test]
fn fire_never_starts_without_a_current_review_or_restarts_after_interruption() -> Result<()> {
    let pid = 0x221;
    let scope = units::Scope::Device(unit(pid));
    let mut evidence = None;
    let mut bank = scenes::Bank::default();
    crate::simulation::with_control_links(vec![], || {
        let mut reject = |review, token| {
            assert!(bank.start_fire(review, token, &mut evidence).is_err());
            assert_eq!(evidence, Some(WriteEvidence::NotSent));
            assert!(!bank.animated());
        };
        scope.run(|| {
            reject(fire::Review::new(unit(pid), &rows(pid), 3, 3).unwrap(), 21);
            reject(fire_request(pid, 3), 0);
        });
        units::Scope::Device(Unit::new(pid, b"standard USB", 14))
            .run(|| reject(fire_request(pid, 3), 21));
    });
    for stop in 0..=9 {
        let state = Rc::new(RefCell::new(Capture {
            layout: 1,
            ..Default::default()
        }));
        scope.run(|| -> Result<()> {
            let blocked = state.borrow().blocked.clone();
            scenes::with_management(&blocked, || -> Result<()> {
                crate::simulation::with_control_links(vec![fire_link(pid, &state)], || {
                    bank.start_fire(fire_request(pid, 2), 21, &mut evidence)
                })?;
                assert_eq!(state.borrow().writes.len(), 7);
                bank.fire_power(false, 3);
                assert!(bank.animated());
                match stop {
                    0 => bank.fire_power(true, 3),
                    1 => bank.fire_power(false, 5),
                    2 => bank.retain(&[]),
                    3 => bank.relinquish(),
                    4 => state.borrow_mut().stale = true,
                    5 => state.borrow_mut().edition = 129, // Also valid on 0221, but not our edition.
                    6 => state.borrow_mut().revoke = true,
                    7 => state.borrow_mut().lose = Some(9),
                    8 => state.borrow_mut().lose = Some(14),
                    _ => state.borrow_mut().layout = 2,
                }
                assert_eq!(bank.tick().is_err(), stop >= 4);
                assert!(!bank.animated());
                bank.tick()?;
                bank.stop(None, None, None)?;
                Ok(())
            })
        })?;
        let extra = match stop {
            6 => 1,
            7 => 2,
            8 => 7,
            _ => 0,
        };
        assert_eq!(state.borrow().writes.len(), 7 + extra);
    }
    Ok(())
}

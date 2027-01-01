use super::*;
use crate::{
    catalog::units::{Scope, Unit},
    chroma::{Kind, Paint, fixture},
    studio::Output,
};
use serde_json::json;
use std::time::{Duration, Instant};

fn paint(wheel: u32, logo: u32) -> Paint {
    let mut row = [0u32; 30];
    row[1] = wheel;
    row[2] = logo;
    fixture(Kind::Mouse, json!({"effect":"CHROMA_CUSTOM","param":row}))
}

fn unit() -> Unit {
    Unit::new(PID, b"elite", 1)
}

#[test]
fn sdk_button_light_needs_an_authorized_worker_and_fresh_focus_through_the_transfer() {
    use crate::{
        chroma::{
            reactive::{Player, Route},
            testing::{send, with_reactive_client},
        },
        studio::{
            layout::Selection,
            trigger::{Keys, keyboard_keys},
        },
    };
    with_reactive_client(PID, |feed, port, session| {
        let source = Unit::new(0x026c, b"keyboard", 8);
        let selected = Route {
            session,
            source,
            output: unit(),
            layout: 1,
            keys: Keys::Linked {
                model: source.pid,
                selection: Selection {
                    layout: 1,
                    cells: keyboard_keys(source.pid, 1).unwrap()[&4].clone(),
                },
            },
        };
        Scope::Device(unit()).run(|| {
            for cancel in [true, false] {
                let (focus, ticket) = feed.allow_reactive(&selected, true).unwrap();
                let request =
                    json!({"effect":"CHROMA_REACTIVE","param":{"duration":2,"color":0x332211}});
                assert_eq!(send(port, "PUT", "/chromasdk/mouse", &request)["result"], 0);
                let mut paint = feed.snapshot().product(&PRODUCTS[&PID]).unwrap().clone();
                let m = mouse();
                let before = m.borrow().effects.clone();
                let mut bank = scenes::Bank::default();
                assert!(bank.begin_discrete(PID, link(&m), &paint).is_err());
                assert_eq!(m.borrow().reports, 0);
                let mut player = Player::new(ticket);
                player.simulate(|| Ok(true));
                player
                    .render(PID, &mut paint, |u| u == source || u == unit())
                    .unwrap();
                bank.begin_discrete(PID, link(&m), &paint).unwrap();
                if cancel {
                    assert!(!focus.update(false));
                }
                bank.tick().unwrap();
                if cancel {
                    assert!(m.borrow().writes.is_empty());
                } else {
                    assert_eq!(
                        m.borrow().writes,
                        [
                            vec![0, 1, 1, 0, 0, 1, 17, 34, 51],
                            vec![0, 4, 1, 0, 0, 1, 17, 34, 51],
                        ]
                    );
                }
                bank.end_games(&Default::default()).unwrap();
                assert_eq!(m.borrow().effects, before);
                assert_eq!(m.borrow().writes.len(), if cancel { 0 } else { 4 });
            }
        })
    })
}

#[test]
fn refused_first_led_never_claims_a_matching_game_color() -> Result<()> {
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let mut bank = scenes::Bank::default();
        let link = scenes::matching_refusal(link(&m), [15, 2]);
        bank.begin_discrete(PID, link, &paint(0x332211, 0x665544))?;
        assert!(bank.tick().is_err());
        bank.end_games(&Default::default())?;
        assert_eq!(m.borrow().writes.len(), 1);
        Ok(())
    })
}

#[test]
fn the_two_cells_keep_the_original_effects_through_game_handoff() -> Result<()> {
    assert!(scenes::game_candidate(PID));
    assert!(scenes::candidate(PID));
    Scope::Device(unit()).run(|| {
        let m = mouse();
        let before = m.borrow().effects.clone();
        let mut bank = scenes::Bank::default();
        let out = Output::Product(PID);
        let mut colors = paint(0x332211, 0x665544);
        bank.begin_discrete(PID, link(&m), &colors)?;
        assert_eq!(bank.game_owner(out), Some(1));
        assert!(bank.tokens().next().is_none());
        assert!(bank.animated());
        bank.tick()?;
        assert_eq!(
            m.borrow().writes,
            [
                vec![0, 1, 1, 0, 0, 1, 17, 34, 51],
                vec![0, 4, 1, 0, 0, 1, 68, 85, 102],
            ]
        );
        let mut session = inspect(&m);
        bank.overlay(PID, &mut session, &mut Vec::new());
        let values = edits(&session);
        assert_eq!(values[0].previous, Value::Effect(3, [0; 3]));
        assert_eq!(values[1].previous, Value::Effect(1, [1, 2, 3]));
        colors.owner = 2;
        bank.game(PID, &colors, false, &Default::default())?;
        bank.end_games(&[out].into())?;
        assert_eq!(bank.game_owner(out), Some(2));
        bank.tick()?;
        assert_eq!(m.borrow().writes.len(), 2);
        bank.end_games(&Default::default())?;
        assert_eq!(bank.game_owner(out), None);
        assert_eq!(m.borrow().effects, before);
        assert_eq!(m.borrow().levels, [85, 73]);
        assert_eq!(m.borrow().writes.len(), 4);
        Ok(())
    })
}

#[test]
fn changed_colors_are_throttled_per_completed_update_and_skip_unchanged_zones() -> Result<()> {
    Scope::Device(unit()).run(|| {
        let m = mouse();
        m.borrow_mut().lost_ack = true;
        let before = m.borrow().effects.clone();
        let mut l = link(&m);
        let mut game = Playback::open(&mut l)?;
        let start = Instant::now();
        game.show(&mut l, &paint(0x332211, 0x665544).frame, start)?;
        let reports = m.borrow().reports;
        let next = paint(0x332211, 0);
        game.show(&mut l, &next.frame, start + Duration::from_millis(100))?;
        assert_eq!(m.borrow().reports, reports);
        game.show(&mut l, &next.frame, start + Duration::from_secs(2))?;
        assert_eq!(m.borrow().writes.len(), 3);
        assert_eq!(m.borrow().effects[1], [0, 4, 1, 0, 0, 1, 0, 0, 0]);
        game.show(&mut l, &next.frame, start + Duration::from_secs(4))?;
        assert_eq!(m.borrow().writes.len(), 3);
        game.stop(&mut l)?;
        assert_eq!(m.borrow().effects, before);
        assert_eq!(m.borrow().writes.len(), 5);
        Ok(())
    })
}

#[test]
fn both_lit_static_capable_zones_and_one_selected_direct_mouse_are_required() {
    let invalid: &[fn(&mut Mouse)] = &[
        |m| m.paired = true,
        |m| m.regions.truncate(5),
        |m| m.levels[0] = 0,
        |m| m.levels[1] = 0,
        |m| m.live[0] = 0,
        |m| m.live[1] = 0,
        |m| m.masks[0] = vec![1, 2, 3],
        |m| m.effects[0] = vec![0, 1, 1, 0, 0, 1, 0, 0, 0],
        |m| m.effects[1] = vec![0, 4, 2, 1, 0, 1, 0, 0, 0],
        |m| m.effects[1].push(1),
    ];
    for setup in invalid {
        let m = mouse();
        setup(&mut m.borrow_mut());
        Scope::Device(unit()).run(|| assert!(Playback::open(&mut link(&m)).is_err()));
        assert!(m.borrow().writes.is_empty());
    }
    let m = mouse();
    for scope in [
        Scope::Unfiltered,
        Scope::Device(Unit::paired(PID, b"elite")),
        Scope::Device(Unit::new(0x0046, b"elite", 1)),
    ] {
        scope.run(|| assert!(Playback::open(&mut link(&m)).is_err()));
    }
    Scope::Device(unit()).run(|| {
        let mut bank = scenes::Bank::default();
        let keyboard = fixture(Kind::Keyboard, json!({"effect":"CHROMA_NONE"}));
        assert!(bank.begin_discrete(PID, link(&m), &keyboard).is_err());
        let mut wrong = link(&m);
        wrong.pid = 0x0046;
        let mut colors = paint(1, 2);
        assert!(bank.begin_discrete(PID, wrong, &colors).is_err());
        colors.owner = 0;
        assert!(bank.begin_discrete(PID, link(&m), &colors).is_err());
    });
    assert_eq!(m.borrow().reports, 0);
}

#[test]
fn between_zone_edits_a_level_peer_or_permission_change_prevents_all_further_writes() -> Result<()>
{
    let interventions: &[fn(&mut Mouse)] = &[
        |m| m.levels[0] = 0,
        |m| m.levels[1] += 1,
        |m| m.live[0] = 0,
        |m| m.live[1] += 1,
        |m| m.effects[0][7] = 99,
        |m| m.effects[1][8] = 99,
        |m| m.masks[1] = vec![4, 1, 2, 3],
        |_| scenes::device_lighting_routes([(PID, Unit::new(PID, b"elite", 2))].into()),
    ];
    for &change in interventions {
        let m = mouse();
        m.borrow_mut().after_first = Some(Box::new(change));
        Scope::Device(unit()).run(|| {
            scenes::with_device_lighting(Default::default(), || -> Result<()> {
                scenes::device_lighting_routes([(PID, unit())].into());
                let mut bank = scenes::Bank::default();
                bank.begin_discrete(PID, link(&m), &paint(1, 2))?;
                assert!(bank.tick().is_err());
                assert!(bank.game_owner(Output::Product(PID)).is_none());
                bank.end_games(&Default::default())
            })
        })?;
        assert_eq!(m.borrow().writes, [vec![0, 1, 1, 0, 0, 1, 1, 0, 0]]);
    }
    Ok(())
}

#[test]
fn static_rechecks_and_stop_do_not_hide_or_reverse_external_edits() -> Result<()> {
    Scope::Device(unit()).run(|| {
        for recheck in [false, true] {
            let m = mouse();
            let mut l = link(&m);
            let mut game = Playback::open(&mut l)?;
            let colors = paint(1, 2);
            let start = Instant::now();
            game.show(&mut l, &colors.frame, start)?;
            m.borrow_mut().effects[1][8] = 99;
            let mut changed = Value::Effect(1, [2, 0, 99]);
            let control = edits(&inspect(&m))[1].control;
            game.original(control, &mut changed);
            assert_eq!(changed, Value::Effect(1, [2, 0, 99]));
            if recheck {
                let later = start + Duration::from_secs(2);
                assert!(game.show(&mut l, &colors.frame, later).is_err());
                // Even a matching readback later cannot revive the receipt.
                m.borrow_mut().effects[1][8] = 0;
                game.stop(&mut l)?;
            } else {
                assert!(game.stop(&mut l).is_err());
            }
            assert_eq!(m.borrow().writes.len(), 2);
        }
        Ok(())
    })
}

#[test]
fn neither_a_missing_reply_nor_a_peer_mutation_allows_an_unverified_retry() -> Result<()> {
    Scope::Device(unit()).run(|| {
        for ignored in [false, true] {
            let m = mouse();
            m.borrow_mut().ignore = ignored;
            m.borrow_mut().lost_ack = true;
            m.borrow_mut().change_other = !ignored;
            let mut bank = scenes::Bank::default();
            bank.begin_discrete(PID, link(&m), &paint(1, 2))?;
            assert!(bank.tick().is_err());
            bank.end_games(&Default::default())?;
            assert_eq!(m.borrow().writes.len(), 1);
        }
        Ok(())
    })
}

#[test]
fn revoked_permission_or_a_new_arrival_also_blocks_cleanup() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    Scope::Device(unit()).run(|| {
        for action in 0..3 {
            let m = mouse();
            let policy = scenes::DeviceLighting::default();
            let blocked = Arc::new(AtomicBool::new(false));
            scenes::with_management(&blocked, || {
                scenes::with_device_lighting(policy.clone(), || -> Result<()> {
                    scenes::device_lighting_routes([(PID, unit())].into());
                    let mut bank = scenes::Bank::default();
                    bank.begin_discrete(PID, link(&m), &paint(1, 2))?;
                    bank.tick()?;
                    let reports = m.borrow().reports;
                    match action {
                        0 => blocked.store(true, Ordering::Release),
                        1 => {
                            policy.update(&[unit().folder()].into()).unwrap();
                        }
                        _ => scenes::device_lighting_routes(
                            [(PID, Unit::new(PID, b"elite", 2))].into(),
                        ),
                    }
                    assert_eq!(bank.end_games(&Default::default()).is_err(), action == 2);
                    assert_eq!(m.borrow().reports, reports);
                    assert_eq!(m.borrow().writes.len(), 2);
                    Ok(())
                })
            })?;
        }
        Ok(())
    })
}

use super::*;
use crate::chroma::{Kind as Canvas, Paint, fixture};
use serde_json::json;

fn paint() -> Paint {
    fixture(
        Canvas::Headset,
        json!({
            "effect":"CHROMA_CUSTOM","param":[0x332211,0x665544,0,0x998877,0xccbbaa]
        }),
    )
}

fn output() -> Output {
    Output::Product(PRODUCTS[&HUB].model)
}

fn standalone(h: &Rc<RefCell<Hub>>) -> Result<Bank> {
    let routes = radio::Routes::new();
    let panel = probe(&mut link(h), &routes)?;
    let (program, group) = game::initial(HUB);
    let mut p = Player::prepare(link(h), &routes, &panel, &group, program, None)?;
    p.attach_game(&panel, &paint())?;
    let mut bank = Bank::default();
    bank.players.insert(output(), p);
    Ok(bank)
}

fn age(bank: &mut Bank, ms: u64) {
    let p = bank.players.get_mut(&output()).unwrap();
    p.kraken.as_mut().unwrap().last.as_mut().unwrap().0 -= Duration::from_millis(ms);
}

#[test]
fn hub_only_games_map_the_sdk_row_without_changing_brightness_or_ui_effect() -> Result<()> {
    assert_eq!(output(), Output::Product(0x0567));
    assert_eq!(Canvas::for_product(&PRODUCTS[&HUB]), Canvas::Headset);
    assert!(game_candidate(HUB));
    for pid in [0x0567, 0x0572] {
        assert!(!game_candidate(pid));
    }
    let h = hub();
    let mut bank = standalone(&h)?;
    assert_eq!(bank.game_owner(output()), Some(1));
    assert!(bank.tokens().next().is_none());
    assert!(h.borrow().writes.is_empty());
    bank.tick()?;
    let writes = std::mem::take(&mut h.borrow_mut().writes);
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0], [1, 0, 4, DRIVER]);
    assert_eq!(writes[1], [1, 15, 2, CUSTOM]);
    assert_eq!(writes[2][..8], [32, 15, 3, 0, 0, 0, 0, 8]);
    let a = [0x11, 0x22, 0x33];
    let b = [0x44, 0x55, 0x66];
    let d = [0x77, 0x88, 0x99];
    let e = [0xaa, 0xbb, 0xcc];
    assert_eq!(
        writes[2][8..],
        [a, a, b, [0; 3], [0; 3], d, e, e, a].concat()
    );
    age(&mut bank, 101);
    bank.tick()?;
    assert!(h.borrow().writes.is_empty());
    age(&mut bank, 5000);
    bank.tick()?;
    assert_eq!(
        std::mem::take(&mut h.borrow_mut().writes),
        [writes[2].clone()]
    );
    let mut black = fixture(Canvas::Headset, json!({"effect":"CHROMA_NONE"}));
    black.owner = 4;
    bank.game(HUB, &black, false, &radio::Routes::new())?;
    assert_eq!(bank.game_owner(output()), Some(4));
    bank.tick()?;
    assert!(h.borrow().writes.is_empty());
    age(&mut bank, 101);
    bank.tick()?;
    assert_eq!(std::mem::take(&mut h.borrow_mut().writes)[0][8..], [0; 27]);
    bank.end_games(&Default::default())?;
    assert!(bank.players.is_empty());
    assert_eq!(h.borrow().writes, [vec![1, 15, 2, 3], vec![1, 0, 4, 0]]);
    assert_eq!(h.borrow().level, 140);
    Ok(())
}

#[test]
fn releasing_a_game_resumes_studio_and_keeps_the_original_restore_point() -> Result<()> {
    let h = hub();
    let mut bank = Bank::default();
    bank.players.insert(output(), player(&h, None)?);
    bank.tick()?;
    let studio = std::mem::take(&mut h.borrow_mut().writes).pop().unwrap();
    age(&mut bank, 101);
    bank.game(HUB, &paint(), true, &radio::Routes::new())?;
    bank.tick()?;
    assert_eq!(bank.tokens().next(), Some((output(), 1)));
    let rows = std::mem::take(&mut h.borrow_mut().writes);
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0], studio);
    bank.end_games(&Default::default())?;
    assert_eq!(std::mem::take(&mut h.borrow_mut().writes), [studio]);
    assert!(bank.game_owner(output()).is_none());
    bank.stop(None, None, Some(HUB))?;
    assert_eq!(h.borrow().writes, [vec![1, 15, 2, 3], vec![1, 0, 4, 0]]);
    let h = hub();
    standalone(&h)?.end_games(&Default::default())?;
    assert!(h.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn never_claim_a_dark_hub_or_a_disabled_studio_zone() -> Result<()> {
    for (level, effect) in [(0, 3), (120, 0), (120, CUSTOM)] {
        let h = hub();
        h.borrow_mut().level = level;
        h.borrow_mut().effect = effect;
        assert!(standalone(&h).is_err());
        assert!(h.borrow().writes.is_empty());
    }
    for off in 0..4 {
        let h = hub();
        let mut p = player(&h, None)?;
        match off {
            0 => p.scale = 0,
            1 => {
                p.program = Program::Preset(Light {
                    disabled: true,
                    ..Default::default()
                })
            }
            2 => {
                p.program = Program::Layers(crate::studio::Timeline {
                    level: 0,
                    ..Default::default()
                })
            }
            _ => h.borrow_mut().level = 0,
        }
        let mut bank = Bank::default();
        bank.players.insert(output(), p);
        assert!(
            bank.game(HUB, &paint(), true, &radio::Routes::new())
                .is_err()
        );
        assert!(bank.game_owner(output()).is_none());
        assert!(h.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn stale_routes_wrong_canvases_and_revoked_permissions_do_not_write() -> Result<()> {
    let h = hub();
    let a = Unit::new(HUB, b"simulated", 1);
    let b = Unit::new(HUB, b"simulated", 2);
    let mut bank = Scope::Device(a).run(|| standalone(&h))?;
    let routes = radio::Routes::new();
    let changed = Scope::Device(b).run(|| bank.game(HUB, &paint(), false, &routes));
    assert!(changed.is_err());
    let wrong = fixture(Canvas::Link, json!({"effect":"CHROMA_NONE"}));
    assert!(bank.game(HUB, &wrong, false, &routes).is_err());
    assert!(
        bank.game(HUB, &paint(), true, &[(HUB, 0x123)].into())
            .is_err()
    );
    let policy = DeviceLighting::default();
    policy.update(&[a.persistent().folder()].into());
    with_device_lighting(policy, || {
        device_lighting_routes([(HUB, a)].into());
        assert!(bank.game(HUB, &paint(), true, &routes).is_err());
        assert!(bank.tick().is_err());
    });
    assert!(bank.players.is_empty());
    assert!(h.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn never_overwrite_an_external_mode_or_effect_change_even_between_full_checks() -> Result<()> {
    for (mode, effect) in [(0, CUSTOM), (DRIVER, 12)] {
        let h = hub();
        let mut bank = standalone(&h)?;
        bank.tick()?;
        h.borrow_mut().writes.clear();
        h.borrow_mut().mode = mode;
        h.borrow_mut().effect = effect;
        let black = fixture(Canvas::Headset, json!({"effect":"CHROMA_NONE"}));
        bank.game(HUB, &black, false, &radio::Routes::new())?;
        age(&mut bank, 101);
        assert!(bank.tick().is_err());
        assert!(bank.players.is_empty());
        assert!(h.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn the_original_arrival_is_required_for_tick_and_release() -> Result<()> {
    let first = Unit::new(HUB, b"port", 1);
    let replug = Unit::new(HUB, b"port", 2);
    for release in [false, true] {
        for studio in [false, true] {
            with_device_lighting(Default::default(), || -> Result<()> {
                device_lighting_routes([(HUB, first)].into());
                let h = hub();
                let mut bank = Scope::Device(first).run(|| -> Result<Bank> {
                    if !studio {
                        return standalone(&h);
                    }
                    let mut b = Bank::default();
                    b.players.insert(output(), player(&h, None)?);
                    b.game(HUB, &paint(), true, &radio::Routes::new())?;
                    Ok(b)
                })?;
                bank.tick()?;
                h.borrow_mut().writes.clear();
                device_lighting_routes([(HUB, replug)].into());
                age(&mut bank, 6000);
                if release {
                    assert!(bank.end_games(&Default::default()).is_err());
                } else {
                    assert!(bank.tick().is_err());
                }
                assert!(bank.players.is_empty());
                assert!(h.borrow().writes.is_empty());
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn switching_off_mid_game_stops_rows_without_relighting_the_headset() -> Result<()> {
    let h = hub();
    let mut bank = standalone(&h)?;
    bank.tick()?;
    h.borrow_mut().writes.clear();
    h.borrow_mut().level = 0;
    age(&mut bank, 6000);
    assert!(bank.tick().is_err());
    assert!(bank.players.is_empty());
    assert_eq!(h.borrow().writes, [vec![1, 15, 2, 3], vec![1, 0, 4, 0]]);
    assert_eq!(h.borrow().level, 0);
    Ok(())
}

#[test]
fn external_changes_at_game_release_prevent_both_studio_redraw_and_rollback() -> Result<()> {
    for studio in [true, false] {
        let h = hub();
        let mut bank = if studio {
            let mut b = Bank::default();
            b.players.insert(output(), player(&h, None)?);
            b.game(HUB, &paint(), true, &radio::Routes::new())?;
            b
        } else {
            standalone(&h)?
        };
        bank.tick()?;
        h.borrow_mut().writes.clear();
        h.borrow_mut().effect = 1;
        assert!(bank.end_games(&Default::default()).is_err());
        assert!(bank.players.is_empty());
        assert!(h.borrow().writes.is_empty());
    }
    Ok(())
}

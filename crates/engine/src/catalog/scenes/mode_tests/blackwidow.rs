//! Some editions share a keyboard drawing but omit physical media LEDs.
//! Exercise the same USB link and complete row reports as the base product.
use super::*;

const ELITE: u16 = 0x0228;
const V3: u16 = 0x024e;

fn board(pid: u16, layout: u8, edition: u8) -> (Link, Rc<RefCell<State>>) {
    let (link, state) = device(pid, &[3]);
    state.borrow_mut().edition = layout;
    state.borrow_mut().variant = edition;
    state.borrow_mut().regions = vec![5, 1, 3, 6, 22];
    (link, state)
}

#[test]
fn reduced_media_preserves_key_selections_the_logo_and_the_restore_point() -> Result<()> {
    let routes = radio::Routes::new();
    for (pid, edition, layouts) in [
        (ELITE, 128, &[2, 5, 8, 9, 11][..]),
        (ELITE, 129, &[2, 4, 5, 8, 9, 10, 11, 15, 16, 17, 18]),
        (V3, 128, &[1]),
        (V3, 129, &[1, 7, 8, 9, 11, 12, 19]),
        (V3, 130, &[1]),
        (V3, 132, &[1]),
        (V3, 133, &[1]),
    ] {
        for &id in layouts {
            let (mut link, state) = board(pid, id, edition);
            let panel = Panel::capture(&mut link, &routes)?.0;
            assert_eq!(
                panel.lighting_map(),
                Some((id, true)),
                "{pid:04X}.{edition}.{id}"
            );
            assert!(panel.supports(&Program::Preset(Light::default())));
            let mut keys = vec![(0x515, 0x95), (0x60c, 0xab)];
            if pid == ELITE {
                keys.push((0x13, 19));
            } else if id == 12 {
                keys.push((0x401, 0x81));
            }
            let (program, group) = sampled_keys(pid, id, &keys);
            let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            player.frame()?;
            player.restore()?;
            let writes = &state.borrow().writes;
            assert_eq!(writes[0], [15, 2, 0, 0, 8, 0, 0, 0]);
            assert_eq!(writes[1], [15, 4, 0, 5, 89]);
            check_rows(&writes[2..8], 22, &keys);
            assert_eq!(
                &writes[8..],
                [
                    vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
                    vec![15, 4, 0, 5, 127]
                ]
            );
        }
    }
    Ok(())
}

#[test]
fn games_skip_unassigned_media_leds_only_on_the_matching_edition_and_layout() -> Result<()> {
    let paint = crate::chroma::fixture(
        crate::chroma::Kind::Keyboard,
        serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
    );
    let routes = radio::Routes::new();
    for (pid, layout, edition, media) in [
        (ELITE, 2, 0, [true, true, true]),
        (ELITE, 2, 128, [false, true, false]),
        (ELITE, 4, 128, [true, true, true]),
        (ELITE, 4, 129, [false, true, false]),
        (V3, 1, 0, [false, true, true]),
        (V3, 1, 129, [false, false, false]),
        (V3, 1, 134, [false, true, true]),
        (V3, 6, 130, [false, true, true]),
        (V3, 12, 129, [false, false, false]),
    ] {
        let (mut link, state) = board(pid, layout, edition);
        let panel = Panel::capture(&mut link, &routes)?.0;
        let (program, group) = game::initial(pid);
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        player.attach_game(&panel, &paint)?;
        player.frame()?;
        player.restore()?;
        let writes = &state.borrow().writes;
        assert_eq!(writes.len(), 8);
        let row = &writes[1];
        assert_eq!(&row[..7], &[15, 3, 0, 0, 0, 0, 21]);
        let color = [0x56, 0x34, 0x12];
        for (i, lit) in media.into_iter().enumerate() {
            let at = 7 + (18 + i) * 3;
            assert_eq!(
                &row[at..at + 3],
                if lit { color } else { [0; 3] },
                "{pid:04X}.{edition}.{layout} column {}",
                i + 18
            );
        }
        assert_eq!(&writes[6][7 + 11 * 3..7 + 12 * 3], color);
        assert_eq!(writes[7], [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]);
    }
    Ok(())
}

#[test]
fn changed_media_edition_blocks_replacement_game_takeover_and_rollback() -> Result<()> {
    let routes = radio::Routes::new();
    let paint = crate::chroma::fixture(
        crate::chroma::Kind::Keyboard,
        serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
    );
    for (pid, id) in [(ELITE, 2), (V3, 1)] {
        for (original, other) in [(128, 0), (0, 128), (128, 129)] {
            let (mut link, state) = board(pid, id, original);
            let panel = Panel::capture(&mut link, &routes)?.0;
            let (program, group) = sampled_keys(pid, id, &[(0x515, 0x95)]);
            let mut p = Player::prepare(link, &routes, &panel, &group, program, None)?;
            p.frame()?;
            let count = state.borrow().writes.len();
            assert!(count >= 7);
            let frames = p.zones.iter().map(|(&id, z)| (id, z.last)).collect();
            p.check_previous(&panel, &p.key, &frames)?;
            let (mut link, _) = board(pid, id, other);
            let changed = Panel::capture(&mut link, &routes)?.0;
            assert_eq!(panel.lighting_map(), changed.lighting_map());
            assert!(p.check_previous(&changed, &p.key, &frames).is_err());
            assert!(p.attach_game(&changed, &paint).is_err());
            state.borrow_mut().variant = other;
            assert!(p.restore().is_err());
            assert_eq!(state.borrow().writes.len(), count);
        }
    }
    Ok(())
}

#[test]
fn game_release_keeps_the_edition_check_even_over_a_zone_effect() -> Result<()> {
    let routes = radio::Routes::new();
    let paint = crate::chroma::fixture(
        crate::chroma::Kind::Keyboard,
        serde_json::json!({"effect":"CHROMA_STATIC","param":{"color":0x123456}}),
    );
    for (pid, id) in [(ELITE, 2), (V3, 1)] {
        for native in [false, true] {
            for changed in [false, true] {
                let (mut link, state) = board(pid, id, 128);
                let panel = Panel::capture(&mut link, &routes)?.0;
                let (mut program, group) = sampled_keys(pid, id, &[(0x515, 0x95)]);
                if native {
                    program = Program::Preset(Light::default());
                }
                let mut p = Player::prepare(link, &routes, &panel, &group, program, None)?;
                p.frame()?;
                assert_eq!(p.stream.is_none(), native);
                p.attach_game(&panel, &paint)?;
                p.frame()?;
                let count = state.borrow().writes.len();
                assert!(count >= 7);
                let target = Output::Product(pid);
                let mut bank = Bank::default();
                bank.players.insert(target, p);
                if changed {
                    state.borrow_mut().variant = 129;
                    assert!(bank.end_games(&Default::default()).is_err());
                    assert!(bank.players.is_empty());
                    assert_eq!(state.borrow().writes.len(), count);
                } else {
                    bank.end_games(&Default::default())?;
                    let p = bank.players.remove(&target).unwrap();
                    assert!(p.game.is_none());
                    p.restore()?;
                    assert!(state.borrow().writes.len() > count);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn reduced_maps_recheck_the_route_edition_and_live_custom_mode() -> Result<()> {
    let routes = radio::Routes::new();
    for (pid, id) in [(ELITE, 2), (V3, 1)] {
        assert!(!matrix::supports_edition(0x024f, pid, id, 128));
        for change in 0..7 {
            let (mut link, state) = board(pid, id, 128);
            let panel = Panel::capture(&mut link, &routes)?.0;
            let (program, group) = sampled_keys(pid, id, &[(0x515, 0x95)]);
            let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            {
                let mut s = state.borrow_mut();
                match change {
                    0 => s.variant = 0,
                    1 => s.variant = 129,
                    2 => s.frames = false,
                    3 => s.paired = true,
                    4 => s.regions[4] = 21,
                    5 => s.regions.extend([4, 1, 3, 1, 1]),
                    _ => s.identity += 1,
                }
            }
            assert!(player.frame().is_err(), "{pid:04X} {change}");
            assert!(state.borrow().writes.is_empty());
        }
        let (mut link, state) = board(pid, id, 128);
        let panel = Panel::capture(&mut link, &routes)?.0;
        let (program, group) = sampled_keys(pid, id, &[(0x515, 0x95)]);
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        state.borrow_mut().drop_row = Some(1);
        assert!(player.frame().is_err());
        player.restore()?;
        let writes = &state.borrow().writes;
        assert_eq!(writes.len(), 6);
        assert_eq!(&writes[3][..7], &[15, 3, 0, 0, 1, 0, 21]);
        assert_eq!(writes[4], [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]);
        assert_eq!(writes[5], [15, 4, 0, 5, 127]);
    }
    Ok(())
}

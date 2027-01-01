//! Simulated protocol 2.5 mode, slot and identity replies around a live
//! Chroma zone. The parameter values are synthetic, not firmware defaults.
use super::*;
use crate::{catalog::tests::fake, link::Transport};
use std::{cell::RefCell, rc::Rc};

mod blackwidow;
mod power;
mod wrist;

pub(super) struct State {
    pub(super) mode: Vec<u8>,
    // Get Edition Information carries the regional layout first,
    // followed by the product variant and then the firmware ID.
    edition: u8,
    variant: u8,
    pub(super) regions: Vec<u8>,
    frames: bool,
    pub(super) custom_echo: Option<Vec<u8>>,
    paired: bool,
    drop_row: Option<u8>,
    slot: u8,
    pub(super) identity: u8,
    reject_default_name: bool,
    lose_ack: bool,
    pub(super) set_status: Option<(u8, u8)>,
    pub(super) fail_lighting: Option<(u8, u8)>,
    pub(super) replace_profile: Option<(u8, u8)>,
    pub(super) writes: Vec<Vec<u8>>,
}
struct Device {
    lights: Link,
    state: Rc<RefCell<State>>,
    request: [u8; 90],
}
impl Transport for Device {
    fn paired_receiver(&self) -> Option<(u16, bool)> {
        self.state.borrow().paired.then_some((0x00a4, false))
    }
    fn send(&mut self, b: &[u8; 90]) -> Result<()> {
        self.request = *b;
        if b[6] == 15 {
            let mut state = self.state.borrow_mut();
            if let Some((op, left)) = &mut state.replace_profile
                && b[7] == *op
                && *left > 0
            {
                *left -= 1;
                if *left == 0 {
                    state.identity += 1;
                }
            }
        }
        if b[6] == 15
            && let Some((op, remaining)) = &mut self.state.borrow_mut().fail_lighting
            && b[7] == *op
            && *remaining > 0
        {
            *remaining -= 1;
            ensure!(*remaining != 0, "Simulated interrupted lighting report");
        }
        let tx = match self.lights.pid {
            0x290 | 0x296 | 0x2d5 | 0x2f5 => 0x80,
            0xa4 => 0xff,
            0xa7 => 0x1f,
            _ => 0,
        };
        match (b[6], b[7]) {
            (0, 0x84) => {
                assert_eq!(b[1], tx);
                assert_eq!(&b[5..10], &[2, 0, 0x84, 0, 0]);
            }
            (5, 0x84 | 0x88) => assert_eq!(b[1], tx),
            (0, 0x86) | (15, _) => {
                let lighting_tx = if self.lights.pid == 0x21e {
                    0x3f
                } else {
                    0x1f | tx
                };
                assert_eq!(b[1], lighting_tx);
                // Row transfers are write-only, unlike quick effects.
                if b[7] != 3 {
                    self.lights.io.send(b)?;
                }
                if b[7] < 128 {
                    assert_eq!(b[8], 0);
                    let mut state = self.state.borrow_mut();
                    state.writes.push(b[6..8 + b[5] as usize].to_vec());
                    ensure!(
                        b[7] != 3 || state.drop_row != Some(b[10]),
                        "Dropped RGB row"
                    );
                    ensure!(!std::mem::take(&mut state.lose_ack), "Lost acknowledgment");
                }
            }
            _ => panic!("Unexpected command {:?}", &b[6..8]),
        }
        Ok(())
    }
    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut b = self.request;
        // Leave the matching value in the simulator, as if a competing
        // editor selected it just as our own SET was refused.
        if let Some((op, status)) = self.state.borrow().set_status
            && b[6..8] == [15, op]
        {
            b[0] = status;
            return Ok(b);
        }
        let s = self.state.borrow();
        let zone = if self.lights.pid == 0xa4 { 10 } else { 5 };
        let data = match (b[6], b[7]) {
            (0, 0x84) => s.mode.clone(),
            (5, 0x84) => vec![s.slot],
            (5, 0x88) => {
                let mut header = b[8..8 + usize::from(b[5])].to_vec();
                if header[2] == 0 {
                    header[5] = s.identity;
                }
                header
            }
            (0, 0x86) => vec![s.edition, s.variant, 0],
            (15, 0x80) => s.regions.clone(),
            (15, 0x81) if !s.frames => vec![zone, 0, 1, 3, 5],
            (15, 0x81) => vec![zone, 0, 1, 3, 5, 8],
            (15, 0x82)
                if s.writes
                    .iter()
                    .rev()
                    .find(|w| w[1] == 2)
                    .is_some_and(|w| w == &[15, 2, 0, 0, 8, 0, 0, 0]) =>
            {
                s.custom_echo.clone().unwrap_or_else(|| {
                    if matches!(self.lights.pid, 0x022a | 0x022b) {
                        vec![0, 5, 8]
                    } else {
                        vec![0, zone, 8, 0, 0, 0]
                    }
                })
            }
            // BlackWidow V4 Pro startup reports, through the first edit of
            // each register. Subsequent reads go back to the mock device.
            (15, 0x82) if self.lights.pid == 0x028d && !s.writes.iter().any(|v| v[1] == 2) => {
                vec![0, 5, 3, 0, 0, 1, 255, 0, 0]
            }
            (15, 0x84) if self.lights.pid == 0x028d && !s.writes.iter().any(|v| v[1] == 4) => {
                vec![0, 5, 102]
            }
            _ => return self.lights.io.recv(),
        };
        b[0] = if s.reject_default_name && b[6..11] == [5, 0x88, 1, 0, 0] {
            3
        } else {
            2
        };
        b[5] = data.len() as u8;
        b[8..8 + data.len()].copy_from_slice(&data);
        b[88] = b[2..88].iter().fold(0, |a, v| a ^ v);
        Ok(b)
    }
}
pub(super) fn device(pid: u16, mode: &[u8]) -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(State {
        mode: mode.to_vec(),
        edition: 1,
        variant: 0,
        regions: vec![if pid == 0xa4 { 10 } else { 5 }, 1, 3, 22, 6],
        frames: true,
        custom_echo: None,
        paired: false,
        drop_row: None,
        slot: 1,
        identity: 7,
        reject_default_name: false,
        lose_ack: false,
        set_status: None,
        fail_lighting: None,
        replace_profile: None,
        writes: Vec::new(),
    }));
    let io = Box::new(Device {
        lights: fake(pid),
        state: state.clone(),
        request: [0; 90],
    });
    (Link { pid, io }, state)
}

fn deathstalker(mode: &[u8]) -> Result<(Player, Rc<RefCell<State>>)> {
    let (mut l, state) = device(0x295, mode);
    let routes = radio::Routes::new();
    let (panel, _, _) = Panel::capture(&mut l, &routes)?;
    assert_eq!(panel.lighting_map(), Some((1, true)));
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    let player = Player::prepare(
        l,
        &routes,
        &panel,
        &group,
        Program::Preset(Light::default()),
        None,
    )?;
    assert!(state.borrow().writes.is_empty());
    Ok((player, state))
}

#[test]
fn deathstalker_studio_keeps_the_parameter_and_restores_only_live_lighting() -> Result<()> {
    for mode in [&[0, 1][..], &[0], &[3]] {
        let (mut player, state) = deathstalker(mode)?;
        state.borrow_mut().lose_ack = true;
        player.frame()?;
        player.restore()?;
        assert_eq!(
            state.borrow().writes,
            [
                vec![15, 2, 0, 5, 3, 0, 0, 0],
                vec![15, 4, 0, 5, 84],
                vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
                vec![15, 4, 0, 5, 127],
            ]
        );
    }
    Ok(())
}

#[test]
fn a_rejected_zone_edit_does_not_own_a_matching_effect_or_brightness() -> Result<()> {
    for op in [2, 4] {
        let (mut player, state) = deathstalker(&[0])?;
        state.borrow_mut().set_status = Some((op, 5));
        let error = player.frame().unwrap_err();
        assert!(error.is::<crate::link::DeviceStatus>());
        let zone = &player.zones[&5];
        assert_eq!(zone.last.level, zone.saved.level);
        assert_eq!(zone.last.color == zone.saved.color, op == 2);
        // A refused brightness SET leaves the previous effect change
        // owned, but the new external level prevents a safe restore.
        assert_eq!(player.restore().is_err(), op == 4);
        let mut expected = vec![vec![15, 2, 0, 5, 3, 0, 0, 0]];
        if op == 4 {
            expected.push(vec![15, 4, 0, 5, 84]);
        }
        assert_eq!(state.borrow().writes, expected);
    }
    Ok(())
}

#[test]
fn chroma_studio_probe_rejects_a_replaced_profile_without_writes() -> Result<()> {
    let (player, state) = deathstalker(&[0])?;
    let pid = player.link.pid;
    let mut bank = Bank::default();
    bank.players.insert(Output::Product(pid), player);
    let routes = radio::Routes::new();
    assert_eq!(bank.probe(pid, &routes)?.lighting_map(), Some((1, true)));
    state.borrow_mut().identity += 1;
    assert!(bank.probe(pid, &routes).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn studio_preflight_rejects_a_reused_slot_between_discovery_and_play() -> Result<()> {
    let (mut link, state) = device(0x0298, &[3]);
    state.borrow_mut().regions = vec![5, 0x19, 3, 6, 22];
    let routes = radio::Routes::new();
    let panel = Panel::capture(&mut link, &routes)?.0;
    assert_eq!(panel.slot().unwrap().id, 1);
    assert_eq!(panel.lighting_map(), Some((1, true)));
    state.borrow_mut().identity += 1;
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    let program = Program::Layers(Default::default());
    assert!(Player::prepare(link, &routes, &panel, &group, program, None).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn changing_only_the_parameter_blocks_further_frames_and_restore() -> Result<()> {
    let (mut player, state) = deathstalker(&[0, 1])?;
    player.frame()?;
    assert_eq!(state.borrow().writes.len(), 2);
    state.borrow_mut().mode = vec![0, 0];
    assert!(player.frame().is_err());
    assert!(player.restore().is_err());
    assert_eq!(state.borrow().writes.len(), 2);
    Ok(())
}

#[test]
fn deathstalker_reactive_uses_the_advertised_preset_and_restores_both_values() -> Result<()> {
    use crate::studio::{Layer, Timeline};
    let (mut l, state) = device(0x295, &[0, 1]);
    let routes = radio::Routes::new();
    let (panel, _, _) = Panel::capture(&mut l, &routes)?;
    let group = Group {
        pid: 0,
        slot: 0,
        token: 2,
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    let program = Program::Layers(Timeline {
        layers: vec![Layer::new(Kind::Reactive, 4000)],
        level: 10,
        ..Default::default()
    });
    let p = Player::prepare(l, &routes, &panel, &group, program, None)?;
    assert!(p.stream.is_none());
    let mut bank = Bank::default();
    bank.players.insert(Output::Product(0x295), p);
    assert!(!bank.animated());
    assert_eq!(bank.sample_keys(), None);
    assert!(state.borrow().writes.is_empty());
    bank.tick()?;
    bank.tick()?;
    bank.stop(Some(group.token), None, None)?;
    assert_eq!(
        state.borrow().writes,
        [
            vec![15, 2, 0, 5, 5, 0, 2, 1, 0, 255, 0],
            vec![15, 4, 0, 5, 26],
            vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
            vec![15, 4, 0, 5, 127],
        ]
    );
    Ok(())
}

#[test]
fn lighting_checks_the_whole_mode_without_authorizing_mode_changes() -> Result<()> {
    for pid in [0x295, 0x290, 0x292, 0x296, 0x298, 0x2b4, 0x2eb, 0xa7] {
        let (mut l, state) = device(pid, &[3, 7]);
        let key = Profile::current(&mut l)?;
        key.check(&mut l, false)?;
        assert!(onboard::active_key(&mut l, 1).is_err());
        assert!(onboard::inspect(&mut l).is_err());
        for mode in [[3, 0], [3, 8], [0, 7]] {
            state.borrow_mut().mode = mode.to_vec();
            assert!(key.check(&mut l, false).is_err());
            assert!(key.check(&mut l, true).is_err());
        }
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn blackwidow_short_mode_is_checked_for_every_lighting_session() -> Result<()> {
    for mode in [0, 3] {
        let (mut l, state) = device(0x028d, &[mode]);
        let key = Profile::current(&mut l)?;
        key.check(&mut l, true)?;
        for invalid in [
            vec![],
            vec![1],
            vec![2],
            vec![5],
            vec![255],
            vec![mode, 0, 0],
        ] {
            state.borrow_mut().mode = invalid;
            assert!(Profile::current(&mut l).is_err());
            assert!(key.check(&mut l, false).is_err());
        }
        for changed in [vec![3 - mode], vec![mode, 0], vec![mode, 7]] {
            state.borrow_mut().mode = changed;
            assert!(key.check(&mut l, true).is_err());
            assert!(key.check(&mut l, false).is_err());
        }
        assert!(onboard::driver_mode(&mut l, 0).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn single_byte_keyboard_modes_allow_lighting_and_stay_bound_to_the_full_reply() -> Result<()> {
    for pid in [0x026b, 0x026c, 0x0228, 0x0295] {
        let (mut link, state) = device(pid, &[3]);
        let (_, panel, _) = Panel::capture(&mut link, &Default::default())?;
        panel.check(&mut link, true)?;
        assert!(onboard::driver_mode(&mut link, 0).is_err());
        state.borrow_mut().mode = vec![3, 0];
        assert!(panel.check(&mut link, true).is_err());
        state.borrow_mut().mode = vec![2];
        assert!(Profile::current(&mut link).is_err());
        assert!(state.borrow().writes.is_empty());
    }
    let (mut link, _) = device(0xa7, &[0]);
    assert!(Profile::current(&mut link).is_err());
    Ok(())
}

#[test]
fn keyboard_row_first_reports_match_only_the_connected_frame_layout() -> Result<()> {
    for (pid, size) in [
        (0x26c, [6, 22]),
        (0x228, [6, 22]),
        (0x26b, [6, 17]),
        (0x2b0, [5, 15]),
    ] {
        let (mut link, state) = device(pid, &[3]);
        state.borrow_mut().regions[3..].copy_from_slice(&size);
        let (panel, _, _) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(panel.lighting_map(), Some((1, true)), "{pid:04X}");
        state.borrow_mut().regions[4] -= 1;
        let (other, _, _) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(other.lighting_map(), Some((1, false)));
        assert_eq!(
            other.frame_check(),
            Err(FrameIssue::Dimensions([size[0], size[1] - 1]))
        );
        state.borrow_mut().regions[4] += 1;
        state.borrow_mut().frames = false;
        let (zones, _, _) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(zones.lighting_map(), Some((1, false)));
        assert_eq!(zones.frame_check(), Err(FrameIssue::NoCustomFrame));
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn regional_keyboards_reuse_only_matching_led_and_input_maps() -> Result<()> {
    use crate::studio::layout;
    // Additional per-edition LED tables in DeviceManifest_{599,614,647}_0.
    // Compare the complete LED and input maps, not just the dimensions.
    for (pid, size, canonical, editions) in [
        (0x257, [5, 15], 3, &[15][..]),
        (0x266, [8, 23], 15, &[13, 14, 17, 18]),
        (0x287, [8, 24], 1, &[5]),
        (0x287, [8, 24], 7, &[16, 17]),
    ] {
        let (mut link, state) = device(pid, &[0, 0]);
        state.borrow_mut().regions[3..].copy_from_slice(&size);
        for &edition in editions {
            state.borrow_mut().edition = edition;
            let (panel, _, _) = Panel::capture(&mut link, &Default::default())?;
            assert_eq!(panel.lighting_map(), Some((edition, true)));
            assert!(layout::same_frame_map(pid, edition, canonical));
        }
        assert!(state.borrow().writes.is_empty());
    }
    // The source for 0266.2 refers to visual rows outside its own grid.
    assert!(layout::find(0x266, 2).is_none());
    Ok(())
}

fn keyboard_map(pid: u16, id: u8, variant: u8) -> Result<Option<(u8, bool)>> {
    let (mut link, state) = device(pid, &[0, 0]);
    let map = crate::studio::layout::find(PRODUCTS[&pid].model, id).unwrap();
    state.borrow_mut().regions[3..].copy_from_slice(&[map.rows, map.cols]);
    state.borrow_mut().edition = id;
    state.borrow_mut().variant = variant;
    let panel = Panel::capture(&mut link, &Default::default())?.0;
    assert!(panel.supports(&Program::Preset(Light::default())));
    assert!(state.borrow().writes.is_empty());
    Ok(panel.lighting_map())
}

#[test]
fn edition_specific_layouts_require_the_exact_product_and_variant() -> Result<()> {
    for (pid, variant, same, ids) in [
        (0x257, 129, 3, &[18][..]),
        (0x293, 128, 3, &[16, 17, 18]),
        (0x296, 128, 1, &[5]),
        (0x296, 130, 1, &[5]),
        (0x298, 128, 1, &[5]),
        (0x2b1, 128, 1, &[2]),
        (0x2b1, 128, 4, &[10, 16, 18]),
    ] {
        for &id in ids {
            assert!(crate::studio::layout::same_frame_map(
                PRODUCTS[&pid].model,
                id,
                same
            ));
            assert_eq!(keyboard_map(pid, id, variant)?, Some((id, true)));
            for other in [0, 255] {
                assert_eq!(keyboard_map(pid, id, other)?, None);
            }
        }
    }
    assert_eq!(keyboard_map(0x298, 5, 130)?, None);
    assert_eq!(keyboard_map(0x257, 18, 128)?, None);
    Ok(())
}

fn sampled_keys(pid: u16, saved: u8, keys: &[(u16, usize)]) -> (Program, Group) {
    use crate::studio::{Layer, Timeline, layout};
    let layers = keys
        .iter()
        .enumerate()
        .map(|(i, &(id, _))| {
            let mut layer = Layer::new(Kind::Static, 4000);
            layer.target = Some(Output::Product(pid));
            layer.pixels = Some(layout::Selection {
                layout: saved,
                cells: [id].into(),
            });
            layer.stops.insert(0, [20 + i as u8, 37, 91]);
            layer
        })
        .collect();
    let program = Program::Layers(Timeline {
        layers,
        level: 35,
        ..Default::default()
    });
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        start: Instant::now(),
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
    };

    (program, group)
}

fn check_rows(rows: &[Vec<u8>], width: usize, keys: &[(u16, usize)]) {
    for (row, packet) in rows.iter().enumerate() {
        assert_eq!(&packet[..7], &[15, 3, 0, 0, row as u8, 0, width as u8 - 1]);
        assert_eq!(packet.len(), 7 + 3 * width);
        for (col, rgb) in packet[7..].chunks_exact(3).enumerate() {
            let color = keys
                .iter()
                .position(|&(_, addr)| addr == row * 32 + col)
                .map_or([0; 3], |i| [20 + i as u8, 37, 91]);
            assert_eq!(rgb, color);
        }
    }
}

#[test]
fn huntsman_tkl_reused_key_shapes_keep_their_own_positions_and_reports() -> Result<()> {
    use crate::studio::layout;
    const PID: u16 = 0x02e5;
    let routes = radio::Routes::new();
    // DeviceManifest_741_0. Right Shift is drawn as 40C on both ISO
    // diagrams, but layout 6 has the key and LED at 40D. The Japanese
    // extra key shares the drawing in 720_0 while moving from 30D to 30E.
    assert!(!layout::same_frame_map(PID, 6, 4));
    for (id, source, key, old, usage, wire) in [
        (6, (PID, 4), 0x40d, 0x40c, 0xe5, 0x8d),
        (12, (0x02d0, 12), 0x30e, 0x30d, 0x31, 0x6d),
    ] {
        let map = layout::find(PID, id).unwrap();
        let reference = layout::find(source.0, source.1).unwrap();
        let shape = reference.visible().find(|c| c.id == old).unwrap();
        let cell = map.visible().find(|c| c.id == key).unwrap();
        assert_eq!(cell.bounds, shape.bounds);
        assert_eq!(cell.key, Some(usage));
        assert_eq!(cell.leds, [wire]);
        assert!(map.cells.iter().all(|c| c.id != old));
        let keys = [(key, usize::from(wire))];
        let (program, group) = sampled_keys(PID, id, &keys);
        let (mut link, state) = device(PID, &[3]);
        state.borrow_mut().edition = id;
        state.borrow_mut().regions = vec![5, 1, 3, 6, 22];
        let panel = Panel::capture(&mut link, &routes)?.0;
        assert_eq!(panel.lighting_map(), Some((id, true)));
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
                vec![15, 4, 0, 5, 127],
            ]
        );
    }
    Ok(())
}

#[test]
fn reclusa_iso_has_one_apostrophe_and_exactly_one_address_per_visible_key() -> Result<()> {
    use crate::studio::layout;
    // DeviceManifest_756_0 and _757_0 declare the same 5x16 physical
    // matrix. The three ISO selections share one address and scan map.
    let reference = layout::find(0x02e4, 3).unwrap();
    let keys = [
        (0, 0),
        (14, 14),
        (0x10d, 0x4d),
        (0x20a, 0x4a),
        (0x20b, 0x4b),
        (0x20d, 0x2d),
        (0x301, 0x61),
        (0x400, 0x80),
        (0x40f, 0x8f),
    ];
    let routes = radio::Routes::new();
    for id in [3, 4, 6] {
        let map = layout::find(0x02f4, id).unwrap();
        assert!(layout::same_frame_map(0x02f4, 3, id));
        assert_eq!(map.visible().count(), 68);
        assert_eq!(map.cells.len(), 68);
        let mut count = 0;
        for cell in map.visible() {
            assert!(!matches!(cell.id, 0xf | 0x20c));
            if cell.key.is_some() {
                let matched = reference
                    .visible()
                    .find(|other| other.key == cell.key)
                    .unwrap();
                assert_eq!(cell.leds, matched.leds);
                count += 1;
            }
        }
        assert_eq!(count, 67);
        let apostrophe = map.visible().find(|c| c.id == 0x20b).unwrap();
        assert_eq!(apostrophe.key, Some(52));
        assert_eq!(apostrophe.leds, [0x4b]);
        for pid in [0x02f4, 0x02f5] {
            let (program, group) = sampled_keys(0x02f4, id, &keys);
            let (mut link, state) = device(pid, &[3]);
            state.borrow_mut().edition = id;
            state.borrow_mut().regions = vec![5, 1, 3, 5, 16];
            let panel = Panel::capture(&mut link, &routes)?.0;
            assert_eq!(panel.lighting_map(), Some((id, true)));
            let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            player.frame()?;
            player.restore()?;
            let writes = &state.borrow().writes;
            assert_eq!(writes[0], [15, 2, 0, 0, 8, 0, 0, 0]);
            assert_eq!(writes[1], [15, 4, 0, 5, 89]);
            check_rows(&writes[2..7], 16, &keys);
            assert_eq!(
                &writes[7..],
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
fn reclusa_iso_rechecks_the_direct_cable_or_receiver_before_its_first_row() -> Result<()> {
    let routes = radio::Routes::new();
    for pid in [0x02f4, 0x02f5] {
        let start = || -> Result<_> {
            let (mut link, state) = device(pid, &[0, 0]);
            state.borrow_mut().edition = 4;
            state.borrow_mut().regions = vec![5, 1, 3, 16, 5];
            let panel = Panel::capture(&mut link, &routes)?.0;
            let (program, group) = sampled_keys(0x02f4, 3, &[(0x20b, 0x4b)]);
            let player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            Ok((player, state))
        };
        for change in 0..7 {
            let (mut player, state) = start()?;
            {
                let mut s = state.borrow_mut();
                match change {
                    0 => s.variant = 128,
                    1 => s.edition = 12,
                    2 => s.frames = false,
                    3 => s.paired = true,
                    4 => s.regions[4] = 6,
                    5 => s.regions.extend([4, 1, 3, 1, 1]),
                    _ => s.identity += 1,
                }
            }
            assert!(player.frame().is_err(), "{pid:04X} {change}");
            assert!(state.borrow().writes.is_empty());
        }
        let (mut player, state) = start()?;
        state.borrow_mut().drop_row = Some(2);
        assert!(player.frame().is_err());
        player.restore()?;
        let writes = &state.borrow().writes;
        assert_eq!(writes.len(), 7);
        assert_eq!(writes[4][..7], [15, 3, 0, 0, 2, 0, 15]);
        assert_eq!(writes[5], [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]);
        assert_eq!(writes[6], [15, 4, 0, 5, 127]);
    }
    assert!(!candidate(0x02f6));
    for id in [1, 3, 4, 6, 8, 9, 12] {
        assert!(!matrix::supports_edition(0x02f6, 0x02f4, id, 0));
        assert!(!matrix::supports_edition(0x02e4, 0x02f4, id, 0));
        assert!(!matrix::supports_edition(0x02f4, 0x02f4, id, 1));
    }
    Ok(())
}

#[test]
fn ornata_requires_an_independent_edition_and_preserves_each_corner() -> Result<()> {
    use crate::studio::layout;
    for (pid, saved, editions, top_right) in [
        (0x021e, 1, &[0, 128, 129][..], (0x12, 0x11)),
        (0x021e, 12, &[0], (0x12, 0x11)),
        (0x025d, 1, &[0, 128], (0x16, 0x15)),
    ] {
        let mut keys = vec![(1, 1), top_right, (0x501, 0xa1), (0x516, 0x95)];
        if saved == 12 {
            // The five JIS keys, punctuation and both rows of Enter.
            // The upper half has no second address at row 2, column 14.
            keys.extend([
                (0x10e, 0x15),
                (0x40d, 0x8d),
                (0x504, 0xa4),
                (0x50a, 0xa9),
                (0x50b, 0xaa),
                (0x20c, 0x4c),
                (0x20d, 0x4d),
                (0x30e, 0x6d),
                (0x30f, 0x6e),
            ]);
        }
        let (program, group) = sampled_keys(pid, saved, &keys);
        let routes = radio::Routes::new();
        for &variant in editions {
            let (mut link, state) = device(pid, &[0, 0]);
            state.borrow_mut().edition = saved;
            state.borrow_mut().variant = variant;
            state.borrow_mut().regions = vec![5, 1, 3, 22, 6];
            let panel = Panel::capture(&mut link, &routes)?.0;
            assert_eq!(panel.lighting_map(), Some((saved, true)));
            let mut player = Player::prepare(link, &routes, &panel, &group, program.clone(), None)?;
            player.frame()?;
            player.restore()?;
            let trace = state.borrow();
            check_rows(&trace.writes[..6], 22, &keys);
            assert_eq!(trace.writes[6], [15, 2, 0, 0, 8, 0, 0, 0]);
            assert_eq!(
                &trace.writes[trace.writes.len() - 2..],
                [
                    vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
                    vec![15, 4, 0, 5, 127]
                ]
            );
        }
        let other = if saved == 1 { 12 } else { 1 };
        for (id, variant) in [(1, 255), (3, 128), (12, 128), (12, 129), (other, 0)] {
            let (mut link, state) = device(pid, &[0, 0]);
            state.borrow_mut().edition = saved;
            let checked = Panel::capture(&mut link, &routes)?.0;
            state.borrow_mut().edition = id;
            state.borrow_mut().variant = variant;
            let current = Panel::capture(&mut link, &routes)?.0;
            let live = (pid == 0x021e && variant == 0).then_some((other, true));
            assert_eq!(current.lighting_map(), live);
            assert!(!current.supports(&program));
            assert!(current.supports(&Program::Preset(Light::default())));
            assert!(
                Player::prepare(link, &routes, &checked, &group, program.clone(), None).is_err()
            );
            assert!(state.borrow().writes.is_empty());
        }
    }
    for (model, id) in [(0x02e3, 1), (0x0574, 0)] {
        let drawing = layout::design::find(model, id).unwrap();
        assert!(drawing.preview_only() && drawing.cells.iter().all(|c| c.leds.is_empty()));
        for variant in [0, 128, 129, 131] {
            assert!(!matrix::supports_edition(model, model, id, variant));
            assert!(layout::find(model, id).is_none());
        }
    }
    Ok(())
}

#[test]
fn conflicting_led_or_input_maps_retain_only_quick_effects() -> Result<()> {
    for (pid, id, variant) in [
        (0x228, 2, 130),
        (0x228, 4, 130),
        (0x24e, 1, 131),
        (0x24e, 5, 129),
        (0x24e, 5, 134),
        (0x24e, 12, 130),
        (0x26c, 8, 128),
        (0x26c, 8, 129),
        (0x295, 16, 128),
        (0x2b0, 7, 128),
    ] {
        assert_eq!(keyboard_map(pid, id, 0)?, Some((id, true)));
        assert_eq!(keyboard_map(pid, id, variant)?, None);
        assert_eq!(keyboard_map(pid, id, 255)?, None);
    }
    for (pid, id, variant) in [
        (0x228, 1, 129),
        (0x228, 4, 128),
        (0x24e, 1, 134),
        (0x24e, 12, 134),
        (0x26c, 1, 129),
        (0x28d, 8, 128),
    ] {
        assert_eq!(keyboard_map(pid, id, variant)?, Some((id, true)));
    }
    // A matching layout number cannot carry a stream onto a different
    // product edition with fewer physical LEDs.
    let (mut player, state) = keyboard_player(0x24e, 6, 22, 0x62)?;
    state.borrow_mut().variant = 128;
    assert!(player.frame().is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn incomplete_or_foreign_keyboard_regions_cannot_authorize_frames() -> Result<()> {
    let (mut link, state) = device(0x26c, &[3]);
    for (regions, issue) in [
        (vec![5, 1, 3, 6, 0], FrameIssue::Dimensions([6, 0])),
        (vec![5, 1, 3, 0, 0], FrameIssue::Dimensions([0, 0])),
        (vec![5, 1, 1, 6, 22], FrameIssue::NotRgb),
        (
            vec![5, 1, 3, 6, 22, 0x72, 1, 3, 1, 1],
            FrameIssue::OtherRegions,
        ),
    ] {
        state.borrow_mut().regions = regions;
        let (panel, _, _) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(panel.frame_check(), Err(issue));
    }
    state.borrow_mut().edition = 99;
    let (panel, _, _) = Panel::capture(&mut link, &Default::default())?;
    assert_eq!(panel.frame_check(), Err(FrameIssue::UnknownLayout));
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn wired_tkl_and_tartarus_grid_reports_are_scoped_to_one_verified_backlight() {
    // The TKL capture advertises 22 columns over USB. Its receiver
    // must still report the actual 17-column layout.
    for (pid, tx, size, expected) in [
        (0x0298, 0x1f, [6, 22], true),
        (0x0298, 0x1f, [6, 17], true),
        (0x0298, 0x1f, [17, 6], true),
        (0x0298, 0x1f, [6, 21], false),
        (0x0298, 0x1f, [22, 6], false),
        (0x0296, 0x9f, [6, 22], false),
        (0x0296, 0x9f, [6, 17], true),
        (0x022b, 0x1f, [4, 6], true),
        (0x022b, 0x1f, [6, 4], true),
        (0x022b, 0x1f, [4, 0], false),
        (0x022b, 0x1f, [5, 6], false),
        (0x022b, 0x9f, [4, 6], false),
    ] {
        let (mut link, state) = device(pid, &[3]);
        let region = |id| Region::new(tx, id, 0x12b);
        let mut zones = BTreeMap::from([(5, region(5))]);
        state.borrow_mut().regions = vec![5, 0x19, 3, size[0], size[1]];
        let valid = |l: &mut Link, z: &BTreeMap<_, _>| matrix::probe(l, z).unwrap().frames.is_ok();
        assert_eq!(valid(&mut link, &zones), expected, "{pid:04X} {size:?}");
        if expected && pid != 0x0296 {
            state.borrow_mut().paired = true;
            assert!(!valid(&mut link, &zones));
            state.borrow_mut().paired = false;
            state.borrow_mut().regions[2] = 1;
            assert!(!valid(&mut link, &zones));
            state.borrow_mut().regions[2] = 3;
            state.borrow_mut().regions.extend([4, 1, 3, 1, 1]);
            zones.insert(4, region(4));
            assert!(!valid(&mut link, &zones));
            zones.remove(&5);
            state.borrow_mut().regions = vec![4, 0x19, 3, size[0], size[1]];
            assert!(!valid(&mut link, &zones));
        }
        assert!(state.borrow().writes.is_empty());
    }
}

#[test]
fn blackwidow_v4_tkl_accepts_its_wider_grid_by_cable_and_receiver() {
    for (pid, tx) in [(0x02d7, 0x1f), (0x02d5, 0x9f)] {
        for (size, expected) in [
            ([6, 22], true),
            ([6, 18], true),
            ([18, 6], true),
            ([22, 6], false),
            ([6, 21], false),
            ([7, 22], false),
        ] {
            let (mut link, state) = device(pid, &[3]);
            let zones = BTreeMap::from([(5, Region::new(tx, 5, 0x12b))]);
            state.borrow_mut().regions = vec![5, 1, 3, size[0], size[1]];
            assert_eq!(
                matrix::probe(&mut link, &zones).unwrap().frames.is_ok(),
                expected,
                "{pid:04X} {size:?}"
            );
            // A shared mouse dock has not been tested with the wider grid.
            state.borrow_mut().paired = true;
            assert_eq!(
                matrix::probe(&mut link, &zones).unwrap().frames.is_ok(),
                expected && size != [6, 22]
            );
            assert!(state.borrow().writes.is_empty());
        }
    }
}

#[test]
fn direct_keyboard_lighting_requires_a_matching_single_backlight() -> Result<()> {
    let usb = if cfg!(windows) { 2 } else { 1 };
    for (pid, rows, cols, interface, editions) in [
        (0x21e, 6, 22, usb, 18),
        (0x25d, 6, 22, 2, 16),
        (0x25e, 6, 22, usb, 15),
        (0x2e3, 5, 16, 2, 0),
        (0x2ea, 6, 18, 3, 9),
    ] {
        assert_eq!(PRODUCTS[&pid].interface, Some(interface));
        assert_eq!(crate::studio::layout::variants(pid).count(), editions);
        assert_eq!(
            crate::catalog::quick_lighting::StaticColor::capacity(pid),
            None
        );
        let (mut link, state) = device(pid, &[0, 0]);
        let tx = crate::catalog::keyboard_backlight(pid).unwrap().0;
        assert!(regions(&mut link, 0x9f).is_err());
        state.borrow_mut().paired = true;
        assert!(regions(&mut link, tx).is_err());
        state.borrow_mut().paired = false;
        for bad in [
            vec![5, 1, 3, rows, 0],
            vec![5, 1, 3, rows, cols + 1],
            vec![5, 1, 1, rows, cols],
            vec![4, 1, 3, rows, cols],
            vec![5, 1, 3, rows, cols, 4, 1, 3, 1, 1],
        ] {
            state.borrow_mut().regions = bad;
            assert!(Panel::capture(&mut link, &Default::default()).is_err());
        }
        state.borrow_mut().regions = vec![5, 1, 3, cols, rows];
        if pid == 0x2e3 {
            // The Reclusa X Mini reports a backlight but its nested LED
            // tables identify 02E4. Keep whole-zone effects only.
            let panel = Panel::capture(&mut link, &Default::default())?.0;
            assert!(panel.supports(&Program::Preset(Light::default())));
            assert_eq!(panel.lighting_map(), None);
            assert_eq!(panel.ambient_lights(), Some(0));
            let mut timeline = crate::studio::Timeline::default();
            timeline.layers[0].target = Some(Output::Product(pid));
            assert!(!timeline.layers[0].preview_only());
            timeline.layers[0].pixels = Some(crate::studio::layout::Selection {
                layout: 1,
                cells: [0, 0x40f].into(),
            });
            timeline.validate()?;
            assert!(timeline.layers[0].preview_only());
            let preview = Program::Layers(timeline);
            assert!(!panel.supports(&preview));
            assert!(matrix::Stream::create(&panel, &preview).is_err());
            let mut wrong = panel.clone();
            wrong.receiver = Some(0x00a4);
            assert_eq!(wrong.ambient_lights(), None);
            let mut wrong = panel.clone();
            wrong.zones.get_mut(&5).unwrap().tx = 0x9f;
            assert_eq!(wrong.ambient_lights(), None);
            let mut wrong = panel.clone();
            wrong.zones.get_mut(&5).unwrap().mask &= !2;
            assert_eq!(wrong.ambient_lights(), None);
            assert!(state.borrow().writes.is_empty());
            continue;
        }
        for (edition, map) in crate::studio::layout::variants(pid) {
            assert_eq!([map.rows, map.cols], [rows, cols]);
            state.borrow_mut().edition = edition;
            let panel = Panel::capture(&mut link, &Default::default())?.0;
            assert_eq!(panel.lighting_map(), Some((edition, true)));
        }
        if pid == 0x25d {
            // The V2 assigns one wire address to two selectable keys.
            state.borrow_mut().edition = 12;
            let panel = Panel::capture(&mut link, &Default::default())?.0;
            assert_eq!(panel.frame_check(), Err(FrameIssue::UnknownLayout));
            state.borrow_mut().edition = 1;
        }
        state.borrow_mut().frames = false;
        let panel = Panel::capture(&mut link, &Default::default())?.0;
        assert_eq!(panel.frame_check(), Err(FrameIssue::NoCustomFrame));
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn committed_restart_restores_the_huntsman_before_the_next_startup_probe() -> Result<()> {
    struct Shared(Rc<RefCell<Box<dyn Transport>>>);
    impl Transport for Shared {
        fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
            self.0.borrow_mut().send(packet)
        }
        fn recv(&mut self) -> Result<[u8; 90]> {
            self.0.borrow_mut().recv()
        }
    }
    for lost_ack in [false, true] {
        let pid = 0x026c;
        let routes = radio::Routes::new();
        let (mut player, state) = keyboard_player(pid, 6, 22, 0x61)?;
        player.frame()?;
        let io = Rc::new(RefCell::new(player.link.io));
        player.link.io = Box::new(Shared(io.clone()));
        let mut probe = Link {
            pid,
            io: Box::new(Shared(io)),
        };
        let before = state.borrow().writes.len();
        // No process-local receipt means an active or abandoned Custom
        // effect is indistinguishable from another controller.
        let error = Panel::capture(&mut probe, &routes).err().unwrap();
        assert!(
            error
                .to_string()
                .contains("Stop the other lighting controller")
        );
        assert_eq!(state.borrow().writes.len(), before);
        state.borrow_mut().lose_ack = lost_ack;
        let mut bank = Bank::default();
        bank.players.insert(Output::Product(pid), player);
        with_recovery_deadline(Instant::now() + Duration::from_secs(5), || {
            bank.stop(None, None, None)
        })?;
        let (panel, _, baseline) = Panel::capture(&mut probe, &routes)?;
        assert_eq!(panel.lighting_map(), Some((1, true)));
        assert_eq!(baseline[&5].color, Value::Effect(1, [0, 255, 0]));
        assert_eq!(baseline[&5].level, Value::Brightness(127));
        assert_eq!(
            &state.borrow().writes[before..],
            &[
                vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
                vec![15, 4, 0, 5, 127]
            ]
        );
    }
    Ok(())
}

#[test]
fn an_interrupted_stream_stays_untouched_until_an_explicit_static_recovery() -> Result<()> {
    for (pid, address) in [(0x026c, 0x61), (0x02d7, 0x62)] {
        assert!(reset_candidate(pid));
        let routes = radio::Routes::new();
        let (mut player, state) = keyboard_player(pid, 6, 22, address)?;
        player.frame()?;
        let mut link = player.link;
        let before = state.borrow().writes.len();
        for _ in 0..3 {
            assert_eq!(
                Panel::capture(&mut link, &routes)
                    .err()
                    .unwrap()
                    .to_string(),
                UNOWNED_CUSTOM
            );
        }
        assert!(
            with_recovery_deadline(Instant::now(), || reset_static_on(&mut link, &routes)).is_err()
        );
        assert_eq!(state.borrow().writes.len(), before);
        reset_static_on(&mut link, &routes)?;
        let (_, _, baseline) = Panel::capture(&mut link, &routes)?;
        assert_eq!(baseline[&5].color, Value::Effect(1, [255; 3]));
        assert_eq!(
            &state.borrow().writes[before..],
            &[vec![15, 2, 0, 5, 1, 0, 0, 1, 255, 255, 255]]
        );
    }
    Ok(())
}

#[test]
fn shutdown_release_refuses_changed_or_expired_keyboard_receipts() -> Result<()> {
    let pid = 0x026c;
    let unit = Unit::new(pid, b"selected", 1);
    for change in [
        "arrival",
        "controller",
        "geometry",
        "deadline",
        "slot",
        "identity",
        "disabled",
    ] {
        let policy = DeviceLighting::default();
        with_device_lighting(policy.clone(), || -> Result<()> {
            device_lighting_routes([(pid, unit)].into());
            let (mut player, state) =
                Scope::Device(unit).run(|| keyboard_player(pid, 6, 22, 0x61))?;
            player.frame()?;
            let before = state.borrow().writes.len();
            let mut deadline = Instant::now() + Duration::from_secs(5);
            match change {
                "arrival" => device_lighting_routes([(pid, Unit::new(pid, b"selected", 2))].into()),
                "controller" => {
                    state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 3, 4, 5])
                }
                "geometry" => state.borrow_mut().regions = vec![5, 1, 3, 1, 1],
                "slot" => state.borrow_mut().slot = 2,
                "identity" => state.borrow_mut().identity += 1,
                "deadline" => deadline = Instant::now(),
                "disabled" => {
                    policy.update(&[unit.folder()].into());
                }
                _ => unreachable!(),
            }
            let mut bank = Bank::default();
            bank.players.insert(Output::Product(pid), player);
            let result = with_recovery_deadline(deadline, || bank.stop(None, None, None));
            assert_eq!(state.borrow().writes.len(), before, "{change}");
            assert!(bank.players.is_empty());
            assert_eq!(result.is_ok(), change == "disabled", "{change}");
            Ok(())
        })?;
    }
    Ok(())
}

pub(super) fn keyboard_player(
    pid: u16,
    nrows: u8,
    cols: u8,
    address: u16,
) -> Result<(Player, Rc<RefCell<State>>)> {
    use crate::studio::{Layer, Timeline, layout};
    let (mut link, state) = device(pid, if pid == 0x2ea { &[0, 0] } else { &[3] });
    state.borrow_mut().regions = match pid {
        0x0298 => vec![5, 0x19, 3, 6, 22],
        0x022b => vec![5, 0x19, 3, 4, 6],
        _ => vec![5, 1, 3, nrows, cols],
    };
    let routes = radio::Routes::new();
    let panel = Panel::capture(&mut link, &routes)?.0;
    let id = u8::from(pid != 0x022b);
    assert_eq!(panel.lighting_map(), Some((id, true)));
    let model = PRODUCTS[&pid].model;
    let key = layout::find(model, id)
        .unwrap()
        .visible()
        .find(|c| c.key == Some(4))
        .unwrap();
    assert_eq!(key.leds, [address]);
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Product(model));
    layer.pixels = Some(layout::Selection {
        layout: id,
        cells: [key.id].into(),
    });
    layer.stops.insert(0, [12, 34, 56]);
    let program = Program::Layers(Timeline {
        layers: vec![layer],
        ..Default::default()
    });
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    Ok((
        Player::prepare(link, &routes, &panel, &group, program, None)?,
        state,
    ))
}

#[test]
fn staged_keyboard_frames_discard_partial_rows_and_restage_changes() -> Result<()> {
    for pid in [0x21e, 0x25d, 0x25e] {
        let (mut player, state) = keyboard_player(pid, 6, 22, 0x62)?;
        state.borrow_mut().drop_row = Some(2);
        assert!(player.frame().is_err());
        let writes = &state.borrow().writes;
        assert_eq!(writes.len(), 3);
        assert!(writes.iter().all(|w| w[1] == 3));

        let (mut player, state) = keyboard_player(pid, 6, 22, 0x62)?;
        player.frame()?;
        let first = state.borrow().writes.len();
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        t.layers[0].stops.insert(0, [1, 2, 3]);
        player.frame()?;
        let writes = &state.borrow().writes[first..];
        assert_eq!(writes.len(), 7);
        assert!(writes[..6].iter().all(|w| w[1] == 3));
        assert_eq!(&writes[3][13..16], &[1, 2, 3]);
        assert_eq!(writes[6], [15, 2, 0, 0, 8, 0, 0, 0]);
    }
    Ok(())
}

#[test]
fn keyboards_play_the_selected_us_key_at_the_verified_wire_address() -> Result<()> {
    for (pid, nrows, cols, address) in [
        (0x0298, 6, 17, 0x61),
        (0x022a, 6, 22, 0x62),
        (0x022b, 4, 6, 0x41),
        (0x26c, 6, 22, 0x61),
        (0x228, 6, 22, 0x62),
        (0x21e, 6, 22, 0x62),
        (0x25d, 6, 22, 0x62),
        (0x25e, 6, 22, 0x62),
        (0x2ea, 6, 18, 0x62),
        (0x2f4, 5, 16, 0x42),
        (0x2f5, 5, 16, 0x42),
    ] {
        let (mut player, state) = keyboard_player(pid, nrows, cols, address)?;
        state.borrow_mut().frames = false;
        assert!(player.frame().is_err());
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().frames = true;
        player.frame()?;
        player.restore()?;
        let writes = &state.borrow().writes;
        let activation = if matches!(pid, 0x21e | 0x25d | 0x25e) {
            usize::from(nrows)
        } else {
            0
        };
        assert_eq!(writes[activation], [15, 2, 0, 0, 8, 0, 0, 0]);
        let rows: Vec<_> = writes.iter().filter(|w| w[1] == 3).collect();
        assert_eq!(rows.len(), usize::from(nrows));
        for (row, packet) in rows.into_iter().enumerate() {
            assert_eq!(&packet[..7], &[15, 3, 0, 0, row as u8, 0, cols - 1]);
            assert_eq!(packet.len(), 7 + usize::from(cols) * 3);
            for (col, rgb) in packet[7..].chunks_exact(3).enumerate() {
                let selected = address == (32 * row + col) as u16;
                assert_eq!(rgb, if selected { [12, 34, 56] } else { [0; 3] });
            }
        }
        assert_eq!(
            writes[writes.len() - 2],
            [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
        );
        assert_eq!(writes.last().unwrap(), &[15, 4, 0, 5, 127]);
    }
    Ok(())
}

#[test]
fn a_compact_custom_echo_can_settle_a_timeout_but_not_a_rejected_activation() -> Result<()> {
    for status in [3, 4, 5] {
        let (mut player, state) = keyboard_player(0x022a, 6, 22, 0x62)?;
        state.borrow_mut().set_status = Some((2, status));
        let result = player.frame();
        state.borrow_mut().set_status = None;
        if status == 4 {
            result?;
            player.restore()?;
            let writes = &state.borrow().writes;
            assert_eq!(writes.iter().filter(|w| w[1] == 3).count(), 6);
            assert_eq!(writes.iter().filter(|w| w[1] == 2).count(), 2);
            assert_eq!(
                writes[writes.len() - 2],
                [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
            );
        } else {
            assert!(result.unwrap_err().is::<crate::link::DeviceStatus>());
            player.restore()?;
            assert_eq!(state.borrow().writes, [vec![15, 2, 0, 0, 8, 0, 0, 0]]);
        }
    }
    Ok(())
}

#[test]
fn tkl_and_tartarus_confirm_custom_before_rows_and_restore_after_a_dropped_row() -> Result<()> {
    for (pid, rows, cols, key) in [(0x0298, 6, 17, 0x61), (0x022b, 4, 6, 0x41)] {
        let (mut player, state) = keyboard_player(pid, rows, cols, key)?;
        state.borrow_mut().custom_echo = Some(vec![0, 5, 8, 1, 0, 0]);
        assert!(player.frame().is_err());
        player.restore()?;
        assert_eq!(state.borrow().writes, [vec![15, 2, 0, 0, 8, 0, 0, 0]]);

        let (mut player, state) = keyboard_player(pid, rows, cols, key)?;
        state.borrow_mut().lose_ack = true;
        state.borrow_mut().drop_row = Some(1);
        assert!(player.frame().is_err());
        player.restore()?;
        let writes = &state.borrow().writes;
        let sent: Vec<_> = writes.iter().filter(|w| w[1] == 3).map(|w| w[4]).collect();
        assert_eq!(sent, [0, 1]);
        assert_eq!(
            writes[writes.len() - 2],
            [15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
        );
        assert_eq!(writes.last().unwrap(), &[15, 4, 0, 5, 127]);
    }
    Ok(())
}

#[test]
fn tartarus_can_reinspect_its_own_short_custom_echo_but_never_adopt_another_stream() -> Result<()> {
    let (mut player, state) = keyboard_player(0x022b, 4, 6, 0x41)?;
    player.frame()?;
    let original = state.borrow().writes.clone();
    let mut bank = Bank::default();
    let output = Output::Product(0x022b);
    let routes = radio::Routes::new();
    assert!(Panel::capture(&mut player.link, &routes).is_err());
    bank.players.insert(output, player);
    let panel = bank.probe(0x022b, &routes)?;
    assert_eq!(panel.lighting_map(), Some((0, true)));
    assert_eq!(panel.slot(), None);
    assert_eq!(state.borrow().writes, original);
    bank.stop(None, Some(output), None)?;
    Ok(())
}

#[test]
fn live_key_frames_yield_on_disconnect_opt_out_or_another_controller() -> Result<()> {
    for (pid, rows, cols, key) in [(0x0298, 6, 17, 0x61), (0x022b, 4, 6, 0x41)] {
        for reason in ["disconnect", "opt-out", "controller"] {
            let (mut player, state) = keyboard_player(pid, rows, cols, key)?;
            player.frame()?;
            player.verified -= Duration::from_secs(2);
            let original = state.borrow().writes.clone();
            let mut bank = Bank::default();
            bank.players.insert(Output::Product(pid), player);
            match reason {
                "disconnect" => bank.retain(&[]),
                "opt-out" => bank.relinquish(),
                _ => {
                    state.borrow_mut().custom_echo = Some(vec![0, 5, 1, 0, 0, 1, 10, 11, 12]);
                    assert!(bank.tick().is_err());
                }
            }
            assert!(bank.tokens().next().is_none());
            bank.stop(None, None, None)?;
            assert_eq!(state.borrow().writes, original, "{pid:04X} {reason}");
        }
    }
    Ok(())
}

const AREA: crate::studio::quick::Area = crate::studio::quick::Area([0, 0, 100, 100]);

fn ambient_keyboard() -> Result<(Player, Rc<RefCell<State>>)> {
    ambient_backlight(0x26c, [6, 22])
}

fn ambient_backlight(pid: u16, [rows, cols]: [u8; 2]) -> Result<(Player, Rc<RefCell<State>>)> {
    use crate::studio::ambient::Rate;
    let target = Output::Product(pid);
    let (mut link, state) = device(pid, &[3]);
    state.borrow_mut().regions = vec![5, 1, 3, rows, cols];
    let routes = radio::Routes::new();
    let panel = Panel::capture(&mut link, &routes)?.0;
    let programs = ambient_plan(
        &[(target, (panel.clone(), [0, 0]))].into(),
        AREA,
        Rate::TEN,
        true,
    )?;
    let group = Group {
        pid: 0,
        slot: 0,
        token: 77,
        targets: programs,
        panels: [(pid, panel.clone())].into(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    let player = Player::prepare(
        link,
        &routes,
        &panel,
        &group,
        group.targets[&target].clone(),
        None,
    )?;
    Ok((player, state))
}

#[test]
fn only_direct_quick_matrices_share_the_shorter_quiet_period() -> Result<()> {
    use crate::studio::{Playback, ambient::Rate};
    let mut bank = Bank::default();
    assert!(!bank.fast_matrix());
    for (pid, dims, eligible) in [
        (0x028d, [9, 24], true),
        (0x026c, [6, 22], true),
        (0x02d7, [6, 22], false), // an extra latch command
    ] {
        let (mut link, state) = device(pid, &[3]);
        state.borrow_mut().regions = vec![5, 1, 3, dims[0], dims[1]];
        let routes = radio::Routes::new();
        let panel = Panel::capture(&mut link, &routes)?.0;
        let program = Program::Preset(Light {
            effect: 6,
            playback: Playback {
                fps: if pid == 0x026c { 15 } else { 30 },
                ..Default::default()
            },
            ..Default::default()
        });
        let target = Output::Product(PRODUCTS[&pid].model);
        let group = Group {
            pid: 0,
            slot: 0,
            token: 1,
            targets: [(target, program.clone())].into(),
            panels: [(pid, panel.clone())].into(),
            replacing: Default::default(),
            start: Instant::now(),
        };
        let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
        let (Some(stream), Program::Layers(t)) = (&mut player.stream, &player.program) else {
            unreachable!()
        };
        let ms = Duration::from_millis;
        assert_eq!(stream.sample_ms(&player.link, t, ms(100), true), 100);
        assert_eq!(
            stream.sample_ms(&player.link, t, ms(200), true) < 200,
            eligible,
            "{pid:04X}"
        );
        // A second member in the bank or a dedicated device outside the
        // bank needs the original shared phase, even after a solo fade.
        assert_eq!(stream.sample_ms(&player.link, t, ms(300), false), 300);
        stream.synced = true;
        for elapsed in [400, 500] {
            assert_eq!(
                stream.sample_ms(&player.link, t, ms(elapsed), true),
                elapsed as u32
            );
        }
        bank.players.insert(target, player);
        assert_eq!(bank.fast_matrix(), eligible, "{pid:04X}");
        assert_eq!(
            bank.frame_interval(),
            Rate::new(if pid == 0x028d { 30 } else { 15 }).interval()
        );
    }
    bank.players
        .remove(&Output::Product(PRODUCTS[&0x02d7].model));
    assert!(bank.fast_matrix());
    let (ambient, _) = ambient_keyboard()?;
    bank.players
        .insert(Output::Product(PRODUCTS[&ambient.link.pid].model), ambient);
    assert!(!bank.fast_matrix());
    for (pid, rows, cols, key, eligible) in [
        (0x022b, 4, 6, 0x41, true),   // direct keypad
        (0x025d, 6, 22, 0x62, false), // staged keyboard
        (0x025e, 6, 22, 0x62, false),
    ] {
        let (mut player, _) = keyboard_player(pid, rows, cols, key)?;
        let Program::Layers(t) = &mut player.program else {
            unreachable!()
        };
        t.layers[0].kind = Kind::Breathing;
        t.layers[0].preset_rate = Some(Rate::new(30));
        assert_eq!(player.direct_quick(), eligible, "{pid:04X}");
        if eligible {
            player.link.pid = 0x0290;
            assert!(
                !player.direct_quick(),
                "a receiver may not inherit direct pacing"
            );
        }
    }
    Ok(())
}

#[test]
fn studio_preset_timing_uses_only_verified_leds_and_keeps_native_spectrum() -> Result<()> {
    use crate::studio::{Playback, ambient::Rate};
    for (pid, rows, cols) in [(0x28d, 9, 24), (0x26c, 6, 22)] {
        let (mut link, state) = device(pid, &[3]);
        state.borrow_mut().regions = vec![5, 1, 3, rows, cols];
        let (mut panel, _, _) = Panel::capture(&mut link, &radio::Routes::new())?;
        let native = Program::Preset(Light::default());
        assert!(matches!(
            panel.resolve(&native),
            Some(std::borrow::Cow::Borrowed(_))
        ));
        let preset = |effect| {
            Program::Preset(Light {
                effect,
                playback: Playback {
                    speed: 3,
                    fps: 20,
                    ..Default::default()
                },
                ..Default::default()
            })
        };
        for effect in [3, 6, 8] {
            let request = preset(effect);
            let live = panel.resolve(&request).unwrap();
            assert_eq!(live.frame_interval(), Rate::new(20).interval());
            let Program::Layers(t) = live.as_ref() else {
                panic!("expected live frames")
            };
            assert_eq!(
                t.layers[0].motion.period,
                Some(if effect == 3 { 24000 } else { 8000 })
            );
            let mut stream = matrix::Stream::create(&panel, &live)?.unwrap();
            let frame = stream.render(t, 0, 0.)?;
            assert_ne!(frame, stream.render(t, 750, 0.)?);
            let mapped_rows = if pid == 0x28d { 8 } else { 6 };
            assert_eq!(frame.len(), mapped_rows * usize::from(cols) * 3);
        }
        panel.map.as_mut().unwrap().frames = Err(FrameIssue::NoCustomFrame);
        assert!(panel.supports(&native));
        for effect in [3, 6, 8] {
            assert!(!panel.supports(&preset(effect)));
        }
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn blackwidow_audio_meter_lights_physical_key_rows_without_addressing_a_ninth_row() -> Result<()> {
    let (mut link, state) = device(0x28d, &[3]);
    state.borrow_mut().regions = vec![5, 1, 3, 9, 24];
    let (panel, _, _) = Panel::capture(&mut link, &radio::Routes::new())?;
    let image = |sensitivity, peak| -> Result<Vec<u8>> {
        let mut playback = crate::studio::Playback::default();
        playback.set_audio_gain(sensitivity);
        let program = Program::Preset(Light {
            effect: 10,
            playback,
            ..Default::default()
        });
        let live = panel.resolve(&program).unwrap();
        assert_eq!(
            live.frame_interval(),
            crate::studio::ambient::Rate::new(30).interval()
        );
        let Program::Layers(t) = live.as_ref() else {
            panic!("expected live frames")
        };
        let mut stream = matrix::Stream::create(&panel, &live)?.unwrap();
        stream.render(t, 0, peak)
    };
    let stride = 24 * 3;
    assert_eq!(image(100, 0.)?, vec![0; 8 * stride]);
    let quiet = image(100, 0.04)?;
    assert_eq!(quiet.len(), 8 * stride);
    assert!(quiet[5 * stride..6 * stride].iter().any(|b| *b > 0));
    assert!(quiet[7 * stride..].iter().any(|b| *b > 0));
    assert!(quiet[..stride].iter().all(|b| *b == 0));
    let lit = |data: &[u8]| data.chunks_exact(3).filter(|c| *c != [0; 3]).count();
    assert!(lit(&image(200, 0.08)?) > lit(&image(50, 0.08)?));
    assert_eq!(image(200, 0.75)?, image(100, 1.)?);
    assert_eq!(image(800, 0.)?, vec![0; 8 * stride]);
    assert!(lit(&image(800, 0.125)?) > lit(&image(200, 0.125)?));
    assert_eq!(image(800, 0.125)?, image(100, 1.)?);
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn output_grant_is_required_and_revocation_restores_the_checked_backlight() -> Result<()> {
    use crate::meter::{Mode, Session, Signal, Status};
    let pid = 0x28d;
    let target = Output::Product(pid);
    let program = Program::Preset(Light {
        effect: 10,
        level: 34,
        rgb: [38, 25, 150],
        alt: [0, 122, 255],
        ..Default::default()
    });
    let live = |left| Status::Live {
        signal: Signal::synthetic(
            Mode::Spectrum,
            1.,
            std::array::from_fn(|i| if (i < 16) == left { 60 } else { 0 }),
        ),
        sounding: true,
    };
    let routes = radio::Routes::new();
    for reason in [
        None,
        Some(meter::STOPPED),
        Some(meter::QUIET),
        Some(meter::MISSING),
    ] {
        let (mut link, state) = device(pid, &[3]);
        state.borrow_mut().regions = vec![5, 1, 3, 9, 24];
        let (panel, _, saved) = Panel::capture(&mut link, &routes)?;
        let group = Group {
            pid: 0,
            slot: 0,
            token: 91,
            targets: [(target, program.clone())].into(),
            panels: [(pid, panel.clone())].into(),
            replacing: Default::default(),
            start: Instant::now(),
        };
        let prepare = || Player::prepare(link, &routes, &panel, &group, program.clone(), None);
        let Some(reason) = reason else {
            assert!(prepare().is_err());
            assert!(state.borrow().writes.is_empty());
            continue;
        };
        let session = Session::simulated(live(true));
        let player = session.during(prepare)?;
        assert!(state.borrow().writes.is_empty());
        let mut bank = Bank::default();
        bank.players.insert(target, player);
        let rows = || {
            state
                .borrow()
                .writes
                .iter()
                .filter(|w| w[1] == 3)
                .cloned()
                .collect::<Vec<_>>()
        };
        for left in [true, false] {
            session.advance(live(left));
            bank.tick()?;
            let mut pixels = [[false; 24]; 8];
            for row in rows() {
                assert!(row[4] < 8 && row[5] <= row[6] && row[6] < 24);
                for (col, rgb) in row[7..].chunks_exact(3).enumerate() {
                    pixels[usize::from(row[4])][usize::from(row[5]) + col] = rgb == [0, 122, 255];
                }
            }
            // Edge strips and wrist-rest LEDs can be wired in reverse.
            // Check key addresses against physical locations on this edition.
            let map = crate::studio::layout::find(pid, panel.lighting_map().unwrap().0).unwrap();
            let mut sides = [0, 0];
            for c in map.visible().filter(|c| c.key.is_some()) {
                let x = c.bounds[0];
                if x > map.size[0] / 4 && x < 3 * map.size[0] / 4 {
                    continue;
                }
                let low = x <= map.size[0] / 4;
                for &address in &c.leds {
                    let [r, col] = [address / 32, address % 32].map(usize::from);
                    assert_eq!(pixels[r][col], left == low, "{r} {col}");
                    sides[usize::from(low)] += 1;
                }
            }
            assert!(sides.into_iter().all(|n| n > 8));
        }
        let frames = rows();
        assert!(frames.len() > 8);
        if reason == meter::STOPPED {
            session.update(false);
        } else {
            session.advance(Status::Ended(reason));
        }
        let error = bank.tick().unwrap_err();
        assert_eq!(error.root_cause().to_string(), reason);
        assert!(bank.players.is_empty());
        assert_eq!(rows(), frames);
        let last = state.borrow();
        let restored = last.writes.iter().rev().find(|row| row[1] == 2).unwrap();
        assert_eq!(restored[2..4], [0, 5]);
        let color = super::super::presets::decode(&restored[2..], panel.zones[&5].mask, 0, 5)?;
        assert_eq!(color, saved[&5].color);
        let level = last.writes.iter().rev().find(|row| row[1] == 4).unwrap();
        assert_eq!(Value::Brightness(level[4]), saved[&5].level);
    }
    Ok(())
}

#[test]
fn quick_room_presets_map_to_live_frames_and_restore_the_previous_effect() -> Result<()> {
    for (pid, rows, cols) in [(0x28d, 9, 24), (0x26c, 6, 22)] {
        for effect in [4, 6, 8, 9] {
            let (mut link, state) = device(pid, &[3]);
            state.borrow_mut().regions = vec![5, 1, 3, rows, cols];
            let routes = radio::Routes::new();
            let (panel, _, saved) = Panel::capture(&mut link, &routes)?;
            assert!(panel.frame_check().is_ok());
            let program = Program::Preset(Light {
                effect,
                level: 34,
                ..Default::default()
            });
            assert!(panel.supports(&program), "{pid:04X} {effect}");
            if effect == 6 {
                let dual = Light {
                    effect,
                    rgb: [1, 240, 85],
                    alt: [55, 112, 35],
                    ..Default::default()
                };
                let preset = Program::Preset(dual);
                let live = panel.resolve(&preset).unwrap();
                let Program::Layers(t) = live.as_ref() else {
                    panic!("Expected two pulses")
                };
                let layer = &t.layers[0];
                for (phase, expected) in [
                    (0.0, [0; 3]),
                    (0.25, dual.rgb),
                    (0.5, [0; 3]),
                    (0.75, dual.alt),
                ] {
                    assert_eq!(layer.sample(phase, 0, None, 0.)?, expected);
                }
            }
            let can_play = |effect| {
                panel.supports(&Program::Preset(Light {
                    effect,
                    ..Default::default()
                }))
            };
            assert!([0, 1, 3].into_iter().all(can_play));
            assert!(can_play(5));
            assert!(!can_play(7));
            assert_eq!(can_play(10), crate::meter::AVAILABLE);
            assert!(!can_play(11));
            let target = Output::Product(pid);
            let group = Group {
                pid: 0,
                slot: 0,
                token: 88,
                targets: [(target, program.clone())].into(),
                panels: [(pid, panel.clone())].into(),
                replacing: Default::default(),
                start: Instant::now(),
            };
            let mut player = Player::prepare(link, &routes, &panel, &group, program, None)?;
            assert!(
                matches!(&player.program, Program::Layers(t) if t.level == 34 && !t.reactive())
            );
            player.start -= Duration::from_millis(360);
            player.frame()?;
            let frames = || {
                state
                    .borrow()
                    .writes
                    .iter()
                    .filter(|w| w[1] == 3)
                    .cloned()
                    .collect::<Vec<_>>()
            };
            let first = frames();
            assert_eq!(first.len(), if pid == 0x28d { 8 } else { 6 });
            player.start -= Duration::from_millis(730);
            player.frame()?;
            let all = frames();
            assert!(all.len() > first.len(), "{pid:04X} {effect}");
            assert!(
                all.iter()
                    .all(|row| row[4] < first.len() as u8 && row[6] < cols)
            );
            player.restore()?;
            let last = state.borrow();
            let restored = last.writes.iter().rev().find(|row| row[1] == 2).unwrap();
            assert_eq!(restored[2..4], [0, 5]);
            let color = super::super::presets::decode(&restored[2..], panel.zones[&5].mask, 0, 5)?;
            assert_eq!(color, saved[&5].color);
            if let Some(level) = last.writes.iter().rev().find(|row| row[1] == 4) {
                assert_eq!(Value::Brightness(level[4]), saved[&5].level);
            }
        }
    }
    Ok(())
}

#[test]
fn blackwidow_pro_ambient_uses_only_mapped_rows_of_the_reported_region() -> Result<()> {
    use crate::studio::ambient::{Grid, TILES};
    let (mut player, state) = ambient_backlight(0x28d, [9, 24])?;
    let grid = Grid([[9, 24, 48]; TILES]);
    player.frame_in(&mut ambient::Batch::synthetic(player.token, AREA, grid))?;
    player.restore()?;
    let writes = &state.borrow().writes;
    let rows: Vec<_> = writes.iter().filter(|w| w[1] == 3).collect();
    assert_eq!(rows.len(), 8);
    for (index, row) in rows.into_iter().enumerate() {
        assert_eq!(row[4..7], [index as u8, 0, 23]);
    }
    for (pid, shape, paired) in [
        (0x28d, [9, 23], false),
        (0x28d, [24, 9], false),
        (0x28d, [9, 24], true),
        (0x26c, [9, 24], false),
    ] {
        let (mut link, state) = device(pid, &[3]);
        state.borrow_mut().paired = paired;
        state.borrow_mut().regions = vec![5, 1, 3, shape[0], shape[1]];
        let capture = Panel::capture(&mut link, &Default::default());
        assert!(!capture.is_ok_and(|(panel, _, _)| panel.frame_check().is_ok()));
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}

#[test]
fn same_native_group_keeps_one_wake_when_transfer_times_diverge() -> Result<()> {
    use crate::{
        live_effects::LiveEffects,
        studio::{
            Request,
            ambient::{Grid, Rate, TILES},
        },
    };
    let (mut player, _) = ambient_keyboard()?;
    let token = player.token;
    let mut batch = ambient::Batch::synthetic(token, AREA, Grid([[41; 3]; TILES]));
    player.frame_in(&mut batch)?;
    let mut bank = Bank::default();
    let target = Output::Product(player.link.pid);
    bank.players.insert(target, player);

    let mut link = LiveEffects::lit_mock()?;
    let mut live = LiveEffects::default();
    let targets = ambient_layers(
        &Default::default(),
        AREA,
        &AmbientOptions {
            rate: Rate::TEN,
            dedicated: [(Output::Mouse, [0, 0])].into(),
            ..Default::default()
        },
    )?;
    let request = Request {
        pid: link.pid,
        slot: link.slot()?,
        token,
        targets: targets
            .into_iter()
            .map(|(o, p)| (o.dedicated().unwrap(), p))
            .collect(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    live.preview_in(&mut link, request, None, &mut batch)?;
    let early = Instant::now() + Duration::from_secs(1);
    let late = early + Duration::from_millis(13);
    assert_eq!(live.frame_deadlines(early, &bank, late), (late, late));
    assert_eq!(live.frame_deadlines(late, &bank, early), (late, late));

    // Coincident timestamps do not couple two independent captures.
    bank.players.get_mut(&target).unwrap().token += 1;
    assert_eq!(live.frame_deadlines(early, &bank, late), (early, late));
    live.stop_preview(&mut link, Some(token))?;
    bank.players.remove(&target).unwrap().restore()
}

#[test]
fn a_matrix_uses_its_selected_refresh_rate_without_speeding_up_other_effects() -> Result<()> {
    use crate::live_effects::FRAME;
    use crate::studio::ambient::Rate;
    let (mut player, _) = ambient_keyboard()?;
    let Program::Layers(t) = &mut player.program else {
        unreachable!()
    };
    let fast = Rate::new(30);
    t.layers[0].projection.as_mut().unwrap().rate = fast;
    let mut bank = Bank::default();
    bank.players
        .insert(Output::Product(player.link.pid), player);
    assert_eq!(bank.frame_interval(), fast.interval());
    for other in [Rate::TWO.interval(), FRAME] {
        for periods in [[other, fast.interval()], [fast.interval(), other]] {
            assert_eq!(FrameDeadline::interval(periods.into_iter()), FRAME);
        }
    }
    let mut program = bank.players.values().next().unwrap().program.clone();
    let Program::Layers(t) = &mut program else {
        unreachable!()
    };
    t.layers[0].projection.as_mut().unwrap().rate = Rate::TWO;
    assert_eq!(t.frame_interval(), Rate::TWO.interval());
    t.layers.push(crate::studio::Layer::new(
        crate::studio::Kind::Gradient,
        t.length,
    ));
    assert_eq!(t.frame_interval(), FRAME);
    t.layers.last_mut().unwrap().visible = false;
    assert_eq!(t.frame_interval(), Rate::TWO.interval());
    Ok(())
}

#[test]
fn only_a_measured_native_scene_waits_for_the_read_deadline() -> Result<()> {
    use crate::studio::ambient::{Grid, Rate, TILES};
    let (mut player, state) = ambient_keyboard()?;
    let Program::Layers(t) = &mut player.program else {
        unreachable!()
    };
    t.layers[0].projection.as_mut().unwrap().rate = Rate::FIVE;
    let mut bank = Bank::default();
    let target = Output::Product(player.link.pid);
    let start = Instant::now();
    bank.players.insert(target, player);
    assert_eq!(bank.frame_deadline(start).at, start);
    let p = bank.players.get_mut(&target).unwrap();
    let mut batch = ambient::Batch::synthetic(p.token, AREA, Grid([[41; 3]; TILES]));
    assert!(p.ambient.refresh(&mut p.program, p.token, &mut batch)?);
    let due = bank.frame_deadline(start).at;
    let period = Rate::FIVE.interval();
    assert!((start..=Instant::now()).contains(&(due - period)));
    // Last verification took 7 ms. The next one takes 6 ms, so a
    // tick-start deadline would miss the sample by just 1 ms.
    let floor = due - Duration::from_millis(7);
    let verify = Duration::from_millis(6);
    assert!(floor + verify < due);
    assert_eq!(bank.frame_deadline(floor).at, due);
    let quiet_end = due + Duration::from_millis(80);
    assert_eq!(bank.frame_deadline(quiet_end).at, quiet_end);

    // A different player can start or stop before this deadline.
    let (mut other, _) = deathstalker(&[0])?;
    other.program = Program::Layers(Default::default());
    let second = Output::Product(other.link.pid);
    bank.players.insert(second, other);
    assert_eq!(bank.frame_deadline(floor).at, floor);
    bank.players.remove(&second);
    assert_eq!(bank.frame_deadline(floor).at, due);
    bank.players.get_mut(&target).unwrap().ambient.interrupt();
    assert_eq!(bank.frame_deadline(floor).at, floor);
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

fn dim(bank: &mut Bank, pid: u16, slot: Option<u8>) -> Result<u8> {
    use crate::brightness::{Scope, Turns};
    let mut turns = Turns::default();
    turns.push(crate::catalog::backlight::Action::Down);
    adaptive::Rules::default().brightness(
        bank,
        &Default::default(),
        &mut Default::default(),
        Scope {
            pid,
            slot,
            turns: &turns,
            origin: Default::default(),
        },
    )
}

#[test]
fn brightness_rollback_after_a_failed_sample_keeps_only_the_last_verified_colors() -> Result<()> {
    use crate::studio::ambient::{Grid, TILES};
    let (mut player, state) = ambient_keyboard()?;
    let pid = player.link.pid;
    let target = Output::Product(pid);
    let mut prior = ambient::Batch::prior_sample(player.token, AREA, Grid([[41; 3]; TILES]));
    player.frame_in(&mut prior)?;
    let previous = player.program.clone();
    let start = state.borrow().writes.len();
    assert!(start > 0);
    let mut bank = Bank::default();
    bank.players.insert(target, player);
    // No sample is available during this adjustment. A second capture
    // during rollback would fail too and report an unverified level.
    let e = dim(&mut bank, pid, None).unwrap_err();
    assert_eq!(e.to_string(), "Could not read the selected screen region.");
    let mut player = bank.players.remove(&target).unwrap();
    assert_eq!(player.program, previous);
    let mut later = ambient::Batch::synthetic(player.token, AREA, Grid([[207; 3]; TILES]));
    player.frame_in(&mut later)?;
    assert_eq!(player.program, previous);
    assert_eq!(state.borrow().writes.len(), start);
    player.restore()
}

#[test]
fn a_stale_dial_request_is_harmless_but_a_changed_lighting_key_ends_capture() -> Result<()> {
    use crate::studio::ambient::{Grid, Rate, TILES};
    for stale in [true, false] {
        let (mut player, state) = deathstalker(&[0])?;
        player.program = ambient::spatial_sample(AREA, Rate::FIVE);
        let pid = player.link.pid;
        let target = Output::Product(pid);
        let mut bank = Bank::default();
        bank.players.insert(target, player);
        if !stale {
            state.borrow_mut().slot = 2;
        }
        let wanted = if stale { 2 } else { 1 };
        assert!(dim(&mut bank, pid, Some(wanted)).is_err());
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().slot = 1;
        let mut p = bank.players.remove(&target).unwrap();
        let mut batch = ambient::Batch::synthetic(p.token, AREA, Grid([[41; 3]; TILES]));
        let ready = p.ambient.refresh(&mut p.program, p.token, &mut batch);
        if stale {
            assert!(ready?);
        } else {
            assert_eq!(
                ready.unwrap_err().to_string(),
                "Ambient screen capture failed. The desktop closed the session."
            );
        }
    }
    Ok(())
}

#[test]
fn ambient_uses_only_the_verified_backlight_when_no_key_map_exists() -> Result<()> {
    use crate::studio::ambient::{Grid, TILES};
    for changed in [false, true] {
        let (mut player, state) = ambient_backlight(0x02e3, [5, 16])?;
        let Program::Layers(t) = &player.program else {
            unreachable!()
        };
        assert!(t.layers.iter().all(|l| l.pixels.is_none()));
        assert!(state.borrow().writes.is_empty());
        state.borrow_mut().lose_ack = true;
        for _ in 0..2 {
            let grid = Grid([[12, 34, 56]; TILES]);
            player.frame_in(&mut ambient::Batch::synthetic(player.token, AREA, grid))?;
        }
        let expected = vec![15, 2, 0, 5, 1, 0, 0, 1, 12, 34, 56];
        assert_eq!(state.borrow().writes, vec![expected.clone()]);
        if changed {
            // A second utility changed the zone after our last sample.
            // Its write is the last one, even when we try to Stop.
            let z = &player.zones[&5];
            z.region.color().write_at(
                &mut player.link,
                0,
                z.last.color,
                Value::Effect(1, [9, 8, 7]),
            )?;
            assert!(player.restore().is_err());
            assert_eq!(
                state.borrow().writes,
                vec![expected, vec![15, 2, 0, 5, 1, 0, 0, 1, 9, 8, 7]]
            );
        } else {
            player.restore()?;
            assert_eq!(
                state.borrow().writes,
                vec![expected, vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]]
            );
        }
    }
    Ok(())
}

#[test]
fn ambient_samples_verified_keyboard_leds_and_restores_without_changing_brightness() -> Result<()> {
    use crate::studio::{
        ambient::{Grid, WIDTH},
        layout,
    };
    let (mut player, state) = ambient_keyboard()?;
    let pid = player.link.pid;
    // A simulation has no capture permission. No placeholder frame or
    // mode change is allowed before the worker has received a sample.
    assert!(player.frame().is_err());
    assert!(state.borrow().writes.is_empty());
    let grid = Grid(std::array::from_fn(|i| {
        if i % WIDTH < WIDTH / 2 {
            [12, 34, 56]
        } else {
            [56, 34, 12]
        }
    }));
    let mut batch = ambient::Batch::synthetic(77, AREA, grid);
    player.frame_in(&mut batch)?;
    {
        let s = state.borrow();
        let rows: Vec<_> = s.writes.iter().filter(|w| w[1] == 3).collect();
        assert_eq!(rows.len(), 6);
        let map = layout::find(pid, 1).unwrap();
        for (code, rgb) in [(4, [12, 34, 56]), (89, [56, 34, 12])] {
            let key = map.visible().find(|c| c.key == Some(code)).unwrap();
            for led in &key.leds {
                let row = rows[usize::from(led / 32)];
                let offset = 7 + 3 * usize::from(led % 32);
                assert_eq!(row[offset..offset + 3], rgb);
            }
        }
    }
    // Brightness gestures affect the temporary frame, never the hardware
    // level. A toggle back on restores the measured colors without capture.
    for percent in [50, 0, 100] {
        let start = state.borrow().writes.len();
        player.program.set_brightness(percent)?;
        player.frame_in(&mut batch)?;
        let s = state.borrow();
        let original = s.writes[..start].iter().filter(|w| w[1] == 3).take(6);
        let next: Vec<_> = s.writes[start..].iter().filter(|w| w[1] == 3).collect();
        assert_eq!(next.len(), 6);
        for (a, b) in original.zip(next) {
            assert_eq!(a[..7], b[..7]);
            assert!(
                a[7..]
                    .iter()
                    .map(|&x| adaptive::scale(x, percent))
                    .eq(b[7..].iter().copied())
            );
        }
    }
    player.restore()?;
    let s = state.borrow();
    assert!(!s.writes.iter().any(|w| w[1] == 4));
    assert_eq!(
        s.writes.last().unwrap(),
        &[15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0]
    );
    Ok(())
}

#[test]
fn ornata_v2_jis_selections_stay_offline_on_every_layout_of_the_same_model() -> Result<()> {
    use crate::studio::{Layer, Timeline, layout};
    let pid = 0x025d;
    let map = layout::design::find(pid, 12).unwrap();
    let media = map.visible().find(|c| c.id == 0x16).unwrap();
    let yen = map.visible().find(|c| c.id == 0x10e).unwrap();
    assert_eq!(yen.key, Some(0x89));
    assert_eq!(media.groups, 1 << 7);
    let routes = radio::Routes::new();
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        start: Instant::now(),
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
    };
    for (kind, cells) in [
        (Kind::Static, [media.id].into()),
        (Kind::Reactive, map.all()),
    ] {
        let mut layer = Layer::new(kind, 4000);
        layer.target = Some(Output::Product(pid));
        layer.pixels = Some(layout::Selection { layout: 12, cells });
        layer.stops.insert(0, [23, 57, 99]);
        assert!(layer.preview_only());
        let mut t = Timeline {
            layers: vec![layer],
            ..Default::default()
        };
        if kind == Kind::Static {
            assert_eq!(t.pixel(0, 5, map, media, 0.)?, [23, 57, 99]);
            assert_eq!(t.pixel(0, 5, map, yen, 0.)?, [0; 3]);
            // A global layer underneath cannot turn this into a zone write.
            t.layers.push(Layer::new(Kind::Static, 4000));
        }
        t.validate()?;
        let program = Program::Layers(t);
        for reported in [1, 3, 12] {
            let (mut link, state) = device(pid, &[0, 0]);
            state.borrow_mut().edition = reported;
            let panel = Panel::capture(&mut link, &routes)?.0;
            assert_eq!(
                panel.lighting_map(),
                (reported != 12).then_some((reported, true))
            );
            assert!(panel.supports(&Program::Preset(Light::default())));
            assert!(!panel.supports(&program));
            assert!(matrix::Stream::create(&panel, &program).is_err());
            assert!(Player::prepare(link, &routes, &panel, &group, program.clone(), None).is_err());
            assert!(state.borrow().writes.is_empty());
        }
    }
    Ok(())
}

#[test]
fn a_preview_only_selection_never_streams_to_a_keyboard_with_the_same_layout_id() -> Result<()> {
    use crate::studio::{Layer, Timeline, layout};

    let offline = 0x0221;
    let pid = 0x026c;
    let preview = layout::design::find(offline, 1).unwrap();
    let active = layout::find(pid, 1).unwrap();
    let common = *preview.all().intersection(&active.all()).next().unwrap();
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Product(offline));
    layer.pixels = Some(layout::Selection {
        layout: 1,
        cells: [common].into(),
    });
    let timeline = Timeline {
        layers: vec![layer],
        ..Default::default()
    };
    timeline.validate()?;
    assert!(timeline.selected(Output::Product(pid)).layers.is_empty());
    let (mut link, state) = device(pid, &[3]);
    let (panel, ..) = Panel::capture(&mut link, &Default::default())?;
    assert_eq!(panel.lighting_map(), Some((1, true)));
    let program = Program::Layers(timeline.clone());
    assert!(!panel.supports(&program));
    assert!(matrix::Stream::create(&panel, &program).is_err());

    // A mixed scene may contain a compatible target. Its output should get
    // only its own color, even under a higher preview layer on the same key.
    let mut mixed = timeline;
    let mut local = mixed.layers[0].clone();
    local.target = Some(Output::Product(pid));
    local.stops.insert(0, [31, 63, 127]);
    mixed.layers.push(local);
    mixed.validate()?;
    assert!(panel.stream_layout(&mixed).is_err());
    let selected = mixed.selected(Output::Product(pid)).into_owned();
    assert_eq!(selected.layers.len(), 1);
    let routed = Program::Layers(selected.clone());
    assert!(panel.supports(&routed));
    let mut stream = matrix::Stream::create(&panel, &routed)?.unwrap();
    let frame = stream.render(&selected, 0, 0.)?;
    let cell = active.visible().find(|c| c.id == common).unwrap();
    for &led in &cell.leds {
        let offset = usize::from(led / 32 * u16::from(active.cols) + led % 32) * 3;
        assert_eq!(frame[offset..offset + 3], [31, 63, 127]);
    }
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn huntsman_studio_uses_the_connected_edition_only_for_identical_led_maps() -> Result<()> {
    use crate::studio::{Layer, Timeline, layout};

    let pid = 0x026c;
    let (mut link, state) = device(pid, &[3]);
    let mut layer = Layer::new(Kind::Static, 4000);
    layer.target = Some(Output::Product(pid));
    let map = layout::find(pid, 1).unwrap();
    let key = map.visible().find(|c| c.key == Some(4)).unwrap();
    layer.pixels = Some(layout::Selection {
        layout: 1,
        cells: [key.id].into(),
    });
    layer.stops.insert(0, [12, 34, 56]);
    let timeline = Timeline {
        layers: vec![layer],
        ..Default::default()
    };
    let program = Program::Layers(timeline.clone());
    for edition in [1, 5, 8, 9] {
        state.borrow_mut().edition = edition;
        let (mut panel, profile, original) = Panel::capture(&mut link, &Default::default())?;
        assert_eq!(panel.lighting_map(), Some((edition, true)));
        assert!(panel.supports(&program), "edition {edition}");
        assert_eq!(panel.stream_layout(&timeline)?, Some(edition));
        let mut stream = matrix::Stream::create(&panel, &program)?.unwrap();
        let frame = stream.render(&timeline, 0, 0.)?;
        for &led in &key.leds {
            let offset = usize::from(led / 32 * u16::from(map.cols) + led % 32) * 3;
            assert_eq!(frame[offset..offset + 3], [12, 34, 56]);
        }
        // Even a compatible replacement must not inherit a running stream.
        state.borrow_mut().edition = if edition == 1 { 5 } else { 1 };
        let zone = Zone {
            region: panel.zones[&5],
            saved: original[&5],
            last: original[&5],
        };
        let mut zones = BTreeMap::from([(5, zone)]);
        let error = stream
            .update(&mut link, &profile, &mut zones, frame, None, true)
            .unwrap_err();
        assert_eq!(error.to_string(), "Lighting layout changed");
        panel.map.as_mut().unwrap().frames = Err(FrameIssue::NoCustomFrame);
        assert!(!panel.supports(&program));
        assert!(matrix::Stream::create(&panel, &program).is_err());
    }
    // The same 6 × 22 grid can have different keys. Unknown editions also stay offline.
    for edition in [6, 12, 99] {
        state.borrow_mut().edition = edition;
        let (panel, _, _) = Panel::capture(&mut link, &Default::default())?;
        assert!(!panel.supports(&program));
        assert!(matrix::Stream::create(&panel, &program).is_err());
    }
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn battery_effect_follows_one_live_mouse_then_restores_without_a_brightness_write() -> Result<()> {
    let pid = 0x7e;
    let (mut link, state) = device(pid, &[0, 0]);
    let routes = radio::Routes::new();
    let (panel, _, _) = Panel::capture(&mut link, &routes)?;
    let mut program = panel.battery_level(None).unwrap();
    let target = Output::Product(pid);
    let group = Group {
        pid: 0,
        slot: 0,
        token: 91,
        targets: Default::default(),
        panels: Default::default(),
        replacing: Default::default(),
        start: Instant::now(),
    };
    let mut bank = Bank::default();
    assert!(bank.prepare_dock(pid, &mut program.clone()).is_err());
    let mut devices = BTreeMap::from([
        (pid, Unit::new(pid, b"dock", 0)),
        (0x7b, Unit::new(0x7b, b"mouse", 0)),
    ]);
    let mut levels = BTreeMap::from([(0x7b, (4, crate::catalog::Charge::Known(false)))]);
    bank.dock_levels(&devices, &[], &routes, &levels);
    bank.prepare_dock(pid, &mut program)?;
    let player = Player::prepare(link, &routes, &panel, &group, program, None)?;
    bank.players.insert(target, player);
    bank.tick()?;
    bank.tick()?;
    levels.insert(0x7b, (45, crate::catalog::Charge::Known(true)));
    bank.dock_levels(&devices, &[], &routes, &levels);
    bank.tick()?;
    // A different arrival at the same port is not the selected device.
    devices.insert(0x7b, Unit::new(0x7b, b"mouse", 1));
    bank.dock_levels(&devices, &[], &routes, &levels);
    assert!(bank.tick().is_err());
    assert!(bank.players.is_empty());
    assert_eq!(
        state.borrow().writes,
        [
            vec![15, 2, 0, 5, 1, 0, 0, 1, 255, 0, 0],
            vec![15, 2, 0, 5, 1, 0, 0, 1, 255, 180, 0],
            vec![15, 2, 0, 5, 1, 0, 0, 1, 0, 255, 0],
        ]
    );
    Ok(())
}

#[test]
fn linked_profiles_switch_live_effects_and_restore_omitted_fields_and_original_levels() -> Result<()>
{
    use crate::product::{Preference, Profiles, preference_key};
    // The mouse, keyboard and lighting-only dock have independent protocols.
    // The dock accepts its own underglow, never the mouse or keyboard zone.
    for (pid, zone) in [(0xa7, 5), (0x28d, 5), (0xa4, 10)] {
        let mode: &[u8] = if pid == 0x028d { &[0] } else { &[0, 0] };
        let (mut link, state) = device(pid, mode);
        state.borrow_mut().reject_default_name = pid == 0x028d;
        let routes = radio::Routes::new();
        let (panel, _, _) = Panel::capture(&mut link, &routes)?;
        let group = Group {
            pid: 0,
            slot: 0,
            token: 9,
            targets: Default::default(),
            panels: Default::default(),
            replacing: Default::default(),
            start: Instant::now(),
        };
        let mut profiles = Profiles::default();
        let key = |group, name| preference_key("Lighting", group, name);
        let effect = key("Effects", "Quick Effect");
        for name in ["A", "B"] {
            profiles.entries.insert(name.into(), Default::default());
        }
        profiles.preferences.insert(
            "A".into(),
            [
                (key("Brightness", "Brightness"), Preference::Number(25)),
                (effect.clone(), Preference::Choice("Static".into())),
                (key("Effects", "Color"), Preference::Color([11, 22, 33])),
            ]
            .into(),
        );
        profiles.preferences.insert(
            "B".into(),
            [(effect, Preference::Choice("Spectrum Cycling".into()))].into(),
        );
        let a = panel.profile(&profiles, "A").unwrap();
        let b = panel.profile(&profiles, "B").unwrap();
        let mut incompatible = panel.clone();
        incompatible.zones.get_mut(&zone).unwrap().mask &= !2;
        assert!(incompatible.profile(&profiles, "A").is_none());
        assert!(incompatible.profile(&profiles, "B").is_some());
        assert!(!incompatible.supports(&a));
        assert!(state.borrow().writes.is_empty());
        let mut player = Player::prepare(link, &routes, &panel, &group, a.clone(), None)?;
        player.frame()?;
        for next in [b, a] {
            let link = std::mem::replace(&mut player.link, fake(pid));
            player = Player::prepare(link, &routes, &panel, &group, next, Some(&player))?;
            player.frame()?;
        }
        player.restore()?;
        let (level, original) = if pid == 0x028d {
            (102, vec![15, 2, 0, zone, 3, 0, 0, 0])
        } else {
            (127, vec![15, 2, 0, zone, 1, 0, 0, 1, 0, 255, 0])
        };
        assert_eq!(
            state.borrow().writes,
            [
                vec![15, 2, 0, zone, 1, 0, 0, 1, 11, 22, 33],
                vec![15, 4, 0, zone, 64],
                vec![15, 2, 0, zone, 3, 0, 0, 0],
                vec![15, 4, 0, zone, level],
                vec![15, 2, 0, zone, 1, 0, 0, 1, 11, 22, 33],
                vec![15, 4, 0, zone, 64],
                original,
                vec![15, 4, 0, zone, level],
            ]
        );
    }
    Ok(())
}

#[test]
fn invalid_mode_and_stale_slot_or_identity_block_live_writes() -> Result<()> {
    let (mut l, state) = device(0x295, &[0, 0]);
    let (panel, key, frames) = Panel::capture(&mut l, &Default::default())?;
    let mut zone = Zone {
        region: panel.zones[&5],
        saved: frames[&5],
        last: frames[&5],
    };
    // Even a valid short reply cannot replace the long reply captured
    // above. A fresh lighting session has to observe the same shape twice.
    state.borrow_mut().mode = vec![0];
    assert!(key.check(&mut l, true).is_err());
    assert!(
        zone.put(&mut l, &key, Frame::from_light(Light::default()))
            .is_err()
    );
    for invalid in [
        &[][..],
        &[2],
        &[0, 0, 0],
        &[1, 0],
        &[2, 0],
        &[5, 1],
        &[255, 0],
    ] {
        state.borrow_mut().mode = invalid.to_vec();
        assert!(Panel::capture(&mut l, &Default::default()).is_err());
        assert!(
            zone.put(&mut l, &key, Frame::from_light(Light::default()))
                .is_err()
        );
    }
    state.borrow_mut().mode = vec![0, 0];
    state.borrow_mut().identity += 1;
    assert!(key.check(&mut l, true).is_err());
    state.borrow_mut().slot = 2;
    assert!(key.check(&mut l, false).is_err());
    assert!(state.borrow().writes.is_empty());
    Ok(())
}

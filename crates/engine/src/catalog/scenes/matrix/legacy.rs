//! USB 1532:0F0E and 1532:0F19 with simulated feature reports only.
use super::*;
use crate::{
    catalog::{quick_lighting, read_controls},
    link::Transport,
    studio::{Layer, layout::Selection},
};
use std::{cell::RefCell, rc::Rc};

const KIT: u16 = 0x0f0e;
const KITTY: u16 = 0x0f19;
const STATIC: &[u8] = &[0, 5, 1, 0, 0, 1, 123, 45, 67];

struct State {
    regions: Vec<u8>,
    effects: Vec<u8>,
    mode: Vec<u8>,
    level: u8,
    drop_row: Option<u8>,
    lost_ack: bool,
    withhold: bool,
    writes: Vec<Vec<u8>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            regions: vec![5, 10, 3, 16, 2],
            effects: vec![5, 0, 1, 2, 3, 4, 8],
            mode: STATIC.into(),
            level: 117,
            drop_row: None,
            lost_ack: false,
            withhold: false,
            writes: vec![],
        }
    }
}

struct Device {
    tx: u8,
    zone: u8,
    request: [u8; 90],
    state: Rc<RefCell<State>>,
}

impl Transport for Device {
    fn send(&mut self, packet: &[u8; 90]) -> Result<()> {
        assert_eq!((packet[1], packet[6]), (self.tx, 15));
        self.request = *packet;
        if packet[7] >= 128 {
            return Ok(());
        }
        let mut s = self.state.borrow_mut();
        let command = &packet[7..8 + packet[5] as usize];
        s.writes.push(command.into());
        match command {
            [4, 0, id, level] if *id == self.zone => s.level = *level,
            [2, 0, id, 1, 0, 0, 1, _, _, _] if *id == self.zone => s.mode = command[1..].into(),
            [2, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0] => {
                if !s.withhold {
                    s.mode = vec![0, self.zone, 8, 0, 0, 0];
                }
            }
            [3, 0, 0, 0, 0, 3, rgb @ ..] if self.tx == 0x1f => {
                assert_eq!(rgb.len(), 12);
                assert_eq!(s.mode[2], 8);
                ensure!(s.drop_row.is_none(), "Simulated unplug");
            }
            [3, 0, 0, row @ 0..=1, 0, 15, rgb @ ..] if self.tx == 0x3f => {
                assert_eq!(rgb.len(), 48);
                ensure!(s.drop_row != Some(*row), "Simulated unplug");
            }
            _ => panic!("Unexpected matrix write {command:?}"),
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<[u8; 90]> {
        let mut packet = self.request;
        let s = self.state.borrow();
        let reply = match &packet[5..] {
            [12, 15, 2, 0, 0, 8, ..] if s.lost_ack => bail!("Simulated lost acknowledgment"),
            [80, 15, 0x80, ..] => s.regions.clone(),
            [80, 15, 0x81, id, ..] if *id == self.zone => s.effects.clone(),
            [_, 15, 0x82, 0, id, ..] if *id == self.zone => s.mode.clone(),
            [3, 15, 0x84, 0, id, ..] if *id == self.zone => vec![0, self.zone, s.level],
            [_, 15, 2 | 4, ..] => vec![],
            _ => panic!("Unexpected matrix query {:?}", &packet[5..12]),
        };
        packet[0] = 2;
        packet[5] = reply.len() as u8;
        packet[8..8 + reply.len()].copy_from_slice(&reply);
        packet[88] = packet[2..88].iter().fold(0, |a, b| a ^ b);
        Ok(packet)
    }
}

fn setup() -> (Link, Rc<RefCell<State>>) {
    device(KIT, 0x3f, 5, State::default())
}

fn kitty(zone: u8) -> (Link, Rc<RefCell<State>>) {
    device(
        KITTY,
        0x1f,
        zone,
        State {
            regions: vec![zone, 10, 3, 4, 1],
            effects: vec![zone, 0, 1, 2, 3, 4, 7, 8, 12],
            mode: vec![0, zone, 1, 0, 0, 1, 123, 45, 67],
            ..State::default()
        },
    )
}

fn device(pid: u16, tx: u8, zone: u8, values: State) -> (Link, Rc<RefCell<State>>) {
    let state = Rc::new(RefCell::new(values));
    let io = Device {
        tx,
        zone,
        request: [0; 90],
        state: state.clone(),
    };
    (
        Link {
            pid,
            io: Box::new(io),
        },
        state,
    )
}

#[test]
fn only_the_lighting_kit_has_a_route_between_the_two_cases() {
    let kit = &PRODUCTS[&KIT];
    assert_eq!(kit.interface, Some(2));
    assert_eq!(kit.controls, [Control::Chroma(0x3f)]);
    assert_eq!(kit.tabs(), ["Lighting", "Overview"]);
    assert!(super::super::candidate(KIT));
    assert!(onboard::spec(KIT).is_none() && strips::spec(KIT).is_none());
    let case = &PRODUCTS[&0x0f0c];
    assert_eq!(case.name, "NZXT S340 Elite");
    assert!(case.interface.is_none() && case.controls.is_empty());
    assert!(!case.has_hardware() && !case.can_write());
    assert_eq!(case.support(), "Identification only");
    assert!(!super::super::candidate(case.pid));
    assert!(layout::find(case.pid, 0).is_none());
    assert!(!PRODUCTS.contains_key(&0x0f04));
    #[cfg(target_os = "linux")]
    {
        use crate::catalog::units::access;
        assert_eq!(access::interface(KIT), Some(2));
        assert!(access::commands(case.pid).is_none());
    }
}

#[test]
fn two_strips_offer_only_their_own_sixteen_leds() {
    let map = layout::find(KIT, 0).unwrap();
    assert!(map.frames);
    assert_eq!((map.rows, map.cols, map.cells.len()), (2, 16, 32));
    for row in 0..=1 {
        for col in 0..16 {
            let visual = (1 - row) * 256 + 16 + col;
            let cell = map.visible().find(|c| c.id == visual).unwrap();
            assert_eq!(cell.leds, [row * 32 + col]);
            assert_eq!(cell.groups, 1 << (24 + row));
            assert_eq!(cell.region, 5);
        }
    }
}

fn start(mut link: Link) -> Result<Player> {
    let routes = radio::Routes::new();
    let panel = Panel::capture(&mut link, &routes)?.0;
    let mut port = Layer::new(Kind::Static, 4000);
    port.target = Some(Output::Product(link.pid));
    port.pixels = Some(Selection {
        layout: 0,
        cells: if link.pid == KIT {
            [0x110, 0x1f].into()
        } else {
            [1, 3].into()
        },
    });
    port.stops.insert(0, [0, 255, 0]);
    let mut base = Layer::new(Kind::Static, 4000);
    base.stops.insert(0, [0, 0, 255]);
    let program = Program::Layers(Timeline {
        level: 100,
        layers: vec![port, base],
        ..Default::default()
    });
    let group = Group {
        pid: 0,
        slot: 0,
        token: 1,
        targets: Default::default(),
        panels: Default::default(),
        start: Instant::now(),
        replacing: Default::default(),
    };
    Player::prepare(link, &routes, &panel, &group, program, None)
}

#[test]
fn two_complete_rows_precede_activation_and_stop_restores_the_effect() -> Result<()> {
    let (link, s) = setup();
    let mut player = start(link)?;
    assert!(s.borrow().writes.is_empty());
    player.frame()?;
    {
        let s = s.borrow();
        let writes = &s.writes;
        assert_eq!(writes.len(), 4);
        for (row, lit) in [(0, 0), (1, 15)] {
            assert_eq!(&writes[row][..6], &[3, 0, 0, row as u8, 0, 15]);
            for (col, rgb) in writes[row][6..].chunks_exact(3).enumerate() {
                assert_eq!(rgb, if col == lit { [0, 255, 0] } else { [0, 0, 255] });
            }
        }
        assert_eq!(writes[2], [2, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(writes[3], [4, 0, 5, 255]);
    }
    player.restore()?;
    let s = s.borrow();
    assert_eq!(s.mode, STATIC);
    assert_eq!(s.level, 117);
    Ok(())
}

#[test]
fn incomplete_or_unverified_frames_cannot_change_modes_or_levels() -> Result<()> {
    for row in 0..=1 {
        let (link, s) = setup();
        let mut player = start(link)?;
        s.borrow_mut().drop_row = Some(row);
        assert!(player.frame().is_err());
        assert_eq!(s.borrow().writes.len(), usize::from(row) + 1);
        assert!(s.borrow().writes.iter().all(|w| w[0] == 3));
    }
    let (link, s) = setup();
    let mut player = start(link)?;
    s.borrow_mut().withhold = true;
    assert!(player.frame().is_err());
    assert_eq!(s.borrow().writes.len(), 3);
    assert_eq!(s.borrow().level, 117);
    Ok(())
}

#[test]
fn an_existing_custom_mode_cannot_confirm_a_lost_frame_acknowledgment() -> Result<()> {
    let (link, s) = setup();
    let mut player = start(link)?;
    player.frame()?;
    let stream = player.stream.as_mut().unwrap();
    s.borrow_mut().writes.clear();
    s.borrow_mut().lost_ack = true;
    assert!(
        stream
            .update(
                &mut player.link,
                &player.key,
                &mut player.zones,
                vec![46; 96],
                None,
                false,
            )
            .is_err()
    );
    assert_eq!(s.borrow().writes.len(), 3);
    assert_eq!(
        s.borrow().writes.iter().map(|w| w[0]).collect::<Vec<_>>(),
        [3, 3, 2]
    );
    player.restore()?;
    assert_eq!(s.borrow().mode, STATIC);
    assert_eq!(s.borrow().level, 117);
    Ok(())
}

#[test]
fn unsupported_effects_and_malformed_lists_never_enable_custom_output() -> Result<()> {
    for effects in [vec![5], vec![26, 1, 8], vec![5, 8], vec![5, 6, 7, 8, 9, 12]] {
        let (link, s) = setup();
        s.borrow_mut().effects = effects;
        assert!(start(link).is_err());
        assert!(s.borrow().writes.is_empty());
    }
    let (mut link, s) = setup();
    s.borrow_mut().effects = vec![5, 1, 7, 9, 12];
    s.borrow_mut().regions.resize(80, 0);
    let panel = Panel::capture(&mut link, &radio::Routes::new())?.0;
    assert_eq!(panel.zones[&5].mask, 1 << 1);
    assert_eq!(panel.frame_check(), Err(FrameIssue::NoCustomFrame));
    assert!(s.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn a_changed_claim_cannot_authorize_even_the_first_strip() -> Result<()> {
    for reply in [
        vec![5, 10, 3, 16],
        vec![5, 10, 3, 16, 4],
        vec![5, 10, 3, 0, 0],
        vec![5, 10, 1, 16, 2],
        vec![26, 10, 3, 16, 2],
        vec![5, 10, 3, 16, 2, 6, 10, 3, 1, 1],
    ] {
        let (link, s) = setup();
        let mut player = start(link)?;
        s.borrow_mut().regions = reply;
        assert!(player.frame().is_err());
        assert!(s.borrow().writes.is_empty());
    }
    let (link, s) = setup();
    let mut player = start(link)?;
    s.borrow_mut().effects = vec![5, 1, 3];
    assert!(player.frame().is_err());
    assert!(s.borrow().writes.is_empty());
    Ok(())
}

#[test]
fn live_quick_edits_recheck_each_controller_before_writing() -> Result<()> {
    for stale in [true, false] {
        for (mut link, s) in [setup(), kitty(4), kitty(5)] {
            let pid = link.pid;
            let zone = s.borrow().regions[0];
            let rows = read_controls(&PRODUCTS[&pid], &mut link)
                .into_iter()
                .map(|(c, value)| (c, value.unwrap()))
                .collect::<Vec<_>>();
            let plan = quick_lighting::Plan::build(
                pid,
                &rows,
                Some(42),
                Some(Value::Effect(1, [9, 8, 7])),
            )?;
            let mut session = Session::from_controls(link, rows, None);
            if stale {
                s.borrow_mut().regions[4] = 4;
            }
            assert_eq!(session.apply_quick_lighting(plan).is_err(), stale);
            if stale {
                assert!(s.borrow().writes.is_empty());
            } else {
                assert_eq!(s.borrow().writes.len(), 2);
                assert_eq!(s.borrow().mode, [0, zone, 1, 0, 0, 1, 9, 8, 7]);
            }
        }
    }
    Ok(())
}

#[test]
fn kitty_rules_change_only_live_levels_and_never_restore_to_another_layout() -> Result<()> {
    for (zone, cols) in [(4, 2), (4, 4), (5, 4)] {
        let (link, state) = kitty(zone);
        state.borrow_mut().regions[3] = cols;
        crate::catalog::scenes::adaptive::exercise_kitty_rule(link, || {
            let mut s = state.borrow_mut();
            if zone == 4 {
                s.regions[3] = 6 - cols;
            } else {
                s.regions[0] = 4;
            }
        })?;
        assert_eq!(
            state.borrow().writes,
            [
                vec![4, 0, zone, 0],
                vec![4, 0, zone, 117],
                vec![4, 0, zone, 0],
            ]
        );
    }
    Ok(())
}

#[test]
fn kitty_uses_the_separate_controller_for_one_live_row_only() -> Result<()> {
    let kitty_control = &PRODUCTS[&KITTY];
    assert_eq!(kitty_control.interface, Some(1));
    assert_eq!(kitty_control.controls, [Control::Chroma(0x1f)]);
    assert!(super::super::candidate(KITTY));
    assert!(onboard::spec(KITTY).is_none());
    assert_eq!(PRODUCTS[&0x0521].interface, Some(3));
    assert!(!super::super::candidate(0x0521));
    #[cfg(target_os = "linux")]
    assert_eq!(crate::catalog::units::access::interface(KITTY), Some(1));

    for id in [4, 5] {
        let (link, s) = kitty(id);
        let original = s.borrow().mode.clone();
        let mut player = start(link)?;
        assert!(s.borrow().writes.is_empty());
        player.frame()?;
        {
            let state = s.borrow();
            assert_eq!(state.writes.len(), 3);
            assert_eq!(state.writes[0], [2, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(state.writes[1], [4, 0, id, 255]);
            assert_eq!(
                state.writes[2],
                [3, 0, 0, 0, 0, 3, 0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 255, 0]
            );
        }
        player.restore()?;
        assert_eq!(s.borrow().mode, original);
        assert_eq!(s.borrow().level, 117);
    }
    Ok(())
}

#[test]
fn two_cell_kitty_plays_one_volatile_color_and_rechecks_shape_and_effects() -> Result<()> {
    use crate::studio::{
        ambient::{Grid, Rate, TILES},
        quick::Area,
    };
    const AREA: Area = Area([0, 0, 100, 100]);
    for change in 0..=3 {
        let target = Output::Product(KITTY);
        let (mut link, state) = kitty(4);
        state.borrow_mut().regions[3] = 2;
        let routes = radio::Routes::new();
        let panel = Panel::capture(&mut link, &routes)?.0;
        assert_eq!(panel.frame_check(), Err(FrameIssue::Dimensions([2, 1])));
        assert_eq!(panel.ambient_lights(), Some(0));
        let targets = ambient_plan(
            &[(target, (panel.clone(), [0, 0]))].into(),
            AREA,
            Rate::TEN,
            true,
        )?;
        let group = Group {
            pid: 0,
            slot: 0,
            token: 17,
            targets,
            panels: [(KITTY, panel.clone())].into(),
            replacing: Default::default(),
            start: Instant::now(),
        };
        let mut player = Player::prepare(
            link,
            &routes,
            &panel,
            &group,
            group.targets[&target].clone(),
            None,
        )?;
        let mut batch = ambient::Batch::synthetic(17, AREA, Grid([[12, 34, 56]; TILES]));
        if change == 1 {
            state.borrow_mut().regions[3] = 4;
            assert!(player.frame_in(&mut batch).is_err());
            assert!(state.borrow().writes.is_empty());
            continue;
        }
        player.frame_in(&mut batch)?;
        let paint = vec![2, 0, 4, 1, 0, 0, 1, 12, 34, 56];
        assert_eq!(state.borrow().writes, std::slice::from_ref(&paint));
        if change == 0 {
            player.restore()?;
            assert_eq!(
                state.borrow().writes,
                [paint, vec![2, 0, 4, 1, 0, 0, 1, 123, 45, 67]]
            );
        } else {
            if change == 2 {
                state.borrow_mut().regions[3] = 4;
            } else {
                state.borrow_mut().effects.retain(|id| *id != 8);
            }
            assert!(player.restore().is_err());
            assert_eq!(state.borrow().writes, [paint]);
        }
        assert_eq!(state.borrow().level, 117);
    }
    Ok(())
}

#[test]
fn two_cell_logo_and_inconsistent_claims_cannot_take_over_four_lights() -> Result<()> {
    let (mut link, state) = kitty(4);
    state.borrow_mut().regions[3] = 2;
    let panel = Panel::capture(&mut link, &radio::Routes::new())?.0;
    assert_eq!(panel.frame_check(), Err(FrameIssue::Dimensions([2, 1])));
    assert_eq!(panel.zones[&4].mask, 0x019f);
    assert!(state.borrow().writes.is_empty());
    for regions in [
        vec![4, 10, 3, 2, 1],
        vec![4, 10, 1, 4, 1],
        vec![4, 10, 3, 4, 1, 5, 10, 3, 4, 1],
        vec![10, 10, 3, 4, 1],
    ] {
        let (link, state) = kitty(4);
        let mut player = start(link)?;
        state.borrow_mut().regions = regions;
        assert!(player.frame().is_err());
        assert!(state.borrow().writes.is_empty());
    }
    Ok(())
}
